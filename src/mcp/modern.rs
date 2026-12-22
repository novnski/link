//! MCP 2026-07-28. The request envelope, never an earlier session, supplies
//! capabilities. Older clients continue to use the session implementation.
use crate::{engine::LinkEngine, ids::sha256_hex};
use axum::{
    Json,
    http::{HeaderMap, HeaderValue, StatusCode},
    response::{IntoResponse, Response},
};
use base64::{Engine, engine::general_purpose::STANDARD};
use serde_json::{Value, json};

pub const VERSION: &str = "2026-07-28";
const REV: &str = "io.modelcontextprotocol/protocolVersion";
const CLIENT: &str = "io.modelcontextprotocol/clientInfo";
const CAPS: &str = "io.modelcontextprotocol/clientCapabilities";

pub fn meta() -> Value {
    json!({(REV):VERSION,(CLIENT):{"name":"link","version":env!("CARGO_PKG_VERSION")},(CAPS):{}})
}
pub fn selected(packet: &Value) -> bool {
    let meta = &packet["params"]["_meta"];
    meta.get(REV).is_some() || meta.get(CAPS).is_some()
}
/// Reject the entire envelope before any legacy sibling can run.
pub(crate) fn batch_error(packet: &Value) -> Option<Value> {
    packet.as_array()?.iter().any(selected).then(|| {
        problem(
            &Value::Null,
            -32600,
            "Modern MCP requests cannot be batched",
        )
    })
}
fn name(req: &Value) -> Option<&str> {
    let p = &req["params"];
    match req["method"].as_str()? {
        "tools/call" | "prompts/get" => p["name"].as_str(),
        "resources/read" => p["uri"].as_str(),
        _ => None,
    }
}
pub fn headers(packet: &Value) -> Result<HeaderMap, String> {
    let mut h = HeaderMap::new();
    let parse =
        |s: &str| HeaderValue::from_str(s).map_err(|_| "Invalid MCP routing header".to_string());
    h.insert(
        "mcp-protocol-version",
        parse(
            packet["params"]["_meta"][REV]
                .as_str()
                .ok_or("Missing protocol version")?,
        )?,
    );
    h.insert(
        "mcp-method",
        parse(packet["method"].as_str().ok_or("Missing method")?)?,
    );
    if let Some(n) = name(packet) {
        let value = if n.trim() != n
            || n.starts_with("=?base64?")
            || !n
                .bytes()
                .all(|b| b.is_ascii_graphic() || b == b' ' || b == b'\t')
        {
            parse(&format!("=?base64?{}?=", STANDARD.encode(n)))?
        } else {
            parse(n)?
        };
        h.insert("mcp-name", value);
    }
    Ok(h)
}
fn problem(id: &Value, code: i64, message: &str) -> Value {
    json!({"jsonrpc":"2.0","id":id,"error":{"code":code,"message":message}})
}
pub(super) fn validate(packet: &Value) -> Result<(), Value> {
    let id = &packet["id"];
    let m = &packet["params"]["_meta"];
    if packet["jsonrpc"] != "2.0" || packet["method"].as_str().is_none() || packet.is_array() {
        return Err(problem(id, -32600, "Invalid request"));
    }
    if let Some(requested) = m[REV].as_str()
        && requested != VERSION
    {
        let mut v = problem(id, -32022, "Unsupported protocol version");
        v["error"]["data"] = json!({"requested":requested,"supported":[VERSION]});
        return Err(v);
    }
    if m[REV] != VERSION
        || !m[CAPS].is_object()
        || m.get(CLIENT)
            .is_some_and(|c| !c["name"].is_string() || !c["version"].is_string())
    {
        return Err(problem(id, -32602, "Invalid MCP request metadata"));
    }
    if packet["method"] == "initialize" {
        return Err(problem(id, -32601, "Use server/discover"));
    }
    Ok(())
}
pub fn validate_http(h: &HeaderMap, req: &Value) -> Result<(), Value> {
    let bad = || problem(&req["id"], -32020, "HeaderMismatch");
    for (k, want) in &headers(req).map_err(|_| bad())? {
        if h.get_all(k).iter().count() != 1 || h.get(k) != Some(want) {
            return Err(bad());
        }
    }
    if name(req).is_none() && h.contains_key("mcp-name") {
        return Err(bad());
    }
    validate(req)
}
pub fn http_response(value: Value) -> Response {
    let status = match value["error"]["code"].as_i64() {
        Some(-32020 | -32022 | -32600) => StatusCode::BAD_REQUEST,
        Some(-32601) => StatusCode::NOT_FOUND,
        _ => StatusCode::OK,
    };
    (status, [("mcp-protocol-version", VERSION)], Json(value)).into_response()
}
fn signature(engine: &LinkEngine, req: &Value) -> String {
    let p = &req["params"];
    sha256_hex(
        json!([
            engine.scope_id(),
            engine.config.tool_mode,
            req["method"],
            p["name"],
            p["arguments"],
            p["_meta"][CLIENT],
            p["_meta"][CAPS]
        ])
        .to_string()
        .as_bytes(),
    )
}
fn resume(engine: &LinkEngine, req: &Value) -> Result<Value, Value> {
    let id = &req["id"];
    let p = &req["params"];
    let invalid = || problem(id, -32602, "Invalid, stale or unrecognized input state");
    let token = p["requestState"]
        .as_str()
        .filter(|s| s.len() == 64)
        .ok_or_else(invalid)?;
    let path = format!("/input/{token}");
    let (_, saved) = engine.pending_page(&path).ok_or_else(invalid)?;
    if req["method"] != "tools/call"
        || saved["original"] == *id
        || saved["bind"] != signature(engine, req)
    {
        return Err(invalid());
    }
    let answers = p["inputResponses"]
        .as_object()
        .filter(|v| v.len() == 1)
        .ok_or_else(invalid)?;
    let mut answer = answers
        .get(saved["key"].as_str().ok_or_else(invalid)?)
        .cloned()
        .ok_or_else(invalid)?;
    if !matches!(
        answer["action"].as_str(),
        Some("accept" | "cancel" | "decline")
    ) {
        return Err(invalid());
    }
    if answer["action"] == "accept" && !saved["schema"].is_null() {
        let v = answer.get("content").cloned().unwrap_or_else(|| json!({}));
        answer["content"] = crate::schema::validate_and_apply_defaults(&saved["schema"], &v)
            .map_err(|_| invalid())?;
    }
    engine.revalidate().map_err(|_| invalid())?;
    if !engine.claim_page(&path) {
        return Err(invalid());
    }
    if let Some(address) = saved["authorization"].as_str() {
        let status = engine.consent_status(address).map_err(|_| invalid())?;
        engine.revalidate().map_err(|_| invalid())?;
        return Ok(
            json!({"jsonrpc":"2.0","id":id,"result":{"resultType":"complete","content":[{"type":"text","text":status.to_string()}],"structuredContent":status}}),
        );
    }
    Ok(
        json!({"jsonrpc":"2.0","id":id,"method":"tools/call","params":{"name":"resume","arguments":{"requestId":saved["request"],"response":answer}}}),
    )
}

