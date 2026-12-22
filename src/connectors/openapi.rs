use crate::connectors::OpenApiConnectorConfig;
use crate::runtime::DiscoveredTool;
use serde_json::{Map, Value, json};
use std::collections::HashMap;

#[derive(Default, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OpenApiAuth {
    pub auth_header: Option<String>,
    pub auth_prefix: Option<String>,
}

impl OpenApiAuth {
    pub fn validate(&self) -> Result<(), String> {
        let mut headers = reqwest::header::HeaderMap::new();
        crate::gateway::sessions::safe_header(
            &mut headers,
            self.auth_header.as_deref().unwrap_or("Authorization"),
            self.auth_prefix.as_deref().unwrap_or(""),
        )?;
        Ok(())
    }
}

/// All three entry points use the engine's redirect-free client. An upstream
/// error body may contain credentials, so only return the HTTP status.
pub(crate) async fn fetch_spec(
    engine: &crate::engine::LinkEngine,
    location: &str,
    headers: &HashMap<String, String>,
    base_override: Option<&str>,
) -> Result<String, String> {
    const LIMIT: usize = 16 * 1024 * 1024;
    let url = url::Url::parse(location).map_err(|_| "Invalid OpenAPI spec URL")?;
    if !crate::gateway::access::safe_endpoint(&url) || url.fragment().is_some() {
        return Err("OpenAPI specs require HTTPS or loopback HTTP without embedded credentials or fragments".into());
    }
    let mut request_headers = reqwest::header::HeaderMap::new();
    for (name, value) in headers {
        crate::gateway::sessions::safe_header(&mut request_headers, name, value)?;
    }
    let mut response = engine
        .checked_http(location)
        .await?
        .get(url.clone())
        .headers(request_headers)
        .send()
        .await
        .map_err(|_| "Could not fetch OpenAPI spec")?;
    if !response.status().is_success() {
        return Err(format!(
            "OpenAPI spec returned HTTP {}",
            response.status().as_u16()
        ));
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|_| "OpenAPI spec download interrupted")?
    {
        if chunk.len() > LIMIT - bytes.len() {
            return Err("OpenAPI spec exceeds 16 MiB".into());
        }
        bytes.extend_from_slice(&chunk);
    }
    let text = String::from_utf8(bytes).map_err(|_| "OpenAPI spec must be UTF-8")?;
    // An authenticated document must not choose a different origin to which
    // Link will subsequently forward the same default headers.
    if !headers.is_empty() && base_override.is_none() {
        let (base, _) = parse_openapi_spec(&text, None)?;
        let server = url::Url::parse(&base).map_err(|_| "Invalid OpenAPI server URL")?;
        if url.origin() != server.origin() {
            return Err(
                "Set baseUrl explicitly before sharing OpenAPI headers with a different API origin"
                    .into(),
            );
        }
    }
    Ok(text)
}

#[derive(Debug, Clone)]
pub struct OpenApiOperation {
    pub tool_name: String,
    pub method: String,
    pub path_template: String,
    pub tool: DiscoveredTool,
}

/// Parse an OpenAPI 3.x (JSON or YAML) string into canonical JSON + inferred base URL.
pub fn parse_openapi_spec(
    raw: &str,
    base_url_override: Option<&str>,
) -> Result<(String, String), String> {
    let spec: Value = if raw.trim_start().starts_with('{') {
        serde_json::from_str(raw).map_err(|e| format!("Invalid OpenAPI JSON: {e}"))?
    } else {
        serde_yaml::from_str(raw).map_err(|e| format!("Invalid OpenAPI YAML: {e}"))?
    };

    let inferred_base = base_url_override
        .map(String::from)
        .or_else(|| {
            spec.get("servers")
                .and_then(|s| s.as_array())
                .and_then(|a| a.first())
                .and_then(|s| s.get("url"))
                .and_then(|u| u.as_str())
                .map(String::from)
        })
        .unwrap_or_default();

    if inferred_base.is_empty() {
        return Err("OpenAPI spec has no servers[0].url; pass --base-url explicitly".to_string());
    }

    let canonical = serde_json::to_string(&spec).map_err(|e| e.to_string())?;
    Ok((inferred_base.trim_end_matches('/').to_string(), canonical))
}

