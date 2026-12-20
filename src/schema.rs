use serde_json::{Map, Value};

/// Render a JSON Schema into a concise TypeScript type expression (matching Executor's search/describe).
pub fn render_ts_type(schema: &Value) -> String {
    render_ts_inner(schema, 0)
}

fn render_ts_inner(schema: &Value, depth: usize) -> String {
    if depth > 8 {
        return "unknown".to_string();
    }
    let Some(obj) = schema.as_object() else {
        return "unknown".to_string();
    };

    if let Some(c) = obj.get("const") {
        return serde_json::to_string(c).unwrap_or_else(|_| "unknown".to_string());
    }
    if let Some(Value::Array(variants)) = obj.get("enum") {
        if !variants.is_empty() {
            let parts: Vec<String> = variants
                .iter()
                .map(|v| serde_json::to_string(v).unwrap_or_else(|_| "unknown".to_string()))
                .collect();
            return parts.join(" | ");
        }
    }
    if let Some(Value::Array(variants)) = obj.get("anyOf").or_else(|| obj.get("oneOf")) {
        if !variants.is_empty() {
            let parts: Vec<String> = variants
                .iter()
                .map(|v| render_ts_inner(v, depth + 1))
                .collect();
            return parts.join(" | ");
        }
    }
    if let Some(Value::Array(parts)) = obj.get("allOf") {
        if !parts.is_empty() {
            let rendered: Vec<String> = parts
                .iter()
                .map(|v| render_ts_inner(v, depth + 1))
                .collect();
            return rendered.join(" & ");
        }
    }

    match obj.get("type") {
        Some(Value::String(t)) => render_primitive_or_compound(t, obj, depth),
        Some(Value::Array(types)) => {
            let parts: Vec<String> = types
                .iter()
                .filter_map(|v| v.as_str())
                .map(|t| render_primitive_or_compound(t, obj, depth))
                .collect();
            if parts.is_empty() {
                "unknown".to_string()
            } else {
                parts.join(" | ")
            }
        }
        None => {
            if obj.contains_key("properties") || obj.contains_key("additionalProperties") {
                render_object(obj, depth)
            } else {
                "unknown".to_string()
            }
        }
        _ => "unknown".to_string(),
    }
}

fn render_primitive_or_compound(t: &str, obj: &Map<String, Value>, depth: usize) -> String {
    match t {
        "string" => "string".to_string(),
        "number" | "integer" => "number".to_string(),
        "boolean" => "boolean".to_string(),
        "null" => "null".to_string(),
        "array" => {
            let item = obj
                .get("items")
                .map(|i| render_ts_inner(i, depth + 1))
                .unwrap_or_else(|| "unknown".to_string());
            if item.contains(" | ") || item.contains(" & ") {
                format!("Array<{item}>")
            } else {
                format!("{item}[]")
            }
        }
        "object" => render_object(obj, depth),
        _ => "unknown".to_string(),
    }
}

fn render_object(obj: &Map<String, Value>, depth: usize) -> String {
    let required: Vec<&str> = obj
        .get("required")
        .and_then(|v| v.as_array())
        .map(|arr| arr.iter().filter_map(|x| x.as_str()).collect())
        .unwrap_or_default();

    if let Some(Value::Object(props)) = obj.get("properties") {
        if props.is_empty() {
            return "{}".to_string();
        }
        let mut fields = Vec::with_capacity(props.len());
        for (k, v) in props {
            let opt = if required.contains(&k.as_str()) {
                ""
            } else {
                "?"
            };
            let key_str = if is_valid_ident(k) {
                k.clone()
            } else {
                serde_json::to_string(k).unwrap_or_else(|_| format!("\"{k}\""))
            };
            let ty = render_ts_inner(v, depth + 1);
            fields.push(format!("{key_str}{opt}: {ty}"));
        }
        return format!("{{ {} }}", fields.join("; "));
    }

    if let Some(ap) = obj.get("additionalProperties") {
        match ap {
            Value::Bool(true) => return "Record<string, unknown>".to_string(),
            Value::Bool(false) => return "{}".to_string(),
            other => {
                let ty = render_ts_inner(other, depth + 1);
                return format!("Record<string, {ty}>");
            }
        }
    }

    "Record<string, unknown>".to_string()
}

fn is_valid_ident(s: &str) -> bool {
    let mut chars = s.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    if !first.is_ascii_alphabetic() && first != '_' && first != '$' {
        return false;
    }
    chars.all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '$')
}

/// Render a one-line input type for `search`, returning `(rendered, truncated)`.
pub fn render_search_input(schema: &Value, max_chars: usize) -> (String, bool) {
    let full = render_ts_type(schema);
    if full.chars().count() <= max_chars {
        (full, false)
    } else {
        let cut: String = full.chars().take(max_chars.saturating_sub(1)).collect();
        (format!("{cut}…"), true)
    }
}

/// Render a full TypeScript function signature for `describe`.
pub fn render_tool_signature(
    path: &str,
    input_schema: &Value,
    output_schema: Option<&Value>,
) -> String {
    let input_ts = render_ts_type(input_schema);
    let output_ts = output_schema
        .map(render_ts_type)
        .unwrap_or_else(|| "unknown".to_string());
    format!("{path}(input: {input_ts}): Promise<{output_ts}>")
}

