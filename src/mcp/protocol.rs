use super::upstream::{self, Kind};
use crate::builtin::skills::MCP_INSTRUCTIONS;
use crate::engine::{LinkEngine, ResumeResponse};
use serde_json::{Map, Value, json};
use std::collections::HashMap;

pub const SUPPORTED_PROTOCOL_VERSIONS: &[&str] =
    &["2026-07-28", "2025-11-25", "2025-06-18", "2025-03-26"];

/// Handle a single JSON-RPC 2.0 request or batch for the MCP endpoint.
/// Returns `None` for pure notifications (no `id`).
pub async fn handle_mcp_payload(engine: &LinkEngine, payload: Value) -> Option<Value> {
    if let Some(error) = super::modern::batch_error(&payload) {
        return Some(error);
    }
    match payload {
        Value::Array(batch) => {
            let mut responses = Vec::new();
            for item in batch {
                if let Some(resp) = handle_single(engine, item).await {
                    responses.push(resp);
                }
            }
            if responses.is_empty() {
                None
            } else {
                Some(Value::Array(responses))
            }
        }
        single => handle_single(engine, single).await,
    }
}

async fn handle_single(engine: &LinkEngine, req: Value) -> Option<Value> {
    if super::modern::selected(&req) {
        return super::modern::handle(engine, req).await;
    }
    let known = req["params"]["_meta"][crate::skill_catalog::HINT].clone();
    let mut packet = dispatch_checked(engine, req).await?;
    crate::skill_catalog::hint(engine, &known, &mut packet).await;
    if let Some(hint) = engine.consent_hint(&packet["result"]["structuredContent"]) {
        packet["result"]["_meta"]["link/consent"] = hint;
    }
    Some(packet)
}

pub(super) async fn dispatch_checked(engine: &LinkEngine, req: Value) -> Option<Value> {
    if engine.actor.is_none() {
        return dispatch_one(engine, req).await;
    }
    let id = req.get("id").cloned();
    if engine.revalidate().is_err() {
        return id.map(|id| rpc_error(id, -32001, "Access changed"));
    }
    let result = dispatch_one(engine, req).await;
    if engine.revalidate().is_err() {
        return id.map(|id| rpc_error(id, -32001, "Access changed"));
    }
    result
}

