//! Explicit composition is a client-side operation. A request can reach one
//! scoped endpoint only. Resource names and continuations are origin-bound.
use crate::{
    cli::{daemon, remotes::Resolved, skills::response},
    config::Config,
    engine::LinkEngine,
    gateway::access,
    ids::{sha256_hex, validate_slug},
};
use axum::{
    Json,
    extract::{Query, State},
    http::StatusCode,
    response::{IntoResponse, Response},
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    fs,
    io::Write,
    path::PathBuf,
    time::{Duration, Instant},
};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

type Result<T> = std::result::Result<T, String>;
const ORIGIN: &str = "io.github.novnski.link/origin";
const HOPS: &str = "io.github.novnski.link/hops";
const DENIED: &str = "Unknown or inactive origin binding. Start a new request.";
const UNAVAILABLE: &str = "Selected source unavailable. No operation was retried.";

pub(crate) async fn describe(
    State(e): State<LinkEngine>,
    Query(q): Query<HashMap<String, String>>,
) -> Response {
    let Some(name) = q.get("profile") else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    let Ok(scope) = e.profile(name, None) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    if !scope.read_only {
        return StatusCode::FORBIDDEN.into_response();
    }
    let db = e.db.lock();
    let Ok((workspace,instance,token))=db.query_row(
        "SELECT (SELECT id FROM workspace), (SELECT id FROM skill_instance), token_hash FROM profiles WHERE slug=?",
        [name],|r|Ok((r.get::<_,Option<String>>(0)?,r.get::<_,String>(1)?,r.get::<_,String>(2)?))
    )else{return StatusCode::SERVICE_UNAVAILABLE.into_response()};
    Json(json!({"workspace":workspace,"profile":name,"binding":hash(&json!([instance,scope,token]))})).into_response()
}
fn hash(v: &Value) -> String {
    sha256_hex(v.to_string().as_bytes())
}
#[derive(Clone, Copy, PartialEq, Eq)]
enum Source {
    Local,
    Team,
}
impl Source {
    fn key(self) -> &'static str {
        match self {
            Self::Local => "local",
            Self::Team => "team",
        }
    }
    fn parse(s: &str) -> Result<Self> {
        match s {
            "local" => Ok(Self::Local),
            "team" => Ok(Self::Team),
            _ => Err("Choose local or team explicitly".into()),
        }
    }
}

struct Endpoint {
    side: Source,
    url: String,
    profile: String,
    http: reqwest::Client,
    remote: Option<Resolved>,
    pin: String,
}
impl Endpoint {
    fn origin(&self) -> Value {
        json!({"source":self.side.key(),"profile":self.profile,"gateway":self.remote.as_ref().map_or("local",|x|&x.name)})
    }
    async fn identity(&self) -> Result<(String, Value)> {
        let req = if self.remote.is_some() {
            self.http.get(format!("{}/v1/me", self.url))
        } else {
            self.http
                .get(format!("{}/api/gateway/bridge", self.url))
                .query(&[("profile", &self.profile)])
        };
        let me = response(req.timeout(Duration::from_secs(4)))
            .await
            .map_err(|_| UNAVAILABLE)?;
        if me["profile"] != self.profile {
            return Err(DENIED.into());
        }
        let id = if let Some(r) = &self.remote {
            if me["workspace"] != r.workspace
                || me["deviceId"] != r.device_id
                || !me["subject"].is_string()
                || !me["credentialId"].is_string()
            {
                return Err(DENIED.into());
            }
            hash(&json!([
                r.url,
                me["workspace"],
                me["deviceId"],
                me["credentialId"],
                me["subject"],
                me["profile"]
            ]))
        } else {
            me["binding"].as_str().ok_or(DENIED)?.into()
        };
        if !self.pin.is_empty() && self.pin != id {
            return Err(DENIED.into());
        }
        Ok((id, me))
    }