/// Extract the first non-empty line of a description, truncated to `max_chars` (Executor uses 200).
pub fn first_line_summary(desc: &str, max_chars: usize) -> String {
    let line = desc
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or("");
    if line.chars().count() <= max_chars {
        line.to_string()
    } else {
        let cut: String = line.chars().take(max_chars.saturating_sub(1)).collect();
        format!("{cut}…")
    }
}

/// Validate a JSON input value against a JSON Schema (basic structural + required + type checks)
/// and apply default values from `properties.*.default`.
pub fn validate_and_apply_defaults(schema: &Value, input: &Value) -> Result<Value, String> {
    let Some(obj) = schema.as_object() else {
        return Ok(input.clone());
    };
    let schema_type = obj.get("type").and_then(|v| v.as_str());
    if schema_type == Some("object") || obj.contains_key("properties") {
        let mut map = match input {
            Value::Object(m) => m.clone(),
            Value::Null => Map::new(),
            other => {
                return Err(format!(
                    "expected object input, got {}",
                    json_type_name(other)
                ));
            }
        };

        // Apply defaults
        if let Some(Value::Object(props)) = obj.get("properties") {
            for (k, prop_schema) in props {
                if !map.contains_key(k) {
                    if let Some(def) = prop_schema.get("default") {
                        map.insert(k.clone(), def.clone());
                    }
                }
            }
        }

        // Check required
        if let Some(Value::Array(req)) = obj.get("required") {
            let mut missing = Vec::new();
            for r in req {
                if let Some(name) = r.as_str() {
                    if !map.contains_key(name) || map.get(name) == Some(&Value::Null) {
                        // Allow null only if property explicitly allows null
                        let allows_null = obj
                            .get("properties")
                            .and_then(|p| p.get(name))
                            .map(schema_allows_null)
                            .unwrap_or(false);
                        if !map.contains_key(name) || !allows_null {
                            missing.push(name.to_string());
                        }
                    }
                }
            }
            if !missing.is_empty() {
                return Err(format!(
                    "missing required field(s): {}",
                    missing.join(", ")
                ));
            }
        }

        // Validate individual properties
        if let Some(Value::Object(props)) = obj.get("properties") {
            for (k, prop_schema) in props {
                if let Some(val) = map.get(k) {
                    validate_value(prop_schema, val, k)?;
                }
            }
        }

        return Ok(Value::Object(map));
    }

    validate_value(schema, input, "$")?;
    Ok(input.clone())
}

fn schema_allows_null(schema: &Value) -> bool {
    if let Some(obj) = schema.as_object() {
        match obj.get("type") {
            Some(Value::String(t)) if t == "null" => return true,
            Some(Value::Array(arr)) if arr.iter().any(|x| x.as_str() == Some("null")) => {
                return true
            }
            _ => {}
        }
        if let Some(Value::Array(arr)) = obj.get("anyOf").or_else(|| obj.get("oneOf")) {
            if arr.iter().any(schema_allows_null) {
                return true;
            }
        }
    }
    false
}

fn validate_value(schema: &Value, value: &Value, path: &str) -> Result<(), String> {
    let Some(obj) = schema.as_object() else {
        return Ok(());
    };
    if let Some(c) = obj.get("const") {
        if value != c {
            return Err(format!("field '{path}': expected constant {c}"));
        }
    }
    if let Some(Value::Array(variants)) = obj.get("enum") {
        if !variants.contains(value) {
            return Err(format!("field '{path}': value must be one of {variants:?}"));
        }
    }
    if let Some(t) = obj.get("type") {
        let matches = match t {
            Value::String(s) => value_matches_type(value, s),
            Value::Array(arr) => arr
                .iter()
                .filter_map(|v| v.as_str())
                .any(|s| value_matches_type(value, s)),
            _ => true,
        };
        if !matches {
            return Err(format!(
                "field '{path}': expected type {t}, got {}",
                json_type_name(value)
            ));
        }
    }
    if let (Some(Value::String(s)), Some(min_len)) =
        (Some(value), obj.get("minLength").and_then(|v| v.as_u64()))
    {
        if (s.chars().count() as u64) < min_len {
            return Err(format!(
                "field '{path}': string length must be at least {min_len}"
            ));
        }
    }
    Ok(())
}

fn value_matches_type(v: &Value, t: &str) -> bool {
    match t {
        "string" => v.is_string(),
        "number" => v.is_number(),
        "integer" => v.is_i64() || v.is_u64(),
        "boolean" => v.is_boolean(),
        "null" => v.is_null(),
        "array" => v.is_array(),
        "object" => v.is_object(),
        _ => true,
    }
}

fn json_type_name(v: &Value) -> &'static str {
    match v {
        Value::Null => "null",
        Value::Bool(_) => "boolean",
        Value::Number(_) => "number",
        Value::String(_) => "string",
        Value::Array(_) => "array",
        Value::Object(_) => "object",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn renders_ts_signature() {
        let schema = json!({
            "type": "object",
            "properties": {
                "repo": { "type": "string" },
                "limit": { "type": "number" }
            },
            "required": ["repo"]
        });
        let ts = render_ts_type(&schema);
        assert!(ts.contains("repo: string"));
        assert!(ts.contains("limit?: number"));
    }

    #[test]
    fn validates_and_applies_defaults() {
        let schema = json!({
            "type": "object",
            "properties": {
                "name": { "type": "string", "default": "world" }
            },
            "required": ["name"]
        });
        let out = validate_and_apply_defaults(&schema, &json!({})).unwrap();
        assert_eq!(out["name"], "world");
    }
}