async fn dispatch_one(engine: &LinkEngine, req: Value) -> Option<Value> {
    let id = req.get("id").cloned();
    let method = match req.get("method").and_then(|v| v.as_str()) {
        Some(m) => m,
        None => {
            return id.map(|id| rpc_error(id, -32600, "Invalid Request: missing method"));
        }
    };
    let params = req.get("params").cloned().unwrap_or_else(|| json!({}));

    // Notifications (no id) require no response
    if id.is_none() || method.starts_with("notifications/") {
        return None;
    }
    let id = id.unwrap();

    let mode = engine.config.tool_mode.as_deref().unwrap_or("codemode");
    match method {
        "server/discover" => Some(rpc_ok(
            id,
            json!({"protocolVersion":SUPPORTED_PROTOCOL_VERSIONS[0],"protocolVersions":SUPPORTED_PROTOCOL_VERSIONS,"serverInfo":{"name":"Link","version":env!("CARGO_PKG_VERSION")},"capabilities":{"tools":{"listChanged":true},"resources":{"listChanged":true,"subscribe":true},"prompts":{"listChanged":true},"extensions":{"io.modelcontextprotocol/tasks":{},"io.modelcontextprotocol/ui":{},"io.modelcontextprotocol/skills":{}}},"ttlMs":60000}),
        )),
        "tasks/get" | "tasks/result" | "tasks/cancel" | "tasks/update" => Some(
            match engine
                .gateway
                .tasks
                .action(engine.scope_id(), method, &params)
            {
                Ok(v) => rpc_ok(id, v),
                Err(e) => rpc_error(id, -32602, &e),
            },
        ),
        "initialize" => {
            let requested = params
                .get("protocolVersion")
                .and_then(|v| v.as_str())
                .unwrap_or("2025-11-25");
            let negotiated = if SUPPORTED_PROTOCOL_VERSIONS[1..].contains(&requested) {
                requested
            } else {
                "2025-11-25"
            };
            let mut capabilities = if params["capabilities"].is_object() {
                json!({"tools":{"listChanged":true},"resources":{"listChanged":true,"subscribe":true},"prompts":{"listChanged":true}})
            } else {
                json!({"tools":{},"resources":{}})
            };
            if negotiated == "2025-11-25"
                && params["capabilities"]["extensions"]["io.modelcontextprotocol/skills"]
                    .is_object()
            {
                capabilities["extensions"] = json!({"io.modelcontextprotocol/skills":{}});
            }
            Some(rpc_ok(
                id,
                json!({
                    "protocolVersion": negotiated,
                    "capabilities": capabilities,
                    "serverInfo": {
                        "name": "Link",
                        "version": env!("CARGO_PKG_VERSION")
                    },
                    "instructions": if mode=="codemode"{MCP_INSTRUCTIONS}else{"Use tools/list to discover enabled operations. Resume each pause with its requestId. Switch to codemode for the complete catalog."}
                }),
            ))
        }
        "ping" => Some(rpc_ok(id, json!({}))),
        "tools/list" if mode != "codemode" => Some(match super::exposure::catalog(engine).await {
            Ok(c) => rpc_ok(id, c.listing),
            Err(e) => rpc_error(id, -32603, &e),
        }),
        "tools/list" => {
            let mut tools = mcp_tool_definitions();
            if engine.operator_for("connections") {
                tools.push(crate::proposals::tool())
            }
            if engine.operator_for("publish") {
                tools.push(crate::skill_author::tool())
            }
            Some(rpc_ok(id, json!({"tools":tools})))
        }
        "tools/call" => {
            let tool_name = match params.get("name").and_then(|v| v.as_str()) {
                Some(n) => n,
                None => return Some(rpc_error(id, -32602, "Missing tool 'name'")),
            };
            let arguments = params
                .get("arguments")
                .cloned()
                .unwrap_or_else(|| json!({}));
            if params["task"].is_object()
                && mode == "codemode"
                && matches!(tool_name, "call" | "execute")
            {
                return Some(
                    match engine.gateway.tasks.start(engine, tool_name, arguments) {
                        Ok(v) => rpc_ok(id, v),
                        Err(e) => rpc_error(id, -32000, &e),
                    },
                );
            }
            if mode != "codemode" {
                let catalog = match super::exposure::catalog(engine).await {
                    Ok(c) => c,
                    Err(e) => return Some(rpc_error(id, -32603, &e)),
                };
                if !catalog.core.contains(tool_name) {
                    let (leaf, input) = if mode == "direct" {
                        ("", arguments)
                    } else {
                        (
                            arguments["tool"].as_str().unwrap_or(""),
                            arguments.get("input").cloned().unwrap_or_else(|| json!({})),
                        )
                    };
                    let Some(path) = catalog.routes.get(tool_name).and_then(|r| r.get(leaf)) else {
                        return Some(rpc_error(id, -32602, "Unknown or unlisted operation"));
                    };
                    if !input.is_object() {
                        return Some(rpc_error(id, -32602, "Expected object input"));
                    }
                    let mut result = dispatch_mcp_tool(
                        engine,
                        "call",
                        json!({"calls":{"path":path,"input":input}}),
                    )
                    .await;
                    let entry = &result["structuredContent"]["execution"]["value"];
                    if entry["ok"] == false
                        || entry["value"]["isError"] == true
                        || entry["value"]["error"]["code"] == "policy_denied"
                    {
                        result["isError"] = json!(true);
                    }
                    return Some(rpc_ok(id, result));
                }
            }
            let result = dispatch_mcp_tool(engine, tool_name, arguments).await;
            Some(rpc_ok(id, result))
        }
        "prompts/list" | "resources/templates/list" | "skills/list" => {
            let (kind, local) = match method {
                "prompts/list" => (Kind::Prompts, vec![]),
                "resources/templates/list" => (Kind::Templates, vec![]),
                _ => match engine.skill_catalog().await {
                    Ok(catalog) => (
                        Kind::Skills,
                        catalog.skills.iter().map(super::skills::native).collect(),
                    ),
                    Err(_) => return Some(rpc_error(id, -32603, "Catalog unavailable")),
                },
            };
            Some(
                match upstream::listing(engine, kind, &params, local).await {
                    Ok(data) => rpc_ok(id, data),
                    Err(e) => rpc_error(id, -32602, &e),
                },
            )
        }
        "prompts/get" | "skills/get" | "resources/read"
            if method == "prompts/get"
                || params["uri"].as_str().is_some_and(upstream::forwarded) =>
        {
            Some(match upstream::fetch(engine, method, &params).await {
                Ok(data) => rpc_ok(id, data),
                Err(_) => rpc_error(id, -32002, "Content unavailable"),
            })
        }
        "skills/get" => Some(match engine.skill_extension(method, &params).await {
            Ok(data) => rpc_ok(id, data),
            Err(e) => rpc_error(
                id,
                if method == "skills/list" {
                    -32602
                } else {
                    -32002
                },
                &e,
            ),
        }),
        "resources/list" => {
            let skills_val = engine
                .app_skill_data(json!({}))
                .await
                .unwrap_or_else(|_| json!({}));
            let mut resources = Vec::new();
            if let Some(arr) = skills_val.get("skills").and_then(|v| v.as_array()) {
                for s in arr {
                    let slug = s["app"]["slug"].as_str().unwrap_or("link");
                    let name = s["name"].as_str().unwrap_or_default();
                    let desc = s["description"].as_str().unwrap_or_default();
                    resources.push(json!({
                        "uri": format!("skill://{slug}/{name}"),
                        "name": format!("{slug}/{name}"),
                        "description": desc,
                        "mimeType": "text/markdown"
                    }));
                }
            }
            if let Ok(files) = engine.skill_resources().await {
                resources.extend(files);
            }
            if let Ok(Value::Array(ui)) = super::extensions::resources(engine, None).await {
                resources.extend(ui)
            }
            Some(
                match upstream::listing(engine, Kind::Resources, &params, resources).await {
                    Ok(data) => rpc_ok(id, data),
                    Err(e) => rpc_error(id, -32602, &e),
                },
            )
        }
        "resources/read" => {
            let uri = params
                .get("uri")
                .and_then(|v| v.as_str())
                .unwrap_or_default();
            if uri.starts_with("ui://") {
                return Some(
                    match super::extensions::resources(engine, Some(uri)).await {
                        Ok(v) => rpc_ok(id, v),
                        Err(e) => rpc_error(id, -32002, &e),
                    },
                );
            }
            if uri.starts_with("skill://standalone/") && uri.matches('/').count() >= 4
                || uri.starts_with("skill://app/") && uri.matches('/').count() >= 5
            {
                return Some(match engine.skill_extension(method, &params).await {
                    Ok(v) => rpc_ok(id, v),
                    Err(e) => rpc_error(id, -32002, &e),
                });
            }
            if let Some(rest) = uri.strip_prefix("skill://")
                && let Some((slug, name)) = rest.split_once('/')
            {
                match engine
                    .mcp_skills(json!({ "app": slug, "name": name }))
                    .await
                {
                    Ok(val) => {
                        let content = val["content"].as_str().unwrap_or_default();
                        return Some(rpc_ok(
                            id,
                            json!({
                                "contents": [{
                                    "uri": uri,
                                    "mimeType": "text/markdown",
                                    "text": content
                                }]
                            }),
                        ));
                    }
                    Err(e) => return Some(rpc_error(id, -32002, &e)),
                }
            }
            Some(rpc_error(id, -32002, &format!("Resource not found: {uri}")))
        }
        other => Some(rpc_error(id, -32601, &format!("Method not found: {other}"))),
    }
}

