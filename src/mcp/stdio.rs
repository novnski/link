use crate::engine::LinkEngine;
use crate::mcp::protocol::handle_mcp_payload;
use serde_json::Value;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

/// Serve MCP over stdio (newline-delimited JSON-RPC 2.0) directly in-process.
/// Used by `link mcp --standalone` or when no background server is targeted.
pub async fn run_stdio_server(engine: LinkEngine) -> Result<(), String> {
    let stdin = tokio::io::stdin();
    let mut stdout = tokio::io::stdout();
    let mut lines = BufReader::new(stdin).lines();

    while let Some(line) = lines.next_line().await.map_err(|e| e.to_string())? {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let parsed: Value = match serde_json::from_str(trimmed) {
            Ok(v) => v,
            Err(e) => {
                let err = serde_json::json!({
                    "jsonrpc": "2.0",
                    "id": Value::Null,
                    "error": { "code": -32700, "message": format!("Parse error: {e}") }
                });
                let out = format!("{err}\n");
                stdout
                    .write_all(out.as_bytes())
                    .await
                    .map_err(|e| e.to_string())?;
                stdout.flush().await.map_err(|e| e.to_string())?;
                continue;
            }
        };

        if let Some(resp) = handle_mcp_payload(&engine, parsed).await {
            let out = format!("{resp}\n");
            stdout
                .write_all(out.as_bytes())
                .await
                .map_err(|e| e.to_string())?;
            stdout.flush().await.map_err(|e| e.to_string())?;
        }
    }

    Ok(())
}

/// Bridge stdio JSON-RPC 2.0 to a running remote/local Link HTTP `/mcp` server.
pub async fn run_stdio_proxy(
    server_url: &str,
    config: &crate::config::Config,
) -> Result<(), String> {
    let mcp_url = format!("{}/mcp", server_url.trim_end_matches('/'));
    let http = crate::gateway::access::client(config, server_url)?;
    let stdin = tokio::io::stdin();
    let mut stdout = tokio::io::stdout();
    let mut lines = BufReader::new(stdin).lines();

    while let Some(line) = lines.next_line().await.map_err(|e| e.to_string())? {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let parsed: Value = match serde_json::from_str(trimmed) {
            Ok(v) => v,
            Err(e) => {
                let err = serde_json::json!({
                    "jsonrpc": "2.0",
                    "id": Value::Null,
                    "error": { "code": -32700, "message": format!("Parse error: {e}") }
                });
                stdout
                    .write_all(format!("{err}\n").as_bytes())
                    .await
                    .map_err(|e| e.to_string())?;
                stdout.flush().await.map_err(|e| e.to_string())?;
                continue;
            }
        };

        let is_notification = parsed.get("id").is_none();
        let resp = http
            .post(&mcp_url)
            .header("Accept", "application/json")
            .header("Content-Type", "application/json")
            .json(&parsed)
            .send()
            .await;

        match resp {
            Ok(r) => {
                if !is_notification {
                    let text = r.text().await.unwrap_or_default();
                    let t = text.trim();
                    if !t.is_empty() {
                        stdout
                            .write_all(format!("{t}\n").as_bytes())
                            .await
                            .map_err(|e| e.to_string())?;
                        stdout.flush().await.map_err(|e| e.to_string())?;
                    }
                }
            }
            Err(e) => {
                if !is_notification {
                    let id = parsed.get("id").cloned().unwrap_or(Value::Null);
                    let err = serde_json::json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "error": { "code": -32000, "message": format!("Link server unreachable at {mcp_url}: {e}") }
                    });
                    stdout
                        .write_all(format!("{err}\n").as_bytes())
                        .await
                        .map_err(|e| e.to_string())?;
                    stdout.flush().await.map_err(|e| e.to_string())?;
                }
            }
        }
    }

    Ok(())
}
