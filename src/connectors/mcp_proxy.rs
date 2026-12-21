use crate::connectors::McpConnectorConfig;
use crate::runtime::DiscoveredTool;
use serde_json::{Value, json};
use std::collections::HashMap;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

/// Discover tools from a remote HTTP or local stdio MCP server.
pub async fn discover_mcp_tools(
    http: &reqwest::Client,
    cfg: &McpConnectorConfig,
    profile: &std::path::Path,
    extra_headers: &HashMap<String, String>,
) -> Result<Vec<DiscoveredTool>, String> {
    let raw_tools = match cfg {
        McpConnectorConfig::Http { url, headers, .. } => {
            let mut merged = headers.clone();
            for (k, v) in extra_headers {
                merged.insert(k.clone(), v.clone());
            }
            let (session_id, _) = http_mcp_initialize(http, url, &merged).await?;
            let mut all_tools = Vec::new();
            let mut cursor: Option<String> = None;
            for _ in 0..20 {
                let params = match &cursor {
                    Some(c) => json!({ "cursor": c }),
                    None => json!({}),
                };
                let resp =
                    http_mcp_rpc(http, url, &merged, &session_id, "tools/list", params).await?;
                if let Some(arr) = resp.get("tools").and_then(|v| v.as_array()) {
                    all_tools.extend(arr.iter().cloned());
                }
                match resp
                    .get("nextCursor")
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.is_empty())
                {
                    Some(next) => cursor = Some(next.to_string()),
                    None => break,
                }
            }
            all_tools
        }
        McpConnectorConfig::Stdio {
            command,
            args,
            env,
            process_scope,
        } => stdio_mcp_request(
            command,
            args,
            env,
            process_scope,
            profile,
            "tools/list",
            json!({}),
        )
        .await?
        .get("tools")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default(),
    };

    let mut out = Vec::with_capacity(raw_tools.len());
    for t in raw_tools {
        let name = t["name"].as_str().unwrap_or_default().to_string();
        if name.is_empty() {
            continue;
        }
        let description = t["description"].as_str().unwrap_or_default().to_string();
        let input_schema = t
            .get("inputSchema")
            .cloned()
            .unwrap_or_else(|| json!({ "type": "object", "properties": {} }));
        let output_schema = t.get("outputSchema").cloned();
        let mut annotations = t
            .get("annotations")
            .filter(|v| v.is_object())
            .cloned()
            .unwrap_or_else(|| json!({}));
        if t["_meta"]["ui"].is_object() {
            annotations["_meta"] = t["_meta"].clone();
        }
        let read_only =
            annotations["readOnlyHint"] == true && annotations["destructiveHint"] != true;
        out.push(DiscoveredTool {
            name,
            kind: if read_only { "query" } else { "mutation" }.to_string(),
            description,
            input_schema,
            output_schema,
            has_approval: !read_only,
            approval_static: None,
            annotations,
        });
    }
    Ok(out)
}

/// Invoke a tool on a remote HTTP or local stdio MCP server.
pub async fn call_mcp_tool(
    http: &reqwest::Client,
    cfg: &McpConnectorConfig,
    profile: &std::path::Path,
    extra_headers: &HashMap<String, String>,
    tool_name: &str,
    input: Value,
) -> Result<Value, String> {
    let params = json!({
        "name": tool_name,
        "arguments": input,
    });
    resource_rpc(http, cfg, profile, extra_headers, "tools/call", params).await
}
pub(crate) async fn resource_rpc(
    http: &reqwest::Client,
    cfg: &McpConnectorConfig,
    profile: &std::path::Path,
    extra_headers: &HashMap<String, String>,
    method: &str,
    params: Value,
) -> Result<Value, String> {
    match cfg {
        McpConnectorConfig::Http { url, headers, .. } => {
            let mut merged = headers.clone();
            for (k, v) in extra_headers {
                merged.insert(k.clone(), v.clone());
            }
            let (session_id, caps) = http_mcp_initialize(http, url, &merged).await?;
            if method == crate::mcp::upstream::CAPABILITIES {
                return Ok(caps);
            }
            http_mcp_rpc(http, url, &merged, &session_id, method, params).await
        }
        McpConnectorConfig::Stdio {
            command,
            args,
            env,
            process_scope,
        } => stdio_mcp_request(command, args, env, process_scope, profile, method, params).await,
    }
}

async fn bounded_text(mut response: reqwest::Response) -> Result<String, String> {
    let mut bytes = Vec::new();
    while let Some(part) = response
        .chunk()
        .await
        .map_err(|_| "Interrupted MCP response")?
    {
        if bytes.len() + part.len() > 16 * 1024 * 1024 {
            return Err("MCP response too large".into());
        }
        bytes.extend_from_slice(&part);
    }
    String::from_utf8(bytes).map_err(|_| "Expected a UTF-8 MCP response".into())
}