pub(super) async fn dispatch_mcp_tool(engine: &LinkEngine, name: &str, args: Value) -> Value {
    let res = match name {
        "link_skill_proposal" if args["action"] == "import-upstream" => {
            upstream::propose(engine, &args).await
        }
        "link_skill_proposal" => engine.skill_proposal(args),
        "link_connections" => engine.propose(args).await,
        "skills" => engine.mcp_skills(args).await,
        "search" => engine.mcp_search(args).await,
        "describe" => {
            let paths: Vec<String> = args
                .get("paths")
                .and_then(|v| v.as_array())
                .map(|a| {
                    a.iter()
                        .filter_map(|x| x.as_str().map(String::from))
                        .collect()
                })
                .unwrap_or_default();
            engine.mcp_describe(paths).await
        }
        "call" => engine.mcp_call(args).await,
        "execute" => {
            let code = match args.get("code").and_then(|v| v.as_str()) {
                Some(c) => c.to_string(),
                None => return tool_error_result("Missing required 'code' string parameter"),
            };
            engine.mcp_execute(code).await
        }
        "resume" => {
            let req_id = match args.get("requestId").and_then(|v| v.as_str()) {
                Some(r) => r.to_string(),
                None => return tool_error_result("Missing required 'requestId' parameter"),
            };
            if args.get("response").is_none()
                && let Some(done) = engine.browser_result(&req_id)
            {
                return format_mcp_tool_success(done, engine.config.max_result_bytes);
            }
            let Some(resp) = args
                .get("response")
                .and_then(|v| serde_json::from_value::<ResumeResponse>(v.clone()).ok())
            else {
                return tool_error_result(
                    "InvalidToolInput: an explicit resume response is required",
                );
            };
            engine.mcp_resume(&req_id, resp).await
        }
        other => Err(format!("Unknown MCP tool '{other}'")),
    };

    match res {
        Ok(val) => format_mcp_tool_success(
            val,
            if matches!(name, "call" | "execute" | "resume") {
                engine.config.max_result_bytes
            } else {
                0
            },
        ),
        Err(msg) => tool_error_result(&msg),
    }
}