/// Extract all operations from an OpenAPI 3.x spec as Link tools.
/// Matches Executor's convention: `path`, `query`, `headers`, and `body` sub-objects.
pub fn extract_openapi_operations(spec_json: &str) -> Result<Vec<OpenApiOperation>, String> {
    let spec: Value = serde_json::from_str(spec_json).map_err(|e| e.to_string())?;
    let Some(paths) = spec.get("paths").and_then(|p| p.as_object()) else {
        return Ok(Vec::new());
    };

    let mut expansion_budget = 1_000_000usize;
    let mut ops = Vec::new();
    let mut used_names: HashMap<String, usize> = HashMap::new();
    let methods = ["get", "post", "put", "patch", "delete", "head"];

    for (path_tpl, path_item) in paths {
        let Some(item_obj) = resolve_ref(&spec, path_item)?.as_object() else {
            continue;
        };
        let path_level_params = item_obj
            .get("parameters")
            .and_then(|p| p.as_array())
            .cloned()
            .unwrap_or_default();

        for method in methods {
            let Some(op_obj) = item_obj.get(method).and_then(|v| v.as_object()) else {
                continue;
            };

            let base_name = op_obj
                .get("operationId")
                .and_then(|v| v.as_str())
                .map(sanitize_op_name)
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| fallback_op_name(method, path_tpl));
            let count = used_names.entry(base_name.clone()).or_insert(0);
            *count += 1;
            let tool_name = if *count == 1 {
                base_name
            } else {
                format!("{base_name}_{count}")
            };

            let summary = op_obj
                .get("summary")
                .and_then(|v| v.as_str())
                .unwrap_or_default();
            let desc = op_obj
                .get("description")
                .and_then(|v| v.as_str())
                .unwrap_or_default();
            let description = if !summary.is_empty() && !desc.is_empty() && summary != desc {
                format!("{summary}\n{desc}")
            } else if !summary.is_empty() {
                summary.to_string()
            } else if !desc.is_empty() {
                desc.to_string()
            } else {
                format!("{} {}", method.to_ascii_uppercase(), path_tpl)
            };

            let mut all_params = path_level_params.clone();
            if let Some(op_params) = op_obj.get("parameters").and_then(|p| p.as_array()) {
                all_params.extend(op_params.iter().cloned());
            }

            let mut path_props = Map::new();
            let mut path_req = Vec::new();
            let mut query_props = Map::new();
            let mut query_req = Vec::new();
            let mut header_props = Map::new();
            let mut header_req = Vec::new();

            for raw_param in &all_params {
                let param = resolve_ref(&spec, raw_param)?;
                let Some(p_name) = param.get("name").and_then(|v| v.as_str()) else {
                    continue;
                };
                let p_in = param.get("in").and_then(|v| v.as_str()).unwrap_or("query");
                let required = param
                    .get("required")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);
                let mut schema = param
                    .get("schema")
                    .map(|s| inline_refs(&spec, s, &mut Vec::new(), &mut expansion_budget, 0))
                    .transpose()?
                    .unwrap_or_else(|| json!({ "type": "string" }));
                if let Some(d) = param.get("description").and_then(|v| v.as_str())
                    && let Some(m) = schema.as_object_mut()
                {
                    m.entry("description")
                        .or_insert_with(|| Value::String(d.to_string()));
                }
                match p_in {
                    "path" => {
                        path_props.insert(p_name.to_string(), schema);
                        path_req.push(Value::String(p_name.to_string()));
                    }
                    "query" => {
                        query_props.insert(p_name.to_string(), schema);
                        if required {
                            query_req.push(Value::String(p_name.to_string()));
                        }
                    }
                    "header" => {
                        header_props.insert(p_name.to_string(), schema);
                        if required {
                            header_req.push(Value::String(p_name.to_string()));
                        }
                    }
                    _ => {}
                }
            }

            let mut root_props = Map::new();
            let mut root_req = Vec::new();

            if !path_props.is_empty() {
                root_props.insert(
                    "path".to_string(),
                    json!({
                        "type": "object",
                        "properties": path_props,
                        "required": path_req,
                    }),
                );
                root_req.push(Value::String("path".to_string()));
            }
            if !query_props.is_empty() {
                let mut q_obj = json!({
                    "type": "object",
                    "properties": query_props,
                });
                if !query_req.is_empty() {
                    q_obj["required"] = Value::Array(query_req.clone());
                    root_req.push(Value::String("query".to_string()));
                }
                root_props.insert("query".to_string(), q_obj);
            }
            if !header_props.is_empty() {
                let mut h_obj = json!({
                    "type": "object",
                    "properties": header_props,
                    "additionalProperties": false,
                });
                if !header_req.is_empty() {
                    h_obj["required"] = Value::Array(header_req.clone());
                    root_req.push(Value::String("headers".to_string()));
                }
                root_props.insert("headers".to_string(), h_obj);
            }

            if let Some(req_body) = op_obj.get("requestBody") {
                let rb = resolve_ref(&spec, req_body)?;
                if let Some(content) = rb.get("content").and_then(|c| c.as_object()) {
                    let json_media = content.get("application/json").or_else(|| {
                        content
                            .iter()
                            .find(|(k, _)| k.contains("+json"))
                            .map(|(_, v)| v)
                    });
                    if let Some(schema) = json_media.and_then(|j| j.get("schema")) {
                        root_props.insert(
                            "body".to_string(),
                            inline_refs(&spec, schema, &mut Vec::new(), &mut expansion_budget, 0)?,
                        );
                        if rb
                            .get("required")
                            .and_then(|v| v.as_bool())
                            .unwrap_or(false)
                        {
                            root_req.push(Value::String("body".to_string()));
                        }
                    }
                }
            }

            let mut input_schema = json!({
                "type": "object",
                "properties": root_props,
            });
            if !root_req.is_empty() {
                input_schema["required"] = Value::Array(root_req);
            }

            let is_read = matches!(method, "get" | "head");
            let tool = DiscoveredTool {
                name: tool_name.clone(),
                kind: if is_read { "query" } else { "mutation" }.to_string(),
                description,
                input_schema,
                output_schema: None,
                has_approval: !is_read,
                approval_static: None,
                annotations: json!({
                    "readOnlyHint": is_read,
                    "destructiveHint": method == "delete",
                }),
            };

            ops.push(OpenApiOperation {
                tool_name,
                method: method.to_ascii_uppercase(),
                path_template: path_tpl.clone(),
                tool,
            });
        }
    }

    Ok(ops)
}