    async fn invoke(
        &self,
        method: &str,
        mut params: Value,
        modern: bool,
        mode: &str,
    ) -> Result<Value> {
        if !params.is_object() {
            return Err("Expected parameters".into());
        }
        // Each endpoint receives a fresh request ID and public protocol metadata.
        // Client identity, local inventory and incoming routing hints stay local.
        let caps = &params["_meta"]["io.modelcontextprotocol/clientCapabilities"]["elicitation"];
        let mut meta = if modern {
            super::modern::meta()
        } else {
            json!({})
        };
        if modern && caps.is_object() {
            let mut allowed = json!({});
            for k in ["form", "url"] {
                if caps[k].is_object() {
                    allowed[k] = json!({});
                }
            }
            meta["io.modelcontextprotocol/clientCapabilities"]["elicitation"] = allowed;
        }
        meta[HOPS] = json!(["bridge"]);
        params["_meta"] = meta;
        let request =
            json!({"jsonrpc":"2.0","id":crate::ids::new_call_id(),"method":method,"params":params});
        let mut req = self
            .http
            .post(format!("{}/mcp/{}", self.url, self.profile))
            .query(&[
                ("tool_mode", mode),
                (
                    "elicitation_mode",
                    if self.side == Source::Team {
                        "browser"
                    } else {
                        "model"
                    },
                ),
            ])
            .header("accept", "application/json, text/event-stream")
            .timeout(Duration::from_secs(60));
        if modern {
            req = req.headers(super::modern::headers(&request)?)
        }
        let data = response(req.json(&request))
            .await
            .map_err(|_| UNAVAILABLE)?;
        if data["id"] != request["id"] || data["jsonrpc"] != "2.0" || !data["result"].is_object() {
            return Err("Operation rejected by the selected source".into());
        }
        Ok(data["result"].clone())
    }

    async fn list(
        &self,
        method: &str,
        field: &str,
        modern: bool,
        mode: &str,
    ) -> Result<Vec<Value>> {
        let (before, _) = self.identity().await?;
        let mut params = json!({"limit":100});
        let mut all = vec![];
        let mut cursors = std::collections::HashSet::new();
        for _ in 0..64 {
            let mut result = self.invoke(method, params.clone(), modern, mode).await?;
            let rows = result[field]
                .as_array_mut()
                .ok_or("Invalid source catalog")?;
            for mut entry in std::mem::take(rows) {
                if matches!(field, "tools" | "prompts") {
                    let n = entry["name"].as_str().ok_or("Missing operation name")?;
                    entry["name"] = json!(format!("{}__{n}", self.side.key()));
                    if let Some(uri) = entry["_meta"]["ui"]["resourceUri"].as_str() {
                        entry["_meta"]["ui"]["resourceUri"] = json!(qualify(self.side, uri)?);
                    }
                } else {
                    qualify_resource(self.side, &mut entry)?;
                }
                entry["_meta"][ORIGIN] = self.origin();
                all.push(entry);
                if all.len() > 10000 {
                    return Err("Source catalog too large".into());
                }
            }
            let Some(cursor) = result["nextCursor"].as_str() else {
                if self.identity().await?.0 != before {
                    return Err(DENIED.into());
                }
                return Ok(all);
            };
            if !cursors.insert(cursor.to_owned()) {
                return Err("Repeated catalog cursor".into());
            }
            params["cursor"] = json!(cursor)
        }
        Err("Too many catalog pages".into())
    }
}
fn qualify(side: Source, uri: &str) -> Result<String> {
    let (scheme, rest) = uri.split_once("://").ok_or("Invalid resource URI")?;
    Ok(format!("{scheme}://{}/{rest}", side.key()))
}
fn split_uri(uri: &str) -> Result<(Source, String)> {
    let (scheme, rest) = uri.split_once("://").ok_or(DENIED)?;
    let (name, rest) = rest.split_once('/').ok_or(DENIED)?;
    Ok((Source::parse(name)?, format!("{scheme}://{rest}")))
}
fn qualify_resource(side: Source, v: &mut Value) -> Result<()> {
    if let Some(uri) = v["uriTemplate"].as_str() {
        v["uriTemplate"] = json!(qualify(side, uri)?);
    }
    if let Some(uri) = v["uri"].as_str() {
        v["uri"] = json!(qualify(side, uri)?)
    }
    for field in ["resources", "contents"] {
        if let Some(children) = v[field].as_array_mut() {
            for child in children {
                qualify_resource(side, child)?
            }
        }
    }
    if v["skill"].is_object() {
        qualify_resource(side, &mut v["skill"])?
    }
    Ok(())
}