pub async fn handle(engine: &LinkEngine, req: Value) -> Option<Value> {
    if let Err(err) = validate(&req) {
        return Some(err);
    }
    let p = &req["params"];
    let packet = if req["method"] != "tasks/update"
        && (p.get("requestState").is_some() || p.get("inputResponses").is_some())
    {
        match resume(engine, &req) {
            Ok(value) => value,
            Err(err) => return Some(err),
        }
    } else {
        req.clone()
    };
    let mut result = if packet.get("method").is_none() && packet.get("result").is_some() {
        packet
    } else {
        super::protocol::dispatch_checked(engine, packet).await?
    };
    if result.get("result").is_none() {
        return Some(result);
    }
    let data = &result["result"]["structuredContent"];
    let caps = &p["_meta"][CAPS]["elicitation"];
    let form = caps.is_object()
        && (caps.get("form").is_some() || caps.as_object().is_some_and(|v| v.is_empty()));
    if req["method"] == "tools/call"
        && caps["url"].is_object()
        && let Some(hint) = engine.consent_hint(data)
    {
        let key = crate::ids::new_call_id();
        let state = json!({"authorization":hint["address"],"bind":signature(engine,&req),"key":key,"original":req["id"]});
        let Ok(opaque) = engine.handle("input", state, 600000) else {
            return Some(problem(&req["id"], -32603, "Cannot retain sign-in state"));
        };
        result["result"] = json!({"resultType":"input_required","requestState":opaque,"inputRequests":{(key):{"method":"elicitation/create","params":{"mode":"url","message":hint["message"],"url":hint["url"]}}}});
    } else if req["method"] == "tools/call"
        && form
        && data["elicitation"]["mode"] == "form"
        && (engine.actor.is_none() || data["status"] == "input-required")
        && let Some(request) = data["requestId"].as_str()
    {
        let key = crate::ids::new_call_id();
        let state = json!({"request":request,"bind":signature(engine,&req),"key":key,"original":req["id"],"schema":data["elicitation"]["requestedSchema"]});
        let Ok(opaque) = engine.handle("input", state, 600000) else {
            return Some(problem(&req["id"], -32603, "Cannot retain input state"));
        };
        result["result"] = json!({"resultType":"input_required","requestState":opaque,"inputRequests":{(key):{"method":"elicitation/create","params":data["elicitation"]}}});
    } else {
        result["result"]["resultType"] = json!("complete");
    }
    let out = &mut result["result"];
    if req["method"] == "server/discover" {
        out["supportedVersions"] = json!([VERSION]);
        out.as_object_mut()?.remove("protocolVersions");
        out.as_object_mut()?.remove("protocolVersion");
        out.as_object_mut()?.remove("serverInfo");
    }
    if matches!(
        req["method"].as_str(),
        Some(
            "server/discover"
                | "tools/list"
                | "resources/list"
                | "resources/read"
                | "resources/templates/list"
                | "prompts/list"
                | "skills/list"
                | "skills/get"
        )
    ) {
        out["ttlMs"] = json!(0);
        out["cacheScope"] = json!("private");
    }
    out["_meta"]["io.modelcontextprotocol/serverInfo"] =
        json!({"name":"Link","version":env!("CARGO_PKG_VERSION")});
    crate::skill_catalog::hint(engine, &p["_meta"][crate::skill_catalog::HINT], &mut result).await;
    Some(result)
}
