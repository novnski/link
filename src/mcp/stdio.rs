mod streams;
use crate::engine::LinkEngine;
use crate::mcp::protocol::{handle_mcp_payload, rpc_error};
use serde_json::Value;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

/// Serve MCP over stdio (newline-delimited JSON-RPC 2.0) directly in-process.
/// Used by `mlink mcp --standalone` or when no background server is targeted.
pub async fn run_stdio_server(engine: LinkEngine) -> Result<(), String> {
    let mut prompts = super::interactive::Bridge::default();
    prompts.enabled = engine.config.native_prompts;
    let stdin = tokio::io::stdin();
    let mut stdout = tokio::io::stdout();
    let mut lines = BufReader::new(stdin).lines();

    let mut events = streams::Streams::new();
    let mut reported = crate::library::clients::Reported::default();
    let installer = std::env::var_os("LINK_SETUP_PROBE").is_some();
    while let Some(line) = events.next(&mut lines, &mut stdout).await? {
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

        if let Some(ack) = prompts.acknowledge(&parsed) {
            stdout
                .write_all(format!("{ack}\n").as_bytes())
                .await
                .map_err(|e| e.to_string())?;
            stdout.flush().await.map_err(|e| e.to_string())?;
            continue;
        }
        if events.standalone(&engine, &parsed, &mut stdout).await? {
            continue;
        }
        let modern = super::modern::selected(&parsed);
        let observation = crate::library::clients::Observation::new(&parsed, &reported, "stdio");
        let packet = if modern {
            parsed
        } else {
            prompts.input(parsed)
        };
        if let Some(resp) = handle_mcp_payload(&engine, packet).await {
            if !installer && let Some(event) = observation {
                event.finish_stdio(&engine, &mut reported);
            }
            let resp = if modern {
                resp
            } else {
                prompts.output(resp, engine.actor.is_none())
            };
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
    let http = crate::gateway::access::client(config, server_url).await?;
    run_proxy_with_client(server_url, config, http).await
}

pub(crate) async fn run_proxy_with_client(
    server_url: &str,
    config: &crate::config::Config,
    http: reqwest::Client,
) -> Result<(), String> {
    let mut prompts = super::interactive::Bridge::default();
    prompts.enabled = config.native_prompts;
    let sync = crate::cli::sync::watch::Bridge::open(config).await?;
    let mut mcp_url = format!("{}/mcp", server_url.trim_end_matches('/'));
    if let Some(profile) = &config.mcp_profile {
        mcp_url.push_str(&format!("/{profile}"));
    }
    if let Some(mode) = &config.tool_mode {
        mcp_url.push_str(&format!("?tool_mode={mode}"));
    }
    let mut headers = reqwest::header::HeaderMap::new();
    let stdin = tokio::io::stdin();
    let mut stdout = tokio::io::stdout();
    let mut lines = BufReader::new(stdin).lines();

    let mut events = streams::Streams::new();
    while let Some(line) = events.next(&mut lines, &mut stdout).await? {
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

        if let Some(ack) = prompts.acknowledge(&parsed) {
            stdout
                .write_all(format!("{ack}\n").as_bytes())
                .await
                .map_err(|e| e.to_string())?;
            stdout.flush().await.map_err(|e| e.to_string())?;
            continue;
        }
        if let Some(error) = super::modern::batch_error(&parsed) {
            streams::write(&mut stdout, &error).await?;
            continue;
        }
        let modern_headers = if super::modern::selected(&parsed) {
            match super::modern::headers(&parsed) {
                Ok(h) => Some(h),
                Err(message) => {
                    let code = if parsed["method"].is_string() {
                        -32602
                    } else {
                        -32600
                    };
                    let error = rpc_error(parsed["id"].clone(), code, &message);
                    streams::write(&mut stdout, &error).await?;
                    continue;
                }
            }
        } else {
            None
        };
        if events
            .proxy(&http, &mcp_url, &headers, &parsed, &mut stdout)
            .await?
        {
            continue;
        }
        let modern = modern_headers.is_some();
        let parsed = if modern {
            parsed
        } else {
            prompts.input(parsed)
        };
        let init = parsed["method"] == "initialize";
        if init {
            headers.clear();
        }
        let request = http
            .post(&mcp_url)
            .headers(modern_headers.unwrap_or_else(|| headers.clone()))
            .header(
                "x-link-source",
                if std::env::var_os("LINK_SETUP_PROBE").is_some() {
                    "installer"
                } else {
                    "stdio"
                },
            )
            .header("Accept", "application/json, text/event-stream")
            .json(&parsed);
        let request = if let Some(s) = &sync {
            s.request(request)
        } else {
            request
        };
        let response = request.send().await;
        if let (Some(s), Ok(reply)) = (&sync, &response) {
            s.response(reply).await;
        }
        if let Some(batch) = parsed.as_array() {
            let ids: Vec<_> = batch.iter().filter_map(|item| item.get("id")).collect();
            if !ids.is_empty() {
                if response.as_ref().is_ok_and(|r| r.status().as_u16() == 404) {
                    headers.clear();
                }
                let packet = batch_response(response, &ids)
                    .await
                    .unwrap_or_else(|message| {
                        Value::Array(
                            ids.into_iter()
                                .map(|id| rpc_error(id.clone(), -32000, &message))
                                .collect(),
                        )
                    });
                streams::write(&mut stdout, &packet).await?;
            }
            continue;
        }
        let Some(id) = parsed.get("id") else { continue };
        let result: Result<Value, String> = async {
            let resp = response.map_err(|_| "Link server unreachable")?;
            if modern && !resp.status().is_success() {
                if let Ok(packet) = resp.json::<Value>().await
                    && packet.get("id") == Some(id)
                    && packet["error"].is_object()
                {
                    return Ok(packet);
                }
                return Err("Invalid modern error response".into());
            }
            if !resp.status().is_success() {
                if resp.status().as_u16() == 404 {
                    headers.clear();
                }
                return Err(format!(
                    "Link server returned HTTP {}",
                    resp.status().as_u16()
                ));
            }
            let session = resp.headers().get("mcp-session-id").cloned();
            let protocol = resp.headers().get("mcp-protocol-version").cloned();
            let packet = crate::gateway::sessions::response(resp, id).await?;
            if packet["jsonrpc"] != "2.0"
                || packet.get("result").is_some() == packet.get("error").is_some()
            {
                return Err("Invalid JSON-RPC response".into());
            }
            if !modern && packet.get("error").is_none() {
                if let Some(session) = session {
                    headers.insert("mcp-session-id", session);
                }
                let version = if init {
                    events.negotiated(&packet["result"]["capabilities"]);
                    packet["result"]["protocolVersion"]
                        .as_str()
                        .map(reqwest::header::HeaderValue::from_str)
                        .transpose()
                        .map_err(|_| "Invalid protocol version")?
                        .or(protocol)
                } else {
                    protocol
                };
                if let Some(version) = version {
                    headers.insert("mcp-protocol-version", version);
                }
            }
            Ok(packet)
        }
        .await;
        let packet = result.unwrap_or_else(|message| rpc_error(id.clone(), -32000, &message));
        let packet = if modern {
            packet
        } else {
            prompts.output(packet, config.remote.is_none())
        };
        stdout
            .write_all(format!("{packet}\n").as_bytes())
            .await
            .map_err(|e| e.to_string())?;
        stdout.flush().await.map_err(|e| e.to_string())?;
    }

    Ok(())
}

/// A batch may return in any order. Require exactly one reply for every
/// request, excluding notifications, without replaying any operations.
async fn batch_response(
    response: reqwest::Result<reqwest::Response>,
    ids: &[&Value],
) -> Result<Value, String> {
    let response = response.map_err(|_| "Link server unreachable")?;
    let mut expected = std::collections::HashMap::new();
    for id in ids {
        *expected.entry(*id).or_insert(0usize) += 1;
    }
    crate::gateway::sessions::matching_response(response, |packet| {
        let Some(items) = packet.as_array().filter(|items| items.len() == ids.len()) else {
            return false;
        };
        let mut remaining = expected.clone();
        items.iter().all(|item| {
            let Some(count) = item.get("id").and_then(|id| remaining.get_mut(id)) else {
                return false;
            };
            if *count == 0 {
                return false;
            }
            *count -= 1;
            item["jsonrpc"] == "2.0" && item.get("result").is_some() != item.get("error").is_some()
        })
    })
    .await
}