struct Handle {
    side: Source,
    binding: String,
    method: String,
    raw: String,
    kind: &'static str,
    expires: Instant,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Grant {
    from_profile: String,
    to_remote: String,
    device_id: String,
    credential_id: String,
    subject: String,
    workspace: String,
    read: String,
    send: String,
    field: String,
    content_sha256: String,
    expires_at: i64,
}
struct Bridge {
    local: Endpoint,
    team: Endpoint,
    mode: String,
    handles: HashMap<String, Handle>,
    grant: Option<PathBuf>,
}
fn replace(v: &mut Value, old: &str, new: &str) {
    match v {
        Value::String(s) if s.contains(old) => *s = s.replace(old, new),
        Value::Object(obj) => {
            for item in obj.values_mut() {
                replace(item, old, new)
            }
        }
        Value::Array(arr) => {
            for item in arr {
                replace(item, old, new)
            }
        }
        _ => {}
    }
}
fn name_of(params: &Value) -> String {
    hash(&json!([params["name"], params["arguments"]]))
}
fn exact_call(path: &str, input: Value) -> Value {
    json!({"name":"call","arguments":{"calls":{"path":path,"input":input}}})
}
impl Bridge {
    async fn open(config: &Config, profile: String, grant: Option<PathBuf>) -> Result<Self> {
        if !validate_slug(&profile) || std::env::var_os("LINK_MCP_PARENT").is_some() {
            return Err("Invalid local profile or nested gateway bridge".into());
        }
        let remote = config.remote.as_ref().ok_or("Choose a named gateway")?;
        let mut c = config.clone();
        c.remote = None;
        c.mcp_profile = None;
        let url = daemon::read_service_url(&c).ok_or("Start the local Link service first")?;
        daemon::probe_running_daemon(&c)
            .await
            .ok_or("Cannot verify the local service")?;
        let http = access::client(&c, &url).await?;
        let mut local = Endpoint {
            side: Source::Local,
            url,
            profile,
            http,
            pin: String::new(),
            remote: None,
        };
        let (pin, me) = local
            .identity()
            .await
            .map_err(|_| "Select a read-only profile on the verified local gateway")?;
        if me["workspace"] == remote.workspace
            || config
                .public_origin
                .as_ref()
                .is_some_and(|o| o.base == remote.url)
        {
            return Err("Cannot link a gateway to itself".into());
        }
        local.pin = pin;
        let team = Endpoint {
            side: Source::Team,
            url: remote.url.clone(),
            profile: remote.profile.clone(),
            http: remote.client.clone(),
            remote: Some(remote.clone()),
            pin: String::new(),
        };
        Ok(Self {
            local,
            team,
            mode: config.tool_mode.clone().unwrap_or("codemode".into()),
            handles: HashMap::new(),
            grant,
        })
    }
    fn endpoint(&self, side: Source) -> &Endpoint {
        if side == Source::Local {
            &self.local
        } else {
            &self.team
        }
    }
    fn remember(
        &mut self,
        side: Source,
        binding: &str,
        method: &str,
        batch_call: bool,
        result: &mut Value,
    ) -> Result<()> {
        self.handles.retain(|_, h| h.expires > Instant::now());
        let mut pending: Vec<_> = [
            ("request", "/structuredContent/requestId"),
            ("task", "/task/taskId"),
            ("task", "/taskId"),
            ("state", "/requestState"),
        ]
        .into_iter()
        .filter_map(|(kind, path)| Some((kind, result.pointer(path)?.as_str()?.to_owned())))
        .collect();
        if batch_call
            && let Some(items) = result
                .pointer("/structuredContent/execution/value")
                .and_then(Value::as_array)
        {
            for item in items {
                if matches!(
                    item["status"].as_str(),
                    Some("approval-required" | "input-required")
                ) && let Some(raw) = item["requestId"].as_str()
                {
                    pending.push(("request", raw.to_owned()));
                }
            }
        }
        for (kind, raw) in pending {
            if raw.is_empty() || raw.len() > 65536 || self.handles.len() >= 512 {
                return Err("Too many outstanding operations".into());
            }
            let handle = self
                .handles
                .iter()
                .find(|(_, h)| {
                    h.side == side && h.binding == binding && h.kind == kind && h.raw == raw
                })
                .map(|(k, _)| k.clone())
                .unwrap_or_else(|| format!("bridge-{}", hex::encode(rand::random::<[u8; 24]>())));
            self.handles
                .entry(handle.clone())
                .or_insert_with(|| Handle {
                    side,
                    binding: binding.into(),
                    method: method.into(),
                    raw: raw.clone(),
                    kind,
                    expires: Instant::now() + Duration::from_secs(900),
                });
            replace(result, &raw, &handle);
        }
        Ok(())
    }
    fn resolve(&self, token: &Value, kind: &str, side: Option<Source>) -> Result<&Handle> {
        let key = token.as_str().ok_or(DENIED)?;
        self.handles
            .get(key)
            .filter(|h| {
                h.kind == kind && h.expires > Instant::now() && side.is_none_or(|x| h.side == x)
            })
            .ok_or_else(|| DENIED.into())
    }

