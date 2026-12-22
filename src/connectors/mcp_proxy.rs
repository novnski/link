use crate::connectors::McpConnectorConfig;
use crate::crypto::SecretHandleRegistry;
use crate::gateway::sessions::{read_frame, response};
use crate::runtime::DiscoveredTool;
use reqwest::header::HeaderMap;
use serde_json::{Value, json};
use std::collections::HashMap;
use tokio::io::{AsyncWriteExt, BufReader};

// A logging level or content type can also be a tool name, schema key or
// enum value. Never register these public settings as substring redactions.
// Unknown fields stay protected: providers can use arbitrary credential names.
// Linked credentials are registered separately, regardless of their placement.
pub(crate) fn protect_setting(
    secrets: &mut SecretHandleRegistry,
    group: &str,
    name: &str,
    value: &str,
) {
    let public = match group {
        "env" => matches!(
            name.to_ascii_uppercase().as_str(),
            "LOG_LEVEL"
                | "LOGLEVEL"
                | "MCP_LOG_LEVEL"
                | "RUST_LOG"
                | "NODE_ENV"
                | "LANG"
                | "LC_ALL"
                | "TZ"
                | "NO_COLOR"
                | "FORCE_COLOR"
                | "DO_NOT_TRACK"
                | "DISABLE_TELEMETRY"
                | "OTEL_SDK_DISABLED"
        ),
        "headers" => matches!(
            name.to_ascii_lowercase().as_str(),
            "accept" | "accept-encoding" | "accept-language" | "content-type" | "user-agent"
        ),
        _ => false,
    };
    if !public {
        secrets.protect_header(value);
    }
}

impl McpConnectorConfig {
    pub(crate) fn static_secrets(&self) -> SecretHandleRegistry {
        let (group, fields) = match self {
            Self::Http { headers, .. } => ("headers", headers),
            Self::Stdio { env, .. } => ("env", env),
        };
        let mut secrets = SecretHandleRegistry::new();
        for (name, value) in fields {
            protect_setting(&mut secrets, group, name, value);
        }
        secrets
    }
}

/// Discover tools from a remote HTTP or local stdio MCP server.
pub async fn discover_mcp_tools(
    http: &reqwest::Client,
    cfg: &McpConnectorConfig,
    profile: &std::path::Path,
    extra_headers: &HashMap<String, String>,
) -> Result<Vec<DiscoveredTool>, String> {
    let mut secrets = cfg.static_secrets();
    secrets.protect_headers(extra_headers);
    let mut reply = resource_rpc(http, cfg, profile, extra_headers, "tools/list", json!({}))
        .await
        .map_err(|msg| secrets.scrub_output(&msg))?;
    secrets.scrub_value(&mut reply);
    let raw_tools = reply["tools"]
        .as_array()
        .ok_or("Invalid tools/list result")?;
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
            let merged = super::connector_headers(headers, extra_headers, true)?;
            let (session_id, caps) = http_mcp_initialize(http, url, &merged).await?;
            if method == crate::mcp::upstream::CAPABILITIES {
                return Ok(caps);
            }
            if method != "tools/list" {
                return http_mcp_rpc(http, url, &merged, &session_id, method, params).await;
            }
            let mut catalog = ToolPages::default();
            let mut params = params;
            loop {
                let page = http_mcp_rpc(http, url, &merged, &session_id, method, params).await?;
                match catalog.add(page)? {
                    Some(next) => params = next,
                    None => return Ok(json!({"tools":catalog.tools})),
                }
            }
        }
        McpConnectorConfig::Stdio {
            command,
            args,
            env,
            process_scope,
        } => stdio_mcp_request(command, args, env, process_scope, profile, method, params).await,
    }
}

#[derive(Default)]
struct ToolPages {
    tools: Vec<Value>,
    cursors: std::collections::HashSet<String>,
    bytes: usize,
}
impl ToolPages {
    fn add(&mut self, mut page: Value) -> Result<Option<Value>, String> {
        self.bytes += page.to_string().len();
        if self.bytes > 16 * 1024 * 1024 {
            return Err("MCP tool catalog too large".into());
        }
        self.tools.append(
            page["tools"]
                .as_array_mut()
                .ok_or("Invalid tools/list result")?,
        );
        let Some(cursor) = page["nextCursor"].as_str().filter(|c| !c.is_empty()) else {
            return Ok(None);
        };
        if self.cursors.len() >= 19 || !self.cursors.insert(cursor.to_owned()) {
            return Err("Invalid or excessive MCP tool pagination".into());
        }
        Ok(Some(json!({"cursor":cursor})))
    }
}