/// Compact only at the agent boundary. The script bridge always receives the
/// full result, and hoisted media is never sliced.
fn compact_result(value: &mut Value, limit: usize) {
    if limit == 0 || value["status"] != "completed" {
        return;
    }
    let original = value.to_string().len();
    let budget = limit.saturating_sub(96) / 2;
    if original <= budget {
        return;
    }
    let pointer = if value.pointer("/execution/value/value").is_some() {
        "/execution/value/value"
    } else {
        "/execution/value"
    };
    let mut summary = json!({"truncated":true,"originalBytes":original,"hint":"Use execute to filter or paginate before returning data."});
    fn reduce(v: &mut Value, n: usize) {
        match v {
            Value::String(s) if s.len() > n => {
                let size = s.len();
                s.truncate(s.floor_char_boundary(n));
                s.push_str(&format!(" [truncated {} bytes]", size - s.len()));
            }
            Value::Object(m) => {
                let each = n / m.len().max(1);
                for item in m.values_mut() {
                    reduce(item, each)
                }
            }
            Value::Array(a) => {
                let total = a.len();
                let mut remaining = n;
                let mut keep = 0;
                for item in a.iter() {
                    let bytes = item.to_string().len() + 1;
                    if bytes > remaining {
                        break;
                    }
                    remaining -= bytes;
                    keep += 1;
                }
                a.truncate(keep);
                if total > keep {
                    a.push(json!({"truncated":true,"totalItems":total,"shownItems":keep}));
                }
            }
            _ => {}
        }
    }
    if let Some(v) = value.pointer_mut(pointer) {
        if let Some(a) = v.as_array() {
            summary["totalItems"] = json!(a.len())
        }
        reduce(v, budget.saturating_sub(420) / 2);
        if let Some(a) = v.as_array() {
            summary["shownItems"] = json!(a.len().saturating_sub(usize::from(
                a.last().is_some_and(|v| v["truncated"] == true)
            )))
        }
    }
    for (k, v) in summary.as_object().unwrap() {
        value[k] = v.clone()
    }
    if value.to_string().len() > budget {
        *value = summary
    }
}

/// Format an MCP tool result with native media/resource block extraction (1:1 Executor spec).
fn format_mcp_tool_success(mut value: Value, limit: usize) -> Value {
    let mut media_blocks: Vec<Value> = Vec::new();
    let mut dedup: HashMap<String, usize> = HashMap::new();
    extract_media_blocks(&mut value, &mut media_blocks, &mut dedup);

    compact_result(&mut value, limit);
    let text_json = serde_json::to_string(&value).unwrap_or_else(|_| "{}".to_string());
    let mut content = Vec::with_capacity(1 + media_blocks.len());
    content.push(json!({ "type": "text", "text": text_json }));
    content.extend(media_blocks);

    json!({
        "content": content,
        "structuredContent": value,
        "isError": false
    })
}

