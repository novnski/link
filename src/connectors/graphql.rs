use crate::connectors::GraphQlConnectorConfig;
use crate::runtime::DiscoveredTool;
use serde_json::{Map, Value, json};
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
          defaultValue
          type {
            kind
            name
            ofType { kind name
              ofType { kind name
                ofType { kind name
                  ofType { kind name
                    ofType { kind name
                      ofType { kind name
                        ofType { kind name }
                      }
                    }
                  }
                }
              }
            }
          }
        }
      }
    }
  }
}
"#;

impl GraphQlConnectorConfig {
    /// Catalogs created before variable binding need a fresh introspection.
    pub(crate) fn has_argument_types(&self) -> bool {
        !self.cached_tools.is_empty()
            && self
                .cached_tools
                .iter()
                .all(|t| t.name == "graphql" || t.annotations["argumentTypes"].is_object())
    }
}

/// Introspect a GraphQL endpoint and generate Link tools for all queries & mutations.
pub async fn discover_graphql_tools(
    http: &reqwest::Client,
    endpoint: &str,
    headers: &HashMap<String, String>,
) -> Result<Vec<DiscoveredTool>, String> {
    let mut req = http
        .post(endpoint)
        .header("Content-Type", "application/json");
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
        return Err(format!("GraphQL introspection returned {st}"));
    }

    let body: Value = resp.json().await.map_err(|e| e.to_string())?;
    let schema = &body["data"]["__schema"];
    if !schema["types"].is_array() {
        return Err("GraphQL introspection did not return a schema".into());
    }
    let query_name = schema["queryType"]["name"].as_str().unwrap_or("Query");
    let mutation_name = schema["mutationType"]["name"]
        .as_str()
        .unwrap_or("Mutation");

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
        has_approval: true,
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
                    if !valid_name(fname) || fname.starts_with("__") {
                        continue;
                    }
                    let desc = f["description"].as_str().unwrap_or_default().to_string();
                    let mut props = Map::new();
                    let mut req_fields = Vec::new();
                    let mut argument_types = Map::new();
                    if let Some(args) = f["args"].as_array() {
                        for arg in args {
                            let aname = arg["name"].as_str().unwrap_or_default();
                            if !valid_name(aname) || argument_types.contains_key(aname) {
                                return Err("Invalid GraphQL argument name in schema".into());
                            }
                            variable_type(&arg["type"])?;
                            argument_types.insert(aname.to_owned(), arg["type"].clone());
                            let (schema_val, is_req) = gql_type_to_json_schema(&arg["type"]);
                            props.insert(aname.to_string(), schema_val);
                            if is_req && arg["defaultValue"].is_null() {
                                req_fields.push(Value::String(aname.to_string()));
                            }
                        }
                    }
                    let mut selection_key = "selection".to_owned();
                    while props.contains_key(&selection_key) {
                        selection_key.insert(0, '_');
                    }
                    props.insert(
                        selection_key.clone(),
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
                        has_approval: op_kind == "mutation",
                        approval_static: None,
                        annotations: json!({
                            "readOnlyHint": op_kind == "query",
                            "argumentTypes": argument_types,
                            "selectionKey": selection_key,
                        }),
                    });
                }
            }
        }
    }

    Ok(tools)
}

fn valid_name(name: &str) -> bool {
    let mut bytes = name.bytes();
    bytes
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == b'_')
        && bytes.all(|c| c.is_ascii_alphanumeric() || c == b'_')
}

/// Keep the schema's exact input type, including each list and non-null
/// wrapper. A truncated introspection result cannot describe a variable.
fn variable_type(ty: &Value) -> Result<String, String> {
    match ty["kind"].as_str() {
        Some("NON_NULL") if ty["ofType"]["kind"] != "NON_NULL" => {
            Ok(format!("{}!", variable_type(&ty["ofType"])?))
        }
        Some("LIST") => Ok(format!("[{}]", variable_type(&ty["ofType"])?)),
        Some("SCALAR" | "ENUM" | "INPUT_OBJECT") => ty["name"]
            .as_str()
            .filter(|s| valid_name(s))
            .map(str::to_owned)
            .ok_or_else(|| "Invalid GraphQL input type".into()),
        _ => Err("Incomplete GraphQL input type during introspection".into()),
    }
}

