use crate::connectors::GraphQlConnectorConfig;
use crate::runtime::DiscoveredTool;
use serde_json::{json, Map, Value};
use std::collections::HashMap;

const INTROSPECTION_QUERY: &str = r#"
query IntrospectionQuery {
  __schema {
    queryType { name }
    mutationType { name }
    types {
      kind
      name
      fields {
        name
        description
        args {
          name
          description
          type {
            kind
            name
            ofType { kind name ofType { kind name } }
          }
        }
      }
    }
  }
}
"#;

/// Introspect a GraphQL endpoint and generate Link tools for all queries & mutations.
pub async fn discover_graphql_tools(
    http: &reqwest::Client,
    endpoint: &str,
    headers: &HashMap<String, String>,
) -> Result<Vec<DiscoveredTool>, String> {
    let mut req = http.post(endpoint).header("Content-Type", "application/json");
    for (k, v) in headers {
        req = req.header(k, v);
    }
    let resp = req
        .json(&json!({ "query": INTROSPECTION_QUERY }))
        .send()
        .await
        .map_err(|e| format!("GraphQL introspection failed: {e}"))?;

    if !resp.status().is_success() {
        let st = resp.status();
        let body = resp.text().await.unwrap_or_default();
        return Err(format!("GraphQL introspection returned {st}: {body}"));
    }

    let body: Value = resp.json().await.map_err(|e| e.to_string())?;
    let schema = &body["data"]["__schema"];
    let query_name = schema["queryType"]["name"].as_str().unwrap_or("Query");
    let mutation_name = schema["mutationType"]["name"].as_str().unwrap_or("Mutation");

    let mut tools = Vec::new();
    // Always add raw `execute` tool for arbitrary GraphQL queries
    tools.push(DiscoveredTool {
        name: "graphql".to_string(),
        kind: "mutation".to_string(),
        description: "Execute a raw GraphQL query or mutation with variables".to_string(),
        input_schema: json!({
            "type": "object",
            "properties": {
                "query": { "type": "string", "description": "GraphQL document" },
                "variables": { "type": "object", "description": "GraphQL variables" }
            },
            "required": ["query"]
        }),
        output_schema: None,
        has_approval: false,
        approval_static: None,
        annotations: json!({}),
    });

    if let Some(types) = schema["types"].as_array() {
        for ty in types {
            let name = ty["name"].as_str().unwrap_or_default();
            let op_kind = if name == query_name {
                "query"
            } else if name == mutation_name {
                "mutation"
            } else {
                continue;
            };
            if let Some(fields) = ty["fields"].as_array() {
                for f in fields {
                    let fname = f["name"].as_str().unwrap_or_default();
                    if fname.is_empty() || fname.starts_with("__") {
                        continue;
                    }
                    let desc = f["description"]
                        .as_str()
                        .unwrap_or_default()
                        .to_string();
                    let mut props = Map::new();
                    let mut req_fields = Vec::new();
                    if let Some(args) = f["args"].as_array() {
                        for arg in args {
                            let aname = arg["name"].as_str().unwrap_or_default();
                            if aname.is_empty() {
                                continue;
                            }
                            let (schema_val, is_req) = gql_type_to_json_schema(&arg["type"]);
                            props.insert(aname.to_string(), schema_val);
                            if is_req {
                                req_fields.push(Value::String(aname.to_string()));
                            }
                        }
                    }
                    props.insert(
                        "selection".to_string(),
                        json!({
                            "type": "string",
                            "description": "Optional GraphQL selection set, e.g. '{ id name }'"
                        }),
                    );
                    let mut input_schema = json!({
                        "type": "object",
                        "properties": props,
                    });
                    if !req_fields.is_empty() {
                        input_schema["required"] = Value::Array(req_fields);
                    }
                    let tool_name = format!("{op_kind}.{fname}");
                    tools.push(DiscoveredTool {
                        name: tool_name,
                        kind: op_kind.to_string(),
                        description: if desc.is_empty() {
                            format!("GraphQL {op_kind} {fname}")
                        } else {
                            desc
                        },
                        input_schema,
                        output_schema: None,
                        has_approval: false,
                        approval_static: None,
                        annotations: json!({ "readOnlyHint": op_kind == "query" }),
                    });
                }
            }
        }
    }

    Ok(tools)
}