fn tool_error_result(msg: &str) -> Value {
    json!({
        "content": [{ "type": "text", "text": msg }],
        "isError": true
    })
}

/// Recursively extract MCP `image`, `audio`, and `resource` (blob) blocks out of JSON
/// into top-level content blocks, replacing them in-place with `{ ..., contentIndex }` (1-based).
fn extract_media_blocks(
    node: &mut Value,
    blocks: &mut Vec<Value>,
    dedup: &mut HashMap<String, usize>,
) {
    match node {
        Value::Array(arr) => {
            for item in arr.iter_mut() {
                extract_media_blocks(item, blocks, dedup);
            }
        }
        Value::Object(map) => {
            if let Some(ty) = map.get("type").and_then(|v| v.as_str()) {
                if (ty == "image" || ty == "audio")
                    && map.get("mimeType").and_then(|v| v.as_str()).is_some()
                    && map.get("data").and_then(|v| v.as_str()).is_some()
                {
                    let mime = map["mimeType"].as_str().unwrap().to_string();
                    let data = map["data"].as_str().unwrap().to_string();
                    let key = format!("{ty}:{mime}:{data}");
                    let idx = if let Some(&existing) = dedup.get(&key) {
                        existing
                    } else {
                        let new_idx = blocks.len() + 1;
                        blocks.push(json!({ "type": ty, "mimeType": mime, "data": data }));
                        dedup.insert(key, new_idx);
                        new_idx
                    };
                    let mut replacement = Map::new();
                    replacement.insert("type".into(), Value::String(ty.to_string()));
                    replacement.insert("mimeType".into(), Value::String(mime));
                    replacement.insert("contentIndex".into(), Value::from(idx));
                    *map = replacement;
                    return;
                }
                if ty == "resource"
                    && let Some(res_obj) = map.get("resource").and_then(|v| v.as_object())
                    && let (Some(uri), Some(blob)) = (
                        res_obj.get("uri").and_then(|v| v.as_str()),
                        res_obj.get("blob").and_then(|v| v.as_str()),
                    )
                {
                    let mime = res_obj
                        .get("mimeType")
                        .and_then(|v| v.as_str())
                        .unwrap_or("application/octet-stream");
                    let key = format!("res:{uri}:{mime}:{blob}");
                    let idx = if let Some(&existing) = dedup.get(&key) {
                        existing
                    } else {
                        let new_idx = blocks.len() + 1;
                        blocks.push(json!({
                            "type": "resource",
                            "resource": { "uri": uri, "mimeType": mime, "blob": blob }
                        }));
                        dedup.insert(key, new_idx);
                        new_idx
                    };
                    let mut replacement = Map::new();
                    replacement.insert("type".into(), Value::String("resource".into()));
                    replacement.insert("resource".into(), json!({ "uri": uri, "mimeType": mime }));
                    replacement.insert("contentIndex".into(), Value::from(idx));
                    *map = replacement;
                    return;
                }
            }
            for (_, v) in map.iter_mut() {
                extract_media_blocks(v, blocks, dedup);
            }
        }
        _ => {}
    }
}