/// Generated operations accept only one balanced set of field names. Raw
/// documents with fragments, aliases, directives or arguments use graphql.
fn valid_selection(value: &str) -> bool {
    fn skip(s: &str) -> &str {
        s.trim_start_matches([' ', '\t', '\r', '\n', ','])
    }
    fn fields(s: &str, depth: usize) -> Option<&str> {
        if depth > 32 {
            return None;
        }
        let mut rest = skip(s.strip_prefix('{')?);
        let mut any = false;
        loop {
            if let Some(after) = rest.strip_prefix('}') {
                return any.then_some(skip(after));
            }
            let n = rest
                .bytes()
                .take_while(|b| b.is_ascii_alphanumeric() || *b == b'_')
                .count();
            if !valid_name(&rest[..n]) {
                return None;
            }
            any = true;
            rest = skip(&rest[n..]);
            if rest.starts_with('{') {
                rest = fields(rest, depth + 1)?;
            }
        }
    }
    value.trim().is_empty() || fields(value.trim(), 0) == Some("")
}

fn generated_document(tool: &DiscoveredTool, input: Value) -> Result<(String, Value), String> {
    let (kind, field) = tool
        .name
        .split_once('.')
        .ok_or("UnknownTool: invalid GraphQL operation")?;
    if !matches!(kind, "query" | "mutation") || !valid_name(field) {
        return Err("UnknownTool: invalid GraphQL field".into());
    }
    let Value::Object(mut variables) = input else {
        return Err("InvalidToolInput: expected a GraphQL argument object".into());
    };
    let selection_name = tool.annotations["selectionKey"]
        .as_str()
        .unwrap_or("selection");
    let selection = match variables.remove(selection_name) {
        None => String::new(),
        Some(Value::String(text)) if valid_selection(&text) => text,
        _ => return Err("InvalidToolInput: expected a selection set of field names".into()),
    };
    let types = tool.annotations["argumentTypes"]
        .as_object()
        .ok_or("Missing GraphQL argument metadata")?;
    if let Some(required) = tool.input_schema["required"].as_array() {
        for name in required.iter().filter_map(Value::as_str) {
            if variables.get(name).is_none_or(Value::is_null) {
                return Err(format!(
                    "InvalidToolInput: missing required GraphQL argument '{name}'"
                ));
            }
        }
    }
    let mut definitions = Vec::new();
    let mut bindings = Vec::new();
    for name in variables.keys() {
        let ty = types
            .get(name)
            .filter(|_| valid_name(name))
            .ok_or("InvalidToolInput: unknown GraphQL argument")?;
        definitions.push(format!("${name}: {}", variable_type(ty)?));
        bindings.push(format!("{name}: ${name}"));
    }
    let arguments = |items: Vec<String>| {
        if items.is_empty() {
            String::new()
        } else {
            format!("({})", items.join(", "))
        }
    };
    let definitions = arguments(definitions);
    let bindings = arguments(bindings);
    Ok((
        format!("{kind}{definitions} {{ {field}{bindings} {selection} }}"),
        Value::Object(variables),
    ))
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
        let tool = cfg
            .cached_tools
            .iter()
            .find(|t| t.name == tool_name)
            .ok_or("UnknownTool: GraphQL field not found")?;
        generated_document(tool, input)?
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
    if let Some(reason) = crate::limits::feedback(&resp) {
        return Err(reason);
    }
    let status = resp.status().as_u16();
    let body: Value = resp
        .json()
        .await
        .map_err(|e| format!("GraphQL response JSON error: {e}"))?;
    if status >= 400 {
        return Err(format!("HTTP {status}: {body}"));
    }
    if let Some(errs) = body.get("errors").and_then(|e| e.as_array())
        && !errs.is_empty()
    {
        return Err(format!(
            "GraphQL errors: {}",
            serde_json::to_string(errs).unwrap()
        ));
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