/// Execute an OpenAPI operation with path/query/header/body substitution and auth credentials.
pub async fn call_openapi_tool(
    http: &reqwest::Client,
    cfg: &OpenApiConnectorConfig,
    extra_headers: &HashMap<String, String>,
    tool_name: &str,
    input: Value,
) -> Result<Value, String> {
    let ops = extract_openapi_operations(&cfg.spec_json)?;
    let op = ops
        .into_iter()
        .find(|o| o.tool_name == tool_name)
        .ok_or_else(|| format!("UnknownTool: OpenAPI operation '{tool_name}' not found"))?;

    let mut path_str = op.path_template.clone();
    if !path_str.starts_with('/')
        || path_str.contains(['?', '#', '\\'])
        || path_str.chars().any(char::is_control)
    {
        return Err("Invalid OpenAPI path template".into());
    }
    if let Some(path_obj) = input.get("path").and_then(|v| v.as_object()) {
        for (k, v) in path_obj {
            let val = value_to_param_str(v);
            if matches!(val.as_str(), "." | "..") || k.contains(['{', '}', '/']) {
                return Err("InvalidToolInput: invalid path segment".into());
            }
            let encoded = encode_path_segment(&val);
            path_str = path_str.replace(&format!("{{{k}}}"), &encoded);
        }
    }
    if path_str.contains('{') && path_str.contains('}') {
        return Err(format!(
            "InvalidToolInput: missing required path parameter(s) in '{path_str}'"
        ));
    }

    let mut full_url = format!("{}{}", cfg.base_url.trim_end_matches('/'), path_str);
    if let Some(query_obj) = input.get("query").and_then(|v| v.as_object()) {
        let mut pairs = Vec::new();
        for (k, v) in query_obj {
            if !v.is_null() {
                pairs.push((k.clone(), value_to_param_str(v)));
            }
        }
        if !pairs.is_empty()
            && let Ok(mut parsed) = url::Url::parse(&full_url)
        {
            {
                let mut qp = parsed.query_pairs_mut();
                for (k, v) in pairs {
                    qp.append_pair(&k, &v);
                }
            }
            full_url = parsed.to_string();
        }
    }

    let origin = url::Url::parse(&cfg.base_url).map_err(|_| "Invalid OpenAPI base URL")?;
    let resolved = url::Url::parse(&full_url).map_err(|_| "Invalid OpenAPI operation URL")?;
    let prefix = format!("{}/", origin.path().trim_end_matches('/'));
    if origin.query().is_some()
        || origin.fragment().is_some()
        || !resolved.path().starts_with(&prefix)
        || resolved.path().matches('/').count()
            != prefix.matches('/').count() - 1 + path_str.matches('/').count()
    {
        return Err("InvalidToolInput: operation changed the configured path".into());
    }
    if resolved.origin() != origin.origin()
        || !resolved.username().is_empty()
        || resolved.password().is_some()
    {
        return Err("NetworkRefused: OpenAPI operation changed the configured origin".into());
    }
    let method = reqwest::Method::from_bytes(op.method.as_bytes()).unwrap_or(reqwest::Method::GET);
    let mut req = http.request(method, &full_url);

    let mut headers = reqwest::header::HeaderMap::new();
    if let Some(raw) = input.get("headers") {
        let values = raw
            .as_object()
            .ok_or("InvalidToolInput: expected a headers object")?;
        let declared = op.tool.input_schema["properties"]["headers"]["properties"].as_object();
        for (name, value) in values {
            if !declared.is_some_and(|props| props.keys().any(|k| k.eq_ignore_ascii_case(name)))
                || headers.contains_key(name)
            {
                return Err("InvalidToolInput: undeclared or duplicate operation header".into());
            }
            crate::gateway::sessions::safe_header(&mut headers, name, &value_to_param_str(value))?;
        }
    }
    for (name, value) in &cfg.default_headers {
        crate::gateway::sessions::safe_header(&mut headers, name, value)?;
    }
    for (name, value) in extra_headers {
        if name.eq_ignore_ascii_case("authorization")
            && let Some(token) = value.strip_prefix("Bearer ")
        {
            let header = cfg.auth_header.as_deref().unwrap_or("Authorization");
            let prefix = cfg.auth_prefix.as_deref().unwrap_or_else(|| {
                if header.eq_ignore_ascii_case("authorization") {
                    "Bearer "
                } else {
                    ""
                }
            });
            crate::gateway::sessions::safe_header(
                &mut headers,
                header,
                &format!("{prefix}{token}"),
            )?;
        } else {
            crate::gateway::sessions::safe_header(&mut headers, name, value)?;
        }
    }
    req = req.headers(headers);
    if let Some(body) = input.get("body") {
        req = req.json(body);
    }

    let resp = req
        .send()
        .await
        .map_err(|e| format!("OpenAPI request failed: {e}"))?;
    if let Some(reason) = crate::limits::feedback(&resp) {
        return Err(reason);
    }
    let status = resp.status().as_u16();
    let bytes = crate::outbound::read_body(resp, 16 * 1024 * 1024).await?;
    let text = String::from_utf8_lossy(&bytes).into_owned();
    let body_val = serde_json::from_str::<Value>(&text).unwrap_or(Value::String(text));

    if status >= 400 {
        return Err(format!("HTTP {status}: {body_val}"));
    }
    Ok(body_val)
}