pub fn mcp_tool_definitions() -> Vec<Value> {
    vec![
        json!({
            "name": "skills",
            "description": "Read instructions that apps ship. Pass {} to list every visible skill, { app } to list one app's skills, { app, name } to read SKILL.md, and optional file to read a reference file.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "action":{"type":"string","enum":["status","diff"],"description":"Use status for the scoped catalog validator, or diff with a previous status as baseline."},
                    "baseline":{"type":"object","description":"A prior skills status result from this same identity."},
                    "app": { "type": "string", "description": "App slug (e.g. 'link' or 'executor'). Omit to list every skill." },
                    "name": { "type": "string", "description": "Skill name. Specify key when names coincide." },
                    "key":{"type":"string","description":"A qualified standalone/name or app/slug/name key."},
                    "source":{"type":"string"},
                    "query":{"type":"string"},
                    "cursor":{"type":"string"},
                    "limit":{"type":"integer","minimum":1,"maximum":100},
                    "file": { "type": "string", "description": "Reference file inside the skill (requires app and name)." },
                    "version": { "type": "string" },
                    "revision": { "type": "string" }
                }
            },
            "annotations": {
                "readOnlyHint": true,
                "destructiveHint": false,
                "idempotentHint": true,
                "openWorldHint": true
            }
        }),
        json!({
            "name": "search",
            "description": "Find Link app tools by words in their paths, descriptions and labels. Returns exact paths, one-line descriptions and input types, with each app and its linked accounts listed once. Omit query to list a namespace.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "query": { "type": "string", "description": "Words matched against tool paths, descriptions, input names, and app/account labels." },
                    "namespace": { "type": "string", "description": "App slug, such as 'github', or a sub-namespace such as 'link.apps'." },
                    "limit": { "type": "integer", "minimum": 1, "description": "Most items to return (default 10)." },
                    "offset": { "type": "integer", "minimum": 0, "description": "Matches to skip from a previous page's next.offset." }
                }
            },
            "annotations": {
                "readOnlyHint": true,
                "destructiveHint": false,
                "idempotentHint": false,
                "openWorldHint": true
            }
        }),
        json!({
            "name": "describe",
            "description": "Read the whole description and TypeScript signature, with input and output types, of tools at exact paths from search. Unknown paths are listed in missing with closest matches.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "paths": {
                        "type": "array",
                        "items": { "type": "string" },
                        "minItems": 1,
                        "maxItems": 20,
                        "description": "Exact tool paths from search (at most 20)."
                    }
                },
                "required": ["paths"]
            },
            "annotations": {
                "readOnlyHint": true,
                "destructiveHint": false,
                "idempotentHint": false,
                "openWorldHint": true
            }
        }),
        json!({
            "name": "call",
            "description": "Call Link app tools directly by exact path from search. Pass one { path, input } as calls, or an array of independent calls. Up to four run concurrently. Results follow input order. Show each approval-required or input-required item to the user and resume it separately by requestId.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "calls": {
                        "oneOf": [
                            {
                                "type": "object",
                                "properties": {
                                    "path": { "type": "string", "description": "Exact path from search, e.g. tools.link.apps.list" },
                                    "input": { "description": "Tool input matching its schema." }
                                },
                                "required": ["path"]
                            },
                            {
                                "type": "array",
                                "minItems": 1,
                                "items": {
                                    "type": "object",
                                    "properties": {
                                        "path": { "type": "string" },
                                        "input": {}
                                    },
                                    "required": ["path"]
                                }
                            }
                        ]
                    }
                },
                "required": ["calls"]
            },
            "annotations": {
                "readOnlyHint": false,
                "destructiveHint": true,
                "idempotentHint": false,
                "openWorldHint": true
            }
        }),
        json!({
            "name": "execute",
            "description": "Run a JavaScript program over Link apps where app tools are async functions under tools.<slug>.<tool>(input), plus tools.search and tools.search.describe. Return only the data you need. If approval-required or input-required is returned, call resume with the requestId.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "code": { "type": "string", "description": "JavaScript program body (supports top-level await and return)." }
                },
                "required": ["code"]
            },
            "annotations": {
                "readOnlyHint": false,
                "destructiveHint": true,
                "idempotentHint": false,
                "openWorldHint": true
            }
        }),
        json!({
            "name": "resume",
            "description": "Continue a paused call or execute program using its pending requestId (apr_... or elc_...) and the user's response: { action: 'accept', content?: {...} }, { action: 'decline' }, or { action: 'cancel' }.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "requestId": { "type": "string", "description": "Pending request ID (apr_... or elc_...)." },
                    "response": {
                        "type": "object",
                        "properties": {
                            "action": { "type": "string", "enum": ["accept", "decline", "cancel"] },
                            "content": { "type": "object", "description": "Form fields for accept." }
                        },
                        "required": ["action"]
                    }
                },
                "required": ["requestId", "response"]
            },
            "annotations": {
                "readOnlyHint": false,
                "destructiveHint": true,
                "idempotentHint": false,
                "openWorldHint": true
            }
        }),
    ]
}

fn rpc_ok(id: Value, result: Value) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "result": result
    })
}

pub(super) fn rpc_error(id: Value, code: i64, message: &str) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "error": { "code": code, "message": message }
    })
}