pub async fn call_graphql_tool(
    http: &reqwest::Client,
    cfg: &GraphQlConnectorConfig,
    extra_headers: &HashMap<String, String>,
    tool_name: &str,
    input: Value,
) -> Result<Value, String> {
    let (doc, variables) = if tool_name == "graphql" {
        let q = input["query"]
            .as_str()
            .ok_or_else(|| "InvalidToolInput: missing 'query' field".to_string())?
            .to_string();
        let vars = input.get("variables").cloned().unwrap_or_else(|| json!({}));
        (q, vars)
    } else {
        let (op_kind, field) = tool_name
            .split_once('.')
            .unwrap_or(("query", tool_name));
        let selection = input
            .get("selection")
            .and_then(|v| v.as_str())
            .unwrap_or("");
        let mut arg_parts = Vec::new();
        if let Some(obj) = input.as_object() {
            for (k, v) in obj {
                if k == "selection" {
                    continue;
                }
                arg_parts.push(format!("{k}: {}", json_to_graphql_literal(v)));
            }
        }
        let args_str = if arg_parts.is_empty() {
            String::new()
        } else {
            format!("({})", arg_parts.join(", "))
        };
        let doc = format!("{op_kind} {{ {field}{args_str} {selection} }}");
        (doc, json!({}))
    };

    let mut req = http
        .post(&cfg.endpoint)
        .header("Content-Type", "application/json");
    for (k, v) in &cfg.headers {
        req = req.header(k, v);
    }
    for (k, v) in extra_headers {
        req = req.header(k, v);
    }

    let resp = req
        .json(&json!({ "query": doc, "variables": variables }))
        .send()
        .await
        .map_err(|e| format!("GraphQL call failed: {e}"))?;
    let status = resp.status().as_u16();
    let body: Value = resp
        .json()
        .await
        .map_err(|e| format!("GraphQL response JSON error: {e}"))?;
    if status >= 400 {
        return Err(format!("HTTP {status}: {body}"));
    }
    if let Some(errs) = body.get("errors").and_then(|e| e.as_array()) {
        if !errs.is_empty() {
            return Err(format!("GraphQL errors: {}", serde_json::to_string(errs).unwrap()));
        }
    }
    Ok(body.get("data").cloned().unwrap_or(body))
}

fn gql_type_to_json_schema(ty: &Value) -> (Value, bool) {
    let kind = ty["kind"].as_str().unwrap_or_default();
    if kind == "NON_NULL" {
        let (inner, _) = gql_type_to_json_schema(&ty["ofType"]);
        return (inner, true);
    }
    if kind == "LIST" {
        let (inner, _) = gql_type_to_json_schema(&ty["ofType"]);
        return (json!({ "type": "array", "items": inner }), false);
    }
    let name = ty["name"].as_str().unwrap_or_default();
    let schema = match name {
        "Int" => json!({ "type": "integer" }),
        "Float" => json!({ "type": "number" }),
        "Boolean" => json!({ "type": "boolean" }),
        "String" | "ID" => json!({ "type": "string" }),
        _ => json!({}),
    };
    (schema, false)
}

/// Format a JSON value as a valid GraphQL input literal (unquoted object keys).
pub fn json_to_graphql_literal(v: &Value) -> String {
    match v {
        Value::Null => "null".to_string(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => n.to_string(),
        Value::String(s) => serde_json::to_string(s).unwrap_or_else(|_| "\"\"".to_string()),
        Value::Array(arr) => {
            let items: Vec<String> = arr.iter().map(json_to_graphql_literal).collect();
            format!("[{}]", items.join(", "))
        }
        Value::Object(map) => {
            let fields: Vec<String> = map
                .iter()
                .map(|(k, val)| format!("{k}: {}", json_to_graphql_literal(val)))
                .collect();
            format!("{{ {} }}", fields.join(", "))
        }
    }
}
