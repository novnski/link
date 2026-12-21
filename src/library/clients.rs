//! Presentation data for the Clients screen. This is never an authentication,
//! authorization or audit input. Do not retain MCP arguments, tokens, URIs,
//! icons supplied by the client, headers or session IDs.
use crate::engine::LinkEngine;
use axum::http::HeaderMap;
use rusqlite::params;
use serde_json::{Value, json};

#[derive(Clone, Default)]
pub(crate) struct Reported {
    name: Option<String>,
    version: Option<String>,
}

fn printable(v: &Value, limit: usize) -> Option<String> {
    let raw = v.as_str()?.trim();
    if raw.is_empty()
        || raw.len() > limit * 4
        || raw.chars().count() > limit
        || !raw
            .chars()
            .all(|c| c.is_alphanumeric() || " ._-+()".contains(c))
        || raw.split_whitespace().any(|s| s.len() > 52)
        || raw.to_ascii_lowercase().starts_with("bearer ")
        || raw.starts_with("device_")
        || raw.starts_with("sk-")
    {
        return None;
    }
    Some(raw.to_owned())
}
impl Reported {
    fn from_info(info: &Value) -> Self {
        Self {
            name: printable(&info["name"], 80),
            version: printable(&info["version"], 32),
        }
    }
}
pub(crate) struct Observation {
    label: Reported,
    operation: &'static str,
    transport: &'static str,
    init: bool,
}
impl Observation {
    pub(crate) fn new(packet: &Value, legacy: &Reported, transport: &'static str) -> Option<Self> {
        if packet["jsonrpc"] != "2.0" || packet["id"].is_null() {
            return None;
        }
        let m = packet["method"].as_str()?;
        let operation = match m {
            "initialize" => "Initialized",
            "server/discover" => "Discovered Link",
            "tools/list" => "Listed tools",
            "tools/call" => "Requested a tool",
            "resources/list" => "Listed resources",
            "resources/read" => "Read a resource",
            "resources/templates/list" => "Listed templates",
            "prompts/get" => "Read a prompt",
            "prompts/list" => "Listed prompts",
            _ => return None,
        };
        let init = m == "initialize";
        let label = if crate::mcp::modern::selected(packet) {
            Reported::from_info(&packet["params"]["_meta"]["io.modelcontextprotocol/clientInfo"])
        } else if init {
            Reported::from_info(&packet["params"]["clientInfo"])
        } else {
            legacy.clone()
        };
        Some(Self {
            label,
            operation,
            transport,
            init,
        })
    }
    pub(crate) fn http(
        e: &LinkEngine,
        path: &str,
        headers: &HeaderMap,
        packet: &Value,
    ) -> Option<Self> {
        // A diagnostic hint affects this optional history only. The authoritative
        // workspace audit is still written independently for every operation.
        let transport = match headers.get("x-link-source").and_then(|h| h.to_str().ok()) {
            Some("installer") => return None,
            Some("stdio") => "stdio",
            _ => "http",
        };
        let legacy =
            if crate::mcp::modern::selected(packet) || !headers.contains_key("mcp-session-id") {
                Reported::default()
            } else {
                crate::mcp::subscriptions::client(e, path, headers, None)
            };
        Self::new(packet, &legacy, transport)
    }
    pub(crate) fn finish_http(self, e: &LinkEngine, route: &str, headers: &HeaderMap) {
        if self.init {
            crate::mcp::subscriptions::client(e, route, headers, Some(self.label.clone()));
        }
        self.record(e);
    }
    pub(crate) fn finish_stdio(self, e: &LinkEngine, legacy: &mut Reported) {
        if self.init {
            *legacy = self.label.clone();
        }
        self.record(e);
    }
    fn record(self, e: &LinkEngine) {
        if e.revalidate().is_err() {
            return;
        }
        let now = chrono::Utc::now().timestamp_millis();
        let device = e.actor.as_ref().map_or("", |a| a.device_id.as_str());
        let subject = e.actor.as_ref().map(|a| a.subject.as_str());
        let profile = e.scope.as_ref().map(|s| s.slug.as_str());
        let db = e.db.lock();
        // The store is bounded and best effort. A full disk must never turn a
        // completed provider action into a retry.
        let _ = db.execute(
            "INSERT INTO client_observations(created,device,actor,profile,transport,operation,name,version)
             VALUES(?,?,?,?,?,?,?,?)",
            params![now,device,subject,profile,self.transport,self.operation,self.label.name,self.label.version]
        );
    }
}
pub(super) fn recent(e: &LinkEngine) -> Result<Vec<Value>, String> {
    let db = e.db.lock();
    let device = e.actor.as_ref().map_or("", |a| a.device_id.as_str());
    let mut q = db
        .prepare(
            "SELECT created,actor,profile,transport,operation,name,version FROM client_observations
        WHERE device=? AND created>=? ORDER BY id DESC LIMIT 50",
        )
        .map_err(|_| "Activity unavailable")?;
    let cutoff = chrono::Utc::now().timestamp_millis() - 7 * 86400000;
    let rows = q
        .query_map(params![device, cutoff], |r| {
            let name: Option<String> = r.get(5)?;
            Ok(json!({
                "timeMs":r.get::<_,i64>(0)?,
                "subject":r.get::<_,Option<String>>(1)?,
                "profile":r.get::<_,Option<String>>(2)?,
                "transport":r.get::<_,String>(3)?,
                "operation":r.get::<_,String>(4)?,
                "reported":name.is_some(),
                "brand":super::marks::client(name.as_deref().unwrap_or_default()),
                "device":e.actor.as_ref().map(|a|&a.device),
                "name":name.as_deref().unwrap_or("Unknown client"),
                "version":r.get::<_,Option<String>>(6)?
            }))
        })
        .map_err(|_| "Activity unavailable")?;
    rows.collect::<rusqlite::Result<_>>()
        .map_err(|_| "Activity unavailable".into())
}