// Resolve URI fragments before applying JSON Pointer's ~0 / ~1 escapes.
fn follow_refs<'a>(
    spec: &'a Value,
    mut node: &'a Value,
    stack: &mut Vec<&'a Value>,
) -> Result<Option<&'a Value>, String> {
    while let Some(reference) = node.get("$ref").and_then(Value::as_str) {
        let fragment = reference
            .strip_prefix('#')
            .ok_or("External OpenAPI reference unsupported")?;
        let pointer = percent_encoding::percent_decode_str(fragment)
            .decode_utf8()
            .map_err(|_| "Invalid OpenAPI reference")?;
        node = spec
            .pointer(&pointer)
            .ok_or("Unresolved OpenAPI reference")?;
        if stack.iter().any(|prior| std::ptr::eq(*prior, node)) {
            return Ok(None);
        }
        if stack.len() >= 64 {
            return Err("Too many OpenAPI reference hops".into());
        }
        stack.push(node);
    }
    Ok(Some(node))
}
fn resolve_ref<'a>(spec: &'a Value, node: &'a Value) -> Result<&'a Value, String> {
    follow_refs(spec, node, &mut Vec::new())?.ok_or_else(|| "Circular OpenAPI reference".into())
}
fn inline_refs<'a>(
    spec: &'a Value,
    node: &'a Value,
    stack: &mut Vec<&'a Value>,
    budget: &mut usize,
    depth: usize,
) -> Result<Value, String> {
    if depth > 120 || *budget == 0 {
        return Err("Expanded OpenAPI schema too large".into());
    }
    *budget -= 1;
    let prior = stack.len();
    let value = match follow_refs(spec, node, stack)? {
        None => json!({}), // Recursive edge: leave the finite prefix usable.
        Some(Value::Object(map)) => {
            let mut out = Map::new();
            for (k, v) in map {
                out.insert(k.clone(), inline_refs(spec, v, stack, budget, depth + 1)?);
            }
            Value::Object(out)
        }
        Some(Value::Array(items)) => Value::Array(
            items
                .iter()
                .map(|v| inline_refs(spec, v, stack, budget, depth + 1))
                .collect::<Result<_, _>>()?,
        ),
        Some(v) => v.clone(),
    };
    stack.truncate(prior);
    Ok(value)
}

