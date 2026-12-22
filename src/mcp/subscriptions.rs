//! Request-scoped subscriptions. Only scope-local snapshots determine which
//! events leave the process. A committed version is an internal wake-up hint.
use crate::{engine::LinkEngine, ids::sha256_hex, workspace::Actor};
use axum::{
    Extension, Json,
    body::Body,
    extract::{Query, State},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, HashMap, VecDeque},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};

type Result<T> = std::result::Result<T, String>;
const SID: &str = "io.modelcontextprotocol/subscriptionId";
const MAX_URIS: usize = 64;
const LIMIT: usize = MAX_URIS + 3;
const MAX_STREAMS: usize = 128;
const LIFETIME: Duration = Duration::from_secs(3600);

pub(crate) fn init(db: &rusqlite::Connection) -> rusqlite::Result<()> {
    db.execute_batch("CREATE TABLE IF NOT EXISTS catalog_epoch(id INTEGER PRIMARY KEY CHECK(id=1),value INTEGER NOT NULL);
    INSERT OR IGNORE INTO catalog_epoch VALUES(1,0);")?;
    // These tables contain definitions, not request history. A rollback also
    // rolls back the wake-up. Do not poll upstream providers on every tick.
    for table in [
        "apps",
        "gateway_tools",
        "gateway_access",
        "tool_review",
        "gateway_connections",
        "shared_skills",
        "tool_ui",
        "native_catalog",
        "member_accounts",
        "profiles",
    ] {
        for op in ["INSERT", "UPDATE", "DELETE"] {
            db.execute_batch(&format!(
                "CREATE TRIGGER IF NOT EXISTS catalog_epoch_{table}_{op} AFTER {op} ON {table}
                BEGIN UPDATE catalog_epoch SET value=value+1 WHERE id=1; END;"
            ))?;
        }
    }
    Ok(())
}
fn epoch(e: &LinkEngine) -> Result<i64> {
    e.db.lock()
        .query_row("SELECT value FROM catalog_epoch WHERE id=1", [], |r| {
            r.get(0)
        })
        .map_err(|_| "Catalog unavailable".into())
}
pub(super) fn identity(e: &LinkEngine) -> Result<String> {
    e.revalidate()?;
    let mut binding = e.scope_id().to_owned();
    if e.actor.is_none()
        && let Some(scope) = &e.scope
    {
        let (settings, version): (String, String) =
            e.db.lock()
                .query_row(
                    "SELECT settings,token_hash FROM profiles WHERE slug=?",
                    [&scope.slug],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .map_err(|_| "Inactive profile")?;
        if serde_json::from_str::<Value>(&settings).ok() != Some(json!(scope)) {
            return Err("Changed profile".into());
        }
        binding.push_str(&version);
        binding.push_str(&settings)
    }
    Ok(sha256_hex(binding.as_bytes()))
}

#[derive(Default)]
pub(crate) struct Registry {
    sessions: Mutex<HashMap<String, Arc<Legacy>>>,
    active: AtomicUsize,
    high_water: AtomicUsize,
    total: AtomicUsize,
}
struct Legacy {
    client: Mutex<crate::library::clients::Reported>,
    route: String,
    binding: String,
    until: Instant,
    closed: AtomicBool,
    attached: AtomicBool,
    uris: Mutex<Vec<String>>,
}
impl Legacy {
    fn live(&self) -> bool {
        !self.closed.load(Ordering::Acquire) && self.until > Instant::now()
    }
}
impl Registry {
    fn find(&self, h: &HeaderMap, path: &str, id: &str) -> Option<Arc<Legacy>> {
        let session = h.get("mcp-session-id")?.to_str().ok()?;
        self.sessions
            .lock()
            .ok()?
            .get(session)
            .filter(|s| s.live() && s.binding == id && s.route == path)
            .cloned()
    }
    fn create(&self, path: &str, binding: String) -> Result<String> {
        let mut sessions = self.sessions.lock().unwrap();
        sessions.retain(|_, row| row.live());
        if sessions.len() >= 2048 {
            return Err("Legacy stream capacity reached".into());
        }
        let key = hex::encode(rand::random::<[u8; 32]>());
        sessions.insert(
            key.clone(),
            Arc::new(Legacy {
                client: Mutex::default(),
                route: path.into(),
                binding,
                until: Instant::now() + LIFETIME,
                closed: AtomicBool::new(false),
                attached: AtomicBool::new(false),
                uris: Mutex::new(vec![]),
            }),
        );
        Ok(key)
    }
}
pub(crate) async fn stats(State(e): State<LinkEngine>) -> Json<Value> {
    let registry = &e.gateway.streams;
    Json(
        json!({"active":registry.active.load(Ordering::Relaxed),"created":registry.total.load(Ordering::Relaxed),"limit":LIMIT,"highWater":registry.high_water.load(Ordering::Relaxed),"maxStreams":MAX_STREAMS}),
    )
}

#[derive(Deserialize, Default, Clone)]
#[serde(default, rename_all = "camelCase")]
struct Filter {
    tools_list_changed: bool,
    prompts_list_changed: bool,
    resources_list_changed: bool,
    resource_subscriptions: Vec<String>,
}
impl Filter {
    fn accepted(&self) -> Value {
        let mut out = json!({});
        if self.tools_list_changed {
            out["toolsListChanged"] = json!(true)
        }
        if self.prompts_list_changed {
            out["promptsListChanged"] = json!(true)
        }
        if self.resources_list_changed {
            out["resourcesListChanged"] = json!(true)
        }
        if !self.resource_subscriptions.is_empty() {
            out["resourceSubscriptions"] = json!(self.resource_subscriptions)
        }
        out
    }
}
#[derive(Default)]
struct View {
    tools: String,
    resources: String,
    prompts: String,
    external: bool,
    files: BTreeMap<String, String>,
}
impl View {
    async fn read(e: &LinkEngine, f: &Filter, legacy: bool) -> Result<Self> {
        let mut out = Self::default();
        if f.tools_list_changed {
            let v = super::protocol::dispatch_checked(
                e,
                json!({"id":1,"method":"tools/list","params":{}}),
            )
            .await
            .ok_or("No listing")?;
            if !v["result"]["tools"].is_array() {
                return Err("Cannot read visible tool list".into());
            }
            out.tools = sha256_hex(v["result"].to_string().as_bytes());
        }
        if legacy
            || f.prompts_list_changed
            || f.resources_list_changed
            || !f.resource_subscriptions.is_empty()
        {
            let remote = super::upstream::snapshot(e).await?;
            out.external = remote.watched;
            out.prompts = sha256_hex(json!(remote.prompts).to_string().as_bytes());
            out.files.extend(remote.resources);
        }
        if legacy || f.resources_list_changed || !f.resource_subscriptions.is_empty() {
            let catalog = e.skill_catalog().await?;
            for entry in catalog.skills {
                for file in entry.files {
                    out.files
                        .insert(super::skills::uri(&entry.key, &file.path), file.digest);
                }
            }
            let ui = super::extensions::resources(e, None).await?;
            out.resources = sha256_hex(json!([out.files, ui]).to_string().as_bytes());
        }
        e.revalidate()?;
        Ok(out)
    }
}

pub(super) struct Listener {
    _admission: crate::limits::Stream,
    engine: LinkEngine,
    id: Option<Value>,
    binding: String,
    current: View,
    version: i64,
    filter: Filter,
    legacy: Option<Arc<Legacy>>,
    pending: VecDeque<Value>,
    done: bool,
    heartbeat: Instant,
    refreshed: Instant,
}
impl Drop for Listener {
    fn drop(&mut self) {
        self.engine
            .gateway
            .streams
            .active
            .fetch_sub(1, Ordering::Relaxed);
        if let Some(ref l) = self.legacy {
            l.attached.store(false, Ordering::Release)
        }
    }
}
impl Listener {
    pub(super) async fn modern(e: LinkEngine, p: &Value) -> Result<Self> {
        super::modern::validate(p).map_err(|_| "Invalid subscription metadata")?;
        let id = p["id"].clone();
        if !(id.is_i64() || id.as_str().is_some_and(|s| s.len() <= 256)) {
            return Err("Expected a bounded subscription ID".into());
        }
        let f: Filter = serde_json::from_value(p["params"]["notifications"].clone())
            .map_err(|_| "Invalid notification filter")?;
        if f.resource_subscriptions.len() > MAX_URIS
            || f.resource_subscriptions.iter().any(|uri| uri.len() > 4096)
        {
            return Err("Too many or invalid resource URIs".into());
        }
        Self::open(e, Some(id), f, None).await
    }
    async fn open(
        e: LinkEngine,
        id: Option<Value>,
        mut filter: Filter,
        legacy: Option<Arc<Legacy>>,
    ) -> Result<Self> {
        let binding = identity(&e)?;
        let version = epoch(&e)?;
        let admission = e.open_stream()?;
        let current = View::read(&e, &filter, legacy.is_some()).await?;
        let mut seen = std::collections::HashSet::new();
        filter
            .resource_subscriptions
            .retain(|u| current.files.contains_key(u) && seen.insert(u.clone()));
        let registry = &e.gateway.streams;
        if registry
            .active
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |n| {
                (n < MAX_STREAMS).then_some(n + 1)
            })
            .is_err()
        {
            return Err("Subscription capacity reached".into());
        }
        registry.total.fetch_add(1, Ordering::Relaxed);
        let mut stream = Self {
            _admission: admission,
            engine: e,
            id,
            binding,
            current,
            version,
            filter,
            legacy,
            pending: VecDeque::new(),
            done: false,
            heartbeat: Instant::now(),
            refreshed: Instant::now(),
        };
        if stream.id.is_some() {
            stream.notify(
                "subscriptions/acknowledged",
                json!({"notifications":stream.filter.accepted()}),
            )
        } else {
            stream.pending.push_back(Value::Null)
        }
        Ok(stream)
    }
    fn notify(&mut self, event: &str, mut params: Value) {
        if let Some(id) = &self.id {
            params["_meta"] = json!({(SID):id})
        }
        self.pending.push_back(
            json!({"jsonrpc":"2.0","method":format!("notifications/{event}"),"params":params}),
        );
        self.engine
            .gateway
            .streams
            .high_water
            .fetch_max(self.pending.len(), Ordering::Relaxed);
    }
    fn finish(&mut self) -> Option<Value> {
        self.done = true;
        self.pending.clear();
        self.id
            .as_ref()
            .map(|id| json!({"jsonrpc":"2.0","id":id,"result":{"_meta":{(SID):id}}}))
    }
    fn valid(&self) -> bool {
        !*self.engine.gateway.stopping.borrow()
            && self.legacy.as_ref().is_none_or(|l| l.live())
            && identity(&self.engine).is_ok_and(|v| v == self.binding)
    }
    // Body polling controls production. Never buffer a history of edits for a
    // client that has stopped reading. One diff contains at most LIMIT entries.
    pub(super) async fn next(&mut self) -> Option<Value> {
        while !self.done {
            if !self.valid() {
                return self.finish();
            }
            if let Some(v) = self.pending.pop_front() {
                return Some(v);
            }
            let Ok(now) = epoch(&self.engine) else {
                return self.finish();
            };
            if self.version != now
                || (self.current.external && self.refreshed.elapsed() > Duration::from_secs(2))
            {
                let Ok(next) = View::read(&self.engine, &self.filter, self.legacy.is_some()).await
                else {
                    return self.finish();
                };
                if !self.valid() {
                    return self.finish();
                }
                self.refreshed = Instant::now();
                if self.filter.prompts_list_changed && self.current.prompts != next.prompts {
                    self.notify("prompts/list_changed", json!({}))
                }
                if self.filter.tools_list_changed && self.current.tools != next.tools {
                    self.notify("tools/list_changed", json!({}))
                }
                if self.filter.resources_list_changed && self.current.resources != next.resources {
                    self.notify("resources/list_changed", json!({}))
                }
                let targets = self
                    .legacy
                    .as_ref()
                    .map(|s| s.uris.lock().unwrap().clone())
                    .unwrap_or_else(|| self.filter.resource_subscriptions.clone());
                for uri in targets {
                    if next
                        .files
                        .get(&uri)
                        .is_some_and(|v| self.current.files.get(&uri) != Some(v))
                    {
                        self.notify("resources/updated", json!({"uri":uri}))
                    }
                }
                self.version = now;
                self.current = next;
                continue;
            }
            if self.heartbeat.elapsed() > Duration::from_secs(3) {
                self.heartbeat = Instant::now();
                return Some(Value::Null);
            }
            tokio::select! {
                _=self.engine.gateway.shutdown()=>return self.finish(),
                _=tokio::time::sleep(Duration::from_millis(180))=>{}
            }
        }
        None
    }
    fn response(self) -> Response {
        let modern = self.id.is_some();
        let body = futures_util::stream::unfold(self, |mut state| async move {
            let item = state.next().await?;
            let frame = if item.is_null() {
                ": keepalive\n\n".into()
            } else {
                format!("event: message\ndata: {item}\n\n")
            };
            Some((Ok::<_, std::convert::Infallible>(frame), state))
        });
        let version = if modern {
            super::modern::VERSION
        } else {
            "2025-11-25"
        };
        (
            [
                ("content-type", "text/event-stream"),
                ("mcp-protocol-version", version),
                ("x-accel-buffering", "no"),
            ],
            Body::from_stream(body),
        )
            .into_response()
    }
}

fn wants_sse(h: &HeaderMap) -> bool {
    h.get_all("accept").iter().any(|a| {
        a.to_str().is_ok_and(|s| {
            s.split(',').any(|piece| {
                piece
                    .split(';')
                    .next()
                    .unwrap_or_default()
                    .trim()
                    .eq_ignore_ascii_case("text/event-stream")
            })
        })
    })
}
fn rpc_error(id: &Value, message: &str) -> Value {
    json!({"jsonrpc":"2.0","id":id,"error":{"code":-32602,"message":message}})
}
pub(crate) async fn modern(e: LinkEngine, h: &HeaderMap, p: &Value) -> Response {
    if !wants_sse(h) {
        return StatusCode::NOT_ACCEPTABLE.into_response();
    }
    if h.contains_key("last-event-id") {
        return StatusCode::BAD_REQUEST.into_response();
    }
    match Listener::modern(e, p).await {
        Ok(listener) => listener.response(),
        Err(reason) => super::modern::http_response(rpc_error(&p["id"], &reason)),
    }
}

pub(crate) async fn session(
    e: &LinkEngine,
    path: &str,
    h: &HeaderMap,
    p: &Value,
) -> Option<Response> {
    let watch = match p["method"].as_str()? {
        "resources/subscribe" => true,
        "resources/unsubscribe" => false,
        _ => return None,
    };
    let Ok(binding) = identity(e) else {
        return Some(StatusCode::UNAUTHORIZED.into_response());
    };
    let Some(stream) = e.gateway.streams.find(h, path, &binding) else {
        return Some(StatusCode::NOT_FOUND.into_response());
    };
    Some(Json(resource(e, &stream, p, watch).await).into_response())
}

async fn resource(e: &LinkEngine, stream: &Legacy, p: &Value, watch: bool) -> Value {
    let id = &p["id"];
    let uri = p["params"]["uri"].as_str().unwrap_or("");
    let permitted = !watch
        || (super::upstream::forwarded(uri)
            && super::upstream::snapshot(e)
                .await
                .is_ok_and(|v| v.resources.contains_key(uri)))
        || e.skill_resources()
            .await
            .is_ok_and(|all| all.iter().any(|file| file["uri"] == uri));
    let mut names = stream.uris.lock().unwrap();
    if !permitted
        || uri.is_empty()
        || uri.len() > 4096
        || watch && !names.iter().any(|n| n == uri) && names.len() >= MAX_URIS
    {
        return rpc_error(id, "Unavailable resource subscription");
    }
    names.retain(|s| s != uri);
    if watch {
        names.push(uri.into());
    }
    json!({"jsonrpc":"2.0","id":id,"result":{}})
}

pub(super) struct LocalLegacy(Arc<Legacy>);
impl LocalLegacy {
    pub(super) async fn open(e: &LinkEngine) -> Result<(Self, Listener)> {
        let s = Arc::new(Legacy {
            client: Mutex::default(),
            route: "stdio".into(),
            binding: identity(e)?,
            until: Instant::now() + LIFETIME,
            closed: AtomicBool::new(false),
            attached: AtomicBool::new(true),
            uris: Mutex::default(),
        });
        let f = Filter {
            tools_list_changed: true,
            prompts_list_changed: true,
            resources_list_changed: true,
            ..Default::default()
        };
        let stream = Listener::open(e.clone(), None, f, Some(s.clone())).await?;
        Ok((Self(s), stream))
    }
    pub(super) async fn update(&self, e: &LinkEngine, packet: &Value) -> Value {
        if !self.0.live() || identity(e).is_err() {
            return rpc_error(&packet["id"], "Disconnected legacy session");
        }
        resource(
            e,
            &self.0,
            packet,
            packet["method"] == "resources/subscribe",
        )
        .await
    }
}

pub(crate) fn client(
    e: &LinkEngine,
    path: &str,
    h: &HeaderMap,
    reported: Option<crate::library::clients::Reported>,
) -> crate::library::clients::Reported {
    let Some(session) = identity(e)
        .ok()
        .and_then(|binding| e.gateway.streams.find(h, path, &binding))
    else {
        return Default::default();
    };
    let mut label = session.client.lock().unwrap();
    if let Some(value) = reported {
        *label = value;
    }
    label.clone()
}

pub(super) fn register(e: &LinkEngine, path: &str) -> Result<String> {
    e.gateway.streams.create(path, identity(e)?)
}
pub(super) fn registered(e: &LinkEngine, path: &str, h: &HeaderMap) -> bool {
    identity(e).is_ok_and(|key| e.gateway.streams.find(h, path, &key).is_some())
}
pub(crate) fn attach(e: &LinkEngine, path: &str, response: &mut Response) -> Result<()> {
    let id = register(e, path)?;
    response
        .headers_mut()
        .insert("mcp-session-id", id.parse().map_err(|_| "Invalid session")?);
    Ok(())
}

pub(crate) async fn companion(
    State(mut e): State<LinkEngine>,
    uri: axum::http::Uri,
    actor: Option<Extension<Actor>>,
    Query(q): Query<HashMap<String, String>>,
    method: axum::http::Method,
    headers: HeaderMap,
) -> Response {
    let delete = method == axum::http::Method::DELETE;
    if headers
        .get("mcp-protocol-version")
        .is_some_and(|s| s == super::modern::VERSION)
        || (!delete && !wants_sse(&headers))
    {
        return StatusCode::METHOD_NOT_ALLOWED.into_response();
    }
    if headers.contains_key("last-event-id") {
        return StatusCode::BAD_REQUEST.into_response();
    }
    if let Some(slug) = uri.path().strip_prefix("/mcp/") {
        let Ok(scope) = e.profile(slug, None) else {
            return StatusCode::NOT_FOUND.into_response();
        };
        e = e.scoped(scope);
    }
    if let Some(Extension(a)) = actor {
        let Ok(next) = e.acting(a) else {
            return StatusCode::UNAUTHORIZED.into_response();
        };
        e = next;
    }
    if let Some(mode) = q.get("tool_mode") {
        if !matches!(mode.as_str(), "codemode" | "direct" | "per-app") {
            return StatusCode::BAD_REQUEST.into_response();
        }
        e.config.tool_mode = Some(mode.clone());
    }
    if delete && !headers.contains_key("mcp-session-id") {
        return StatusCode::OK.into_response();
    }
    let Ok(binding) = identity(&e) else {
        return StatusCode::UNAUTHORIZED.into_response();
    };
    let Some(session) = e.gateway.streams.find(&headers, uri.path(), &binding) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    if delete {
        session.closed.store(true, Ordering::Release);
        if let Some(key) = headers.get("mcp-session-id").and_then(|s| s.to_str().ok()) {
            e.gateway.interactive.close(e.scope_id(), key);
        }
        e.gateway
            .streams
            .sessions
            .lock()
            .unwrap()
            .retain(|_, v| !Arc::ptr_eq(&session, v));
        return StatusCode::OK.into_response();
    }
    if session.attached.swap(true, Ordering::AcqRel) {
        return StatusCode::CONFLICT.into_response();
    }
    let filter = Filter {
        tools_list_changed: true,
        prompts_list_changed: true,
        resources_list_changed: true,
        ..Default::default()
    };
    match Listener::open(e, None, filter, Some(session.clone())).await {
        Ok(stream) => stream.response(),
        Err(_) => {
            session.attached.store(false, Ordering::Release);
            StatusCode::SERVICE_UNAVAILABLE.into_response()
        }
    }
}