    async fn transfer(&mut self, arguments: &Value) -> Result<Value> {
        if arguments.as_object().is_none_or(|o| !o.is_empty()) {
            return Err("Transfer accepts no caller-defined data".into());
        }
        let path = self
            .grant
            .as_ref()
            .ok_or("A private one-use grant is required")?;
        let raw = crate::cli::installation::secret(path)?;
        if raw.len() > 8192 {
            return Err("Invalid transfer grant".into());
        }
        let g: Grant = serde_json::from_str(&raw).map_err(|_| "Invalid transfer grant")?;
        let active = || g.expires_at > chrono::Utc::now().timestamp();
        let (binding, user) = self.team.identity().await?;
        if !active()
            || g.from_profile != self.local.profile
            || self
                .team
                .remote
                .as_ref()
                .is_none_or(|r| r.name != g.to_remote)
            || user["deviceId"] != g.device_id
            || user["credentialId"] != g.credential_id
            || user["subject"] != g.subject
            || user["workspace"] != g.workspace
            || !validate_slug(&g.field)
            || [&g.read, &g.send]
                .iter()
                .any(|p| !p.starts_with("tools.") || p.len() > 512 || p.contains('*'))
        {
            return Err("Transfer grant does not authorize this route".into());
        }
        self.local.identity().await?;
        // Consume before dispatch. A timeout is never grounds to replay a write.
        let mut used = path.as_os_str().to_owned();
        used.push(".used");
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(used)
            .map_err(|_| "Transfer already consumed or unavailable")?;
        file.write_all(sha256_hex(raw.as_bytes()).as_bytes())
            .and_then(|_| file.sync_all())
            .map_err(|_| "Cannot record transfer")?;
        self.grant = None;
        let local = self
            .local
            .invoke(
                "tools/call",
                exact_call(&g.read, json!({})),
                false,
                "codemode",
            )
            .await?;
        let outcome = &local["structuredContent"]["execution"];
        let payload = &outcome["value"]["value"];
        let text = payload
            .as_str()
            .or_else(|| payload["data"]["content"][0]["text"].as_str())
            .ok_or("Expected one text value from the approved read")?;
        if outcome["ok"] != true
            || text.len() > 65536
            || sha256_hex(text.as_bytes()) != g.content_sha256
        {
            return Err("Local value differs from the reviewed bytes".into());
        }
        if !active() || self.team.identity().await?.0 != binding {
            return Err(DENIED.into());
        }
        let mut result = self
            .team
            .invoke(
                "tools/call",
                exact_call(&g.send, json!({(g.field):text})),
                false,
                "codemode",
            )
            .await?;
        self.remember(Source::Team, &binding, &g.send, false, &mut result)?;
        result["_meta"][ORIGIN] = self.team.origin();
        Ok(result)
    }
    async fn listing(&self, method: &str, field: &str, modern: bool) -> Result<Value> {
        let list = async |e: &Endpoint| {
            tokio::time::timeout(
                Duration::from_secs(8),
                e.list(method, field, modern, &self.mode),
            )
            .await
            .ok()
            .and_then(Result::ok)
        };
        let (left, right) = tokio::join!(list(&self.local), list(&self.team));
        let partial = left.is_none() || right.is_none();
        if left.is_none() && right.is_none() {
            return Err(UNAVAILABLE.into());
        }
        let online = right.is_some();
        let mut rows = left.unwrap_or_default();
        rows.extend(right.unwrap_or_default());
        if field == "tools" && online {
            rows.push(json!({"name":"link_team_refresh","description":"Request browser sign-in for your authorized team connection. This never retries a pending operation.","inputSchema":{"type":"object","properties":{"address":{"type":"string"}},"required":["address"],"additionalProperties":false},"_meta":{(ORIGIN):self.team.origin()}}))
        }
        if field == "tools" && self.grant.is_some() && !partial {
            rows.push(json!({"name":"link_transfer","description":"Use the one approved local-to-team transfer. Input and destination are fixed by the private operator grant.","inputSchema":{"type":"object","properties":{},"additionalProperties":false},"annotations":{"readOnlyHint":false,"idempotentHint":false}}))
        }
        Ok(
            json!({(field):rows,"_meta":{"io.github.novnski.link/partial":partial},"cacheScope":"private","ttlMs":0}),
        )
    }
    async fn dispatch(&mut self, packet: &Value) -> Result<Value> {
        let method = packet["method"].as_str().ok_or("Missing method")?;
        let mut p = packet.get("params").cloned().unwrap_or_else(|| json!({}));
        let modern = super::modern::selected(packet);
        if p["_meta"].get(HOPS).is_some() {
            return Err("Nested composition is not allowed".into());
        }
        if modern {
            super::modern::validate(packet).map_err(|_| "Invalid MCP metadata")?
        }
        if method == "tools/call" && p["name"] == "link_team_refresh" {
            self.team.identity().await?;
            let address = p["arguments"]["address"]
                .as_str()
                .filter(|s| {
                    !s.is_empty()
                        && s.len() < 512
                        && s.bytes()
                            .all(|c| c.is_ascii_alphanumeric() || b"-_.".contains(&c))
                })
                .ok_or("Choose one team address")?;
            let reply = response(
                self.team
                    .http
                    .post(format!("{}/api/gateway/auth/refresh", self.team.url))
                    .json(&json!({"address":address,"mode":"link"})),
            )
            .await
            .map_err(|_| UNAVAILABLE)?;
            return Ok(
                json!({"isError":reply["ok"]!=true,"structuredContent":reply,"content":[{"type":"text","text":reply.to_string()}],"_meta":{(ORIGIN):self.team.origin()}}),
            );
        }
        let mut bound = None;
        let source = match method {
            "initialize" | "server/discover" => {
                let mut info = json!({"serverInfo":{"name":"Link","version":env!("CARGO_PKG_VERSION")},"capabilities":{"tools":{},"resources":{},"extensions":{"io.modelcontextprotocol/tasks":{},"io.modelcontextprotocol/skills":{}}},"instructions":"Choose local__ or team__ explicitly. Calls, batches, tasks and code execute within one origin. A disconnected source never falls back. Keep private outputs out of team inputs."});
                if method == "initialize" {
                    info["protocolVersion"] = json!("2025-11-25")
                } else {
                    info["supportedVersions"] = json!([super::modern::VERSION])
                }
                return Ok(info);
            }
            "ping" => return Ok(json!({})),
            "tools/list" => return self.listing(method, "tools", modern).await,
            "resources/list" => return self.listing(method, "resources", modern).await,
            "skills/list" => return self.listing(method, "skills", modern).await,
            "prompts/list" => return self.listing(method, "prompts", modern).await,
            "resources/templates/list" => {
                return self.listing(method, "resourceTemplates", modern).await;
            }
            "skills/get" | "resources/read" => {
                let (side, uri) = split_uri(p["uri"].as_str().ok_or("Missing URI")?)?;
                p["uri"] = json!(uri);
                side
            }
            "tasks/get" | "tasks/result" | "tasks/cancel" | "tasks/update" => {
                let handle = self.resolve(&p["taskId"], "task", None)?;
                bound = Some(handle.binding.clone());
                p["taskId"] = json!(handle.raw);
                handle.side
            }
            "tools/call" | "prompts/get" => {
                let raw = p["name"].as_str().ok_or("Missing operation")?.to_owned();
                if raw == "link_transfer" && method == "tools/call" {
                    return self.transfer(&p["arguments"]).await;
                }
                let (origin, name) = raw.split_once("__").ok_or("Explicit origin required")?;
                let side = Source::parse(origin)?;
                p["name"] = json!(name);
                if name == "resume" {
                    let h = self.resolve(&p["arguments"]["requestId"], "request", Some(side))?;
                    bound = Some(h.binding.clone());
                    p["arguments"]["requestId"] = json!(h.raw);
                }
                side
            }
            _ => return Err("Unsupported operation on the combined endpoint".into()),
        };
        let signature = name_of(&p);
        if method != "tasks/update"
            && (p.get("requestState").is_some() || p.get("inputResponses").is_some())
        {
            let h = self.resolve(&p["requestState"], "state", Some(source))?;
            if h.method != signature {
                return Err(DENIED.into());
            }
            bound = Some(h.binding.clone());
            p["requestState"] = json!(h.raw);
        }
        let e = self.endpoint(source);
        let (binding, _) = e.identity().await?;
        if bound.as_ref().is_some_and(|v| v != &binding) {
            return Err(DENIED.into());
        }
        let batch_call =
            method == "tools/call" && p["name"] == "call" && p["arguments"]["calls"].is_array();
        let mut result = e.invoke(method, p, modern, &self.mode).await?;
        if matches!(method, "resources/read" | "skills/get") {
            qualify_resource(source, &mut result)?
        }
        result["_meta"][ORIGIN] = e.origin();
        self.remember(source, &binding, &signature, batch_call, &mut result)?;
        Ok(result)
    }
    async fn handle(&mut self, request: Value) -> Option<Value> {
        let id = request.get("id")?.clone();
        let result = self.dispatch(&request).await;
        let mut out = match result {
            Ok(result) => json!({"jsonrpc":"2.0","id":id,"result":result}),
            Err(message) => {
                json!({"jsonrpc":"2.0","id":id,"error":{"code":-32000,"message":message}})
            }
        };
        if super::modern::selected(&request)
            && out["result"].is_object()
            && out["result"].get("resultType").is_none()
        {
            out["result"]["resultType"] = json!("complete");
            out["result"]["_meta"]["io.modelcontextprotocol/serverInfo"] =
                json!({"name":"Link","version":env!("CARGO_PKG_VERSION")})
        }
        Some(out)
    }
}
pub(crate) async fn run(config: &Config, profile: String, grant: Option<PathBuf>) -> Result<()> {
    let mut bridge = Bridge::open(config, profile, grant).await?;
    let mut lines = BufReader::new(tokio::io::stdin()).lines();
    let mut stdout = tokio::io::stdout();
    while let Some(line) = lines.next_line().await.map_err(|_| "Cannot read stdio")? {
        let response = match serde_json::from_str::<Value>(&line) {
            Ok(Value::Array(requests)) if !requests.is_empty() && requests.len() <= 100 => {
                let mut batch = vec![];
                for request in requests {
                    if let Some(v) = bridge.handle(request).await {
                        batch.push(v)
                    }
                }
                if batch.is_empty() {
                    continue;
                }
                json!(batch)
            }
            Ok(packet) if packet.is_object() => {
                let Some(reply) = bridge.handle(packet).await else {
                    continue;
                };
                reply
            }
            _ => {
                json!({"jsonrpc":"2.0","id":null,"error":{"code":-32700,"message":"Invalid packet"}})
            }
        };
        stdout
            .write_all(format!("{response}\n").as_bytes())
            .await
            .map_err(|_| "Client disconnected")?;
        stdout.flush().await.map_err(|_| "Client disconnected")?;
    }
    Ok(())
}