enum Session {
    Modern,
    Legacy(Option<String>),
}
async fn http_mcp_initialize(
    http: &reqwest::Client,
    url: &str,
    headers: &HashMap<String, String>,
) -> Result<(Session, Value), String> {
    let body = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "initialize",
        "params": {
            "protocolVersion": "2025-11-25",
            "capabilities": {},
            "clientInfo": { "name": "link", "version": env!("CARGO_PKG_VERSION") }
        }
    });

    let mut req = http
        .post(url)
        .header("Accept", "application/json, text/event-stream")
        .header("Content-Type", "application/json");
    for (k, v) in headers {
        req = req.header(k, v);
    }

    let resp = req
        .json(&body)
        .send()
        .await
        .map_err(|e| format!("MCP HTTP initialize failed: {e}"))?;

    if let Some(reason) = crate::limits::feedback(&resp) {
        return Err(reason);
    }
    let status = resp.status();
    let session_id = resp
        .headers()
        .get("mcp-session-id")
        .and_then(|v| v.to_str().ok())
        .map(String::from);

    let text = bounded_text(resp).await?;

    let parsed = parse_jsonrpc_or_sse(&text);
    if matches!(status.as_u16(), 400 | 404 | 405)
        || parsed.as_ref().is_ok_and(|v| v["error"].is_object())
    {
        let discover = http_mcp_rpc(
            http,
            url,
            headers,
            &Session::Modern,
            "server/discover",
            json!({}),
        )
        .await?;
        if !discover["supportedVersions"]
            .as_array()
            .is_some_and(|a| a.iter().any(|v| v == crate::mcp::modern::VERSION))
        {
            return Err("No compatible MCP version".into());
        }
        return Ok((Session::Modern, discover["capabilities"].clone()));
    }
    if !status.is_success() {
        return Err(format!("MCP HTTP initialize returned {status}"));
    }
    let caps = parsed?["result"]["capabilities"].clone();

    // Send notifications/initialized best-effort
    let mut notif = http
        .post(url)
        .header("Accept", "application/json, text/event-stream")
        .header("Content-Type", "application/json");
    if let Some(ref sid) = session_id {
        notif = notif.header("mcp-session-id", sid);
    }
    for (k, v) in headers {
        notif = notif.header(k, v);
    }
    let _ = notif
        .json(&json!({
            "jsonrpc": "2.0",
            "method": "notifications/initialized"
        }))
        .send()
        .await;

    Ok((Session::Legacy(session_id), caps))
}

async fn http_mcp_rpc(
    http: &reqwest::Client,
    url: &str,
    headers: &HashMap<String, String>,
    session_id: &Session,
    method: &str,
    params: Value,
) -> Result<Value, String> {
    let mut body = json!({
        "jsonrpc": "2.0",
        "id": 2,
        "method": method,
        "params": params,
    });

    let mut req = http
        .post(url)
        .header("Accept", "application/json, text/event-stream")
        .header("Content-Type", "application/json");
    match session_id {
        Session::Legacy(Some(sid)) => req = req.header("mcp-session-id", sid),
        Session::Legacy(None) => {}
        Session::Modern => {
            body["params"]["_meta"] = crate::mcp::modern::meta();
            req = req.headers(crate::mcp::modern::headers(&body)?);
        }
    }
    for (k, v) in headers {
        req = req.header(k, v);
    }

    let resp = req
        .json(&body)
        .send()
        .await
        .map_err(|e| format!("MCP HTTP {method} failed: {e}"))?;

    if let Some(reason) = crate::limits::feedback(&resp) {
        return Err(reason);
    }
    let status = resp.status();
    let text = bounded_text(resp).await?;

    if !status.is_success() {
        return Err(format!("MCP HTTP {method} returned {status}: {text}"));
    }

    let rpc = parse_jsonrpc_or_sse(&text)?;
    if let Some(err) = rpc.get("error") {
        return Err(format!("MCP remote error: {err}"));
    }
    Ok(rpc.get("result").cloned().unwrap_or(Value::Null))
}

fn parse_jsonrpc_or_sse(text: &str) -> Result<Value, String> {
    let trimmed = text.trim();
    if trimmed.starts_with('{') || trimmed.starts_with('[') {
        return serde_json::from_str(trimmed)
            .map_err(|e| format!("Invalid JSON-RPC response: {e}"));
    }
    // Parse SSE `data: {...}` events, taking the last JSON-RPC message with an `id` or `result`/`error`
    let mut last_msg: Option<Value> = None;
    for line in trimmed.lines() {
        if let Some(data) = line.strip_prefix("data:") {
            let d = data.trim();
            if d.is_empty() || d == "[DONE]" {
                continue;
            }
            if let Ok(v) = serde_json::from_str::<Value>(d) {
                if v.get("result").is_some() || v.get("error").is_some() {
                    return Ok(v);
                }
                last_msg = Some(v);
            }
        }
    }
    let preview: String = trimmed.chars().take(200).collect();
    last_msg.ok_or_else(|| format!("Unexpected non-JSON MCP response: {preview}"))
}