enum Session {
    Modern,
    Legacy(Option<String>, String),
}
async fn http_mcp_initialize(
    http: &reqwest::Client,
    url: &str,
    headers: &HeaderMap,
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

    let req = http
        .post(url)
        .headers(headers.clone())
        .header("Accept", "application/json, text/event-stream");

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

    let parsed = response(resp, &body["id"]).await;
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
    let parsed = parsed?;
    let caps = parsed["result"]["capabilities"].clone();
    let version = parsed["result"]["protocolVersion"]
        .as_str()
        .unwrap_or("2025-11-25")
        .to_owned();

    // Send notifications/initialized best-effort
    let mut notif = http
        .post(url)
        .header("Accept", "application/json, text/event-stream")
        .header("Content-Type", "application/json");
    if let Some(ref sid) = session_id {
        notif = notif.header("mcp-session-id", sid);
    }
    notif = notif
        .headers(headers.clone())
        .header("mcp-protocol-version", &version);
    let _ = notif
        .json(&json!({
            "jsonrpc": "2.0",
            "method": "notifications/initialized"
        }))
        .send()
        .await;

    Ok((Session::Legacy(session_id, version), caps))
}

async fn http_mcp_rpc(
    http: &reqwest::Client,
    url: &str,
    headers: &HeaderMap,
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
        Session::Legacy(sid, version) => {
            req = req.header("mcp-protocol-version", version);
            if let Some(sid) = sid {
                req = req.header("mcp-session-id", sid);
            }
        }
        Session::Modern => {
            body["params"]["_meta"] = crate::mcp::modern::meta();
            req = req.headers(crate::mcp::modern::headers(&body)?);
        }
    }
    req = req.headers(headers.clone());

    let resp = req
        .json(&body)
        .send()
        .await
        .map_err(|e| format!("MCP HTTP {method} failed: {e}"))?;

    let rpc = response(resp, &body["id"]).await?;
    if let Some(err) = rpc.get("error") {
        return Err(format!("MCP remote error: {err}"));
    }
    Ok(rpc.get("result").cloned().unwrap_or(Value::Null))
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

    let result: Result<Value, String> = async {
        let mut stdin = child
            .stdin
            .take()
            .ok_or_else(|| "Failed to capture stdio MCP stdin".to_string())?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| "Failed to capture stdio MCP stdout".to_string())?;
        let mut reader = BufReader::new(stdout);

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
        // Keep the same child and negotiated session for cursor continuations.
        let mut catalog = ToolPages::default();
        let mut params = params;
        let mut id = 4;
        loop {
            if modern { params["_meta"] = crate::mcp::modern::meta(); }
            let request=json!({"jsonrpc":"2.0","id":id,"method":method,"params":params});
            stdin.write_all(format!("{request}\n").as_bytes()).await.map_err(|e|e.to_string())?;
            stdin.flush().await.map_err(|e|e.to_string())?;
            let mut reply=read_jsonrpc_by_id(&mut reader,id).await?;
            if method != "tools/list" || reply.get("error").is_some() {return Ok(reply)}
            match catalog.add(reply["result"].take())? {
                Some(next)=>{params=next;id+=1;}
                None=>return Ok(json!({"result":{"tools":catalog.tools}})),
            }
        }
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
    lines: &mut BufReader<tokio::process::ChildStdout>,
    expected_id: i64,
) -> Result<Value, String> {
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(20);
    loop {
        let line = tokio::time::timeout_at(deadline, read_frame(lines))
            .await
            .map_err(|_| "Timed out waiting for stdio MCP response")??;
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

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn negotiates_version_filters_sse_and_merges_headers() {
        use axum::{Json, Router, http::HeaderMap, routing::post};
        let router=Router::new().route("/",post(|h:HeaderMap,Json(packet):Json<Value>|async move {
            assert_eq!(h.get_all("authorization").iter().count(),1);
            assert_eq!(h["authorization"],"linked");
            assert_eq!(h.get_all("accept").iter().count(),1);
            if packet["method"]=="initialize" {return json!({"id":1,"result":{"protocolVersion":"2025-06-18","capabilities":{}}}).to_string()}
            assert_eq!(h["mcp-protocol-version"],"2025-06-18");
            if packet["method"]=="notifications/initialized" {return String::new()}
            "data: {\"id\":0,\"result\":false}\n\ndata: {\"id\":2,\r\ndata: \"result\":true}\r\n\r\n".to_string()
        }));
        let listen = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listen.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listen, router).await.unwrap() });
        let cfg = McpConnectorConfig::Http {
            url,
            headers: HashMap::from([
                ("Authorization".into(), "static".into()),
                ("accept".into(), "old".into()),
            ]),
            auth_account_requirement: None,
        };
        let value = resource_rpc(
            &reqwest::Client::new(),
            &cfg,
            std::path::Path::new("."),
            &HashMap::from([("authorization".into(), "linked".into())]),
            "ping",
            json!({}),
        )
        .await
        .unwrap();
        assert_eq!(value, true);
    }
    #[tokio::test]
    async fn bounded_stdio_stops_without_a_newline() {
        let bytes = tokio::io::repeat(b'x');
        let mut reader = BufReader::new(bytes);
        assert_eq!(
            crate::gateway::sessions::read_frame(&mut reader)
                .await
                .unwrap_err(),
            "response_too_large"
        );
    }
}