fn sanitize_op_name(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        if ch.is_ascii_alphanumeric() || ch == '_' || ch == '.' {
            out.push(ch);
        } else {
            out.push('_');
        }
    }
    out.trim_matches('_').to_string()
}

fn fallback_op_name(method: &str, path: &str) -> String {
    let parts: Vec<String> = path
        .split('/')
        .filter(|p| !p.is_empty())
        .map(|p| {
            let clean = p.trim_matches(|c| c == '{' || c == '}');
            sanitize_op_name(clean)
        })
        .filter(|p| !p.is_empty())
        .collect();
    if parts.is_empty() {
        method.to_string()
    } else {
        format!("{}_{}", method, parts.join("_"))
    }
}

fn value_to_param_str(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Number(n) => n.to_string(),
        Value::Bool(b) => b.to_string(),
        other => other.to_string(),
    }
}

/// RFC 3986 path-segment percent encoding (prevents path traversal via `/` or `?` or `#`).
fn encode_path_segment(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{:02X}", b));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn follows_local_chains_and_keeps_deep_properties() {
        let spec = json!({"paths":{"/thing":{"get":{"parameters":[{"$ref":"#/p"}]}}},
            "p":{"$ref":"#/a%20b"}, "a b":{"in":"header","name":"X-Label", "schema":{"$ref":"#/row"}},
            "row":{"type":"array","items":{"properties":{"child":{"items":{"properties":{"leaf":{"type":"string"}, "parent":{"$ref":"#/row"}}}}}}}});
        let ops = extract_openapi_operations(&spec.to_string()).unwrap();
        let headers = &ops[0].tool.input_schema["properties"]["headers"];
        assert_eq!(headers["additionalProperties"], false);
        assert_eq!(
            headers["properties"]["X-Label"]["items"]["properties"]["child"]["items"]["properties"]
                ["leaf"]["type"],
            "string"
        );
    }
}