async fn stdio_mcp_request(
    command: &str,
    args: &[String],
    env: &HashMap<String, String>,
    process_scope: &Value,
    profile: &std::path::Path,
    method: &str,
    params: Value,
) -> Result<Value, String> {
    let mut cmd = crate::process_scope::command(command, process_scope, profile)?;
    crate::gateway::sessions::child_env(&mut cmd);
    cmd.args(args)
        .envs(env)
        .kill_on_drop(true)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null());

    let mut child = cmd
        .spawn()
        .map_err(|e| format!("Failed to spawn stdio MCP server '{command}': {e}"))?;

    let result = async {
        let mut stdin = child
            .stdin
            .take()
            .ok_or_else(|| "Failed to capture stdio MCP stdin".to_string())?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| "Failed to capture stdio MCP stdout".to_string())?;
        let mut reader = BufReader::new(stdout).lines();

        // 1. initialize
        let init_msg = json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": {
                "protocolVersion": "2025-11-25",
                "capabilities": {},
                "clientInfo": { "name": "link", "version": env!("CARGO_PKG_VERSION") }
            }
        });
        stdin
            .write_all(format!("{init_msg}\n").as_bytes())
            .await
            .map_err(|e| e.to_string())?;
        stdin.flush().await.map_err(|e| e.to_string())?;

        let init = tokio::time::timeout(std::time::Duration::from_secs(5),read_jsonrpc_by_id(&mut reader,1)).await.map_err(|_|"MCP stdio initialization timed out")??;
        let modern=init.get("error").is_some();
        let mut caps=init["result"]["capabilities"].clone();
        if modern{
            let probe=json!({"id":3,"jsonrpc":"2.0","method":"server/discover","params":{"_meta":crate::mcp::modern::meta()}});
            stdin.write_all(format!("{probe}\n").as_bytes()).await.map_err(|e|e.to_string())?;
            stdin.flush().await.map_err(|e|e.to_string())?;
            let probe=tokio::time::timeout(std::time::Duration::from_secs(5),read_jsonrpc_by_id(&mut reader,3)).await.map_err(|_|"MCP stdio discovery timed out")??;
            caps=probe["result"]["capabilities"].clone();
            if !probe["result"]["supportedVersions"].as_array().is_some_and(|a|a.iter().any(|v|v==crate::mcp::modern::VERSION)){return Err("No compatible MCP version".into())}
        }else{
        // 2. notifications/initialized
        let notif = json!({ "jsonrpc": "2.0", "method": "notifications/initialized" });
        stdin
            .write_all(format!("{notif}\n").as_bytes())
            .await
            .map_err(|e| e.to_string())?;

        }
        if method==crate::mcp::upstream::CAPABILITIES{return Ok(json!({"result":caps}))}
        // 3. actual request
        let mut req_msg = json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": method,
            "params": params,
        });
        if modern{req_msg["params"]["_meta"]=crate::mcp::modern::meta()}
        stdin
            .write_all(format!("{req_msg}\n").as_bytes())
            .await
            .map_err(|e| e.to_string())?;
        stdin.flush().await.map_err(|e| e.to_string())?;

        read_jsonrpc_by_id(&mut reader, 2).await
    }
    .await;

    let _ = child.kill().await;
    let _ = child.wait().await;

    let resp = result?;
    if let Some(err) = resp.get("error") {
        return Err(format!("Stdio MCP error: {err}"));
    }
    Ok(resp.get("result").cloned().unwrap_or(Value::Null))
}

async fn read_jsonrpc_by_id(
    lines: &mut tokio::io::Lines<BufReader<tokio::process::ChildStdout>>,
    expected_id: i64,
) -> Result<Value, String> {
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(20);
    loop {
        let next = tokio::time::timeout_at(deadline, lines.next_line())
            .await
            .map_err(|_| "Timed out waiting for stdio MCP response".to_string())?
            .map_err(|e| format!("Stdio MCP read error: {e}"))?;
        let Some(line) = next else {
            return Err("Stdio MCP process closed stdout before responding".to_string());
        };
        let t = line.trim();
        if t.is_empty() || !t.starts_with('{') {
            continue;
        }
        if let Ok(v) = serde_json::from_str::<Value>(t)
            && v.get("id").and_then(|id| id.as_i64()) == Some(expected_id)
        {
            return Ok(v);
        }
    }
}
