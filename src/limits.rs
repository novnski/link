//! Shared admission budgets. Authorization runs first. No per-request payloads
//! enter this module's statistics. Cancellation drops admission permits.
use crate::{db::AppRecord, engine::LinkEngine, runtime::ToolExecOutcome, workspace::Actor};
use axum::{
    Json,
    extract::{Extension, State},
    http::StatusCode,
    response::{IntoResponse, Response},
};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, VecDeque},
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    time::{Duration, Instant, SystemTime},
};

type Result<T> = std::result::Result<T, String>;
const BLOCKED: &str = "Limit policy unavailable";
const RETRY: &str = "RateLimited retryAfterMs=";
const PROVIDER_RETRY: &str = "ProviderRateLimited retryAfterMs=";
const UNKNOWN: &str = "outcome_unknown: check with the provider before retrying";
const ROWS: usize = 8192;
const SPANS: usize = 512;

#[derive(clap::Args, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Command {
    #[arg(value_parser=["status","set","clear","suspend","resume","traces"])]
    action: String,
    /// user:alice, service:worker, provider:docs, tool:docs.read, or on/off for traces
    target: Option<String>,
    #[command(flatten)]
    #[serde(flatten)]
    rule: Rule,
}
#[derive(clap::Args, Default, Debug, Clone, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct Rule {
    #[arg(long)]
    concurrency: Option<u32>,
    #[arg(long)]
    requests: Option<u32>,
    #[arg(long)]
    window_ms: Option<u64>,
    #[arg(long)]
    work: Option<u64>,
    #[arg(long)]
    timeout_ms: Option<u64>,
    #[arg(long)]
    pending: Option<u32>,
    #[arg(long)]
    streams: Option<u32>,
    #[arg(skip)]
    suspended: bool,
}

pub(crate) fn init(db: &Connection) -> rusqlite::Result<()> {
    db.execute_batch("CREATE TABLE IF NOT EXISTS limit_rules(target TEXT PRIMARY KEY,settings TEXT NOT NULL);
    CREATE TABLE IF NOT EXISTS approval_waits(id TEXT PRIMARY KEY,actor TEXT NOT NULL,started INTEGER NOT NULL,tool TEXT NOT NULL);
    CREATE INDEX IF NOT EXISTS approval_actor ON approval_waits(actor);")
}
fn clean(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 200
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
}
fn rule(db: &Connection, key: &str) -> Result<Rule> {
    let text: Option<String> = db
        .query_row(
            "SELECT settings FROM limit_rules WHERE target=?",
            [key],
            |r| r.get(0),
        )
        .optional()
        .map_err(|_| BLOCKED)?;
    text.map(|s| serde_json::from_str(&s).map_err(|_| BLOCKED.into()))
        .unwrap_or_else(|| Ok(Rule::default()))
}
fn tracing(db: &Connection) -> bool {
    db.query_row(
        "SELECT EXISTS(SELECT 1 FROM limit_rules WHERE target='traces')",
        [],
        |r| r.get(0),
    )
    .unwrap_or(false)
}
impl Rule {
    fn checks(&self) -> Result<()> {
        if self
            .window_ms
            .is_some_and(|v| !(100..=86_400_000).contains(&v))
            || self
                .timeout_ms
                .is_some_and(|v| !(25..=3_600_000).contains(&v))
            || self.work.is_some_and(|v| !(1..=1_000_000_000).contains(&v))
            || [self.requests, self.concurrency, self.pending, self.streams]
                .into_iter()
                .flatten()
                .any(|v| !(1..=1_000_000).contains(&v))
        {
            return Err("Invalid limit. Use positive values, a 100 ms to 24 h window and 25 ms to 1 h deadline".into());
        }
        Ok(())
    }
    fn effective(mut self, shared: bool, scope: usize) -> Self {
        if shared {
            self.concurrency.get_or_insert([16, 64, 32][scope]);
            self.requests.get_or_insert([600, 4000, 1200][scope]);
            self.work.get_or_insert([8192, 65536, 32768][scope]);
        }
        self
    }
}
#[derive(Clone, Default)]
pub(crate) struct Limits(Arc<Mutex<Runtime>>);
#[derive(Default)]
struct Runtime {
    buckets: BTreeMap<String, Bucket>,
    spans: VecDeque<Value>,
    throttled: u64,
    streams: BTreeMap<String, u32>,
}
struct Bucket {
    window: Instant,
    used: u32,
    units: u64,
    active: u32,
    charged: u64,
    throttled: u64,
    latency: u64,
    success: Option<i64>,
    failures: u32,
    until: Option<Instant>,
    last: Instant,
}
impl Default for Bucket {
    fn default() -> Self {
        Self {
            window: Instant::now(),
            used: 0,
            units: 0,
            active: 0,
            charged: 0,
            throttled: 0,
            latency: 0,
            success: None,
            failures: 0,
            until: None,
            last: Instant::now(),
        }
    }
}
impl Bucket {
    fn retry(&self) -> u64 {
        self.until.map_or(0, |t| {
            t.saturating_duration_since(Instant::now()).as_millis() as u64
        })
    }
    fn allow(&mut self, rule: &Rule, units: u64, charge: bool, active: bool) -> Result<()> {
        self.last = Instant::now();
        let window = rule.window_ms.unwrap_or(60_000);
        if self.window.elapsed().as_millis() >= window as u128 {
            self.window = Instant::now();
            self.used = 0;
            self.units = 0;
        }
        if rule.suspended {
            return Err("Actor suspended by operator".into());
        }
        if self.retry() > 0 {
            return Err(format!("{RETRY}{}", self.retry()));
        }
        if active && rule.concurrency.is_some_and(|n| self.active >= n) {
            return Err(format!("{RETRY}100 concurrency"));
        }
        if charge
            && (rule.requests.is_some_and(|n| self.used >= n)
                || rule
                    .work
                    .is_some_and(|n| self.units.saturating_add(units) > n))
        {
            return Err(format!(
                "{RETRY}{} window",
                window
                    .saturating_sub(self.window.elapsed().as_millis() as u64)
                    .max(1)
            ));
        }
        Ok(())
    }
    fn status(&self) -> Value {
        json!({"inFlight":self.active,"charged":self.charged,"windowRequests":self.used,"work":self.units,
        "throttled":self.throttled,"retryAfterMs":self.retry(),"latencyMs":self.latency,"lastSuccess":self.success,
        "degraded":self.failures>=3||self.retry()>0})
    }
}
impl Runtime {
    fn span(&mut self, actor: &str, tool: &str, trace: &str, stage: &str, result: &str, ms: u64) {
        if self.spans.len() >= SPANS {
            self.spans.pop_front();
        }
        self.spans.push_back(json!({"actor":actor,"tool":tool,"trace":trace,"stage":stage,"outcome":result,"durationMs":ms,"at":chrono::Utc::now().timestamp_millis()}));
    }
    fn pause(&mut self, provider: &str, ms: u64) {
        let Some(bucket) = self.buckets.get_mut(provider) else {
            return;
        };
        let deadline = Instant::now()
            + Duration::from_millis(
                ms.saturating_add(rand::random_range(0..=80))
                    .min(86_400_000),
            );
        bucket.until = Some(bucket.until.map_or(deadline, |prior| prior.max(deadline)));
    }
}
#[derive(Clone, Default)]
pub(crate) struct Deadline {
    end: Option<Instant>,
    closed: Arc<std::sync::atomic::AtomicBool>,
    cancelled: Option<Arc<dyn Fn() -> bool + Send + Sync>>,
}
impl Deadline {
    pub(crate) fn worker(
        end: Instant,
        cancelled: impl Fn() -> bool + Send + Sync + 'static,
    ) -> Self {
        Self {
            end: Some(end),
            cancelled: Some(Arc::new(cancelled)),
            ..Default::default()
        }
    }
    pub(crate) fn expired(&self) -> bool {
        self.cancelled.as_ref().is_some_and(|f| f())
            || self.closed.load(Ordering::Acquire)
            || self.end.is_some_and(|end| Instant::now() >= end)
    }
    pub(crate) fn remaining(&self) -> Option<Duration> {
        self.end
            .map(|until| until.saturating_duration_since(Instant::now()))
    }
}

pub(crate) struct Permit {
    deadline: Deadline,
    pool: Limits,
    keys: [String; 3],
    trace: String,
    logging: bool,
    start: Instant,
    timeout: Option<u64>,
    active: bool,
}
impl Drop for Permit {
    fn drop(&mut self) {
        self.deadline.closed.store(true, Ordering::Release);
        if self.active {
            let mut state = self.pool.0.lock().unwrap();
            for k in &self.keys {
                if let Some(r) = state.buckets.get_mut(k) {
                    r.active = r.active.saturating_sub(1);
                }
            }
        }
    }
}
impl Permit {
    pub(crate) fn bind(&self, e: &LinkEngine) -> LinkEngine {
        let mut scoped = e.clone();
        scoped.deadline = self.deadline.clone();
        scoped
    }
    fn finish(&self, status: &str, retry: Option<u64>) {
        let ms = self.start.elapsed().as_millis() as u64;
        let mut state = self.pool.0.lock().unwrap();
        let provider = &self.keys[1];
        let mut delay = retry;
        for key in &self.keys {
            let Some(row) = state.buckets.get_mut(key) else {
                continue;
            };
            row.latency = ms;
            if status == "ok" {
                row.success = Some(chrono::Utc::now().timestamp_millis());
                row.failures = 0;
            } else if key == provider && matches!(status, "unknown" | "downstream-error") {
                row.failures = row.failures.saturating_add(1);
                if row.failures >= 3 {
                    delay = Some(500u64 << ((row.failures - 3).min(6)))
                }
            }
        }
        if let Some(ms) = delay {
            state.pause(provider, ms)
        }
        if self.logging {
            state.span(
                &self.keys[0],
                &self.keys[2][5..],
                &self.trace,
                "dispatch",
                status,
                ms,
            )
        }
    }
    pub(crate) async fn run<F>(&self, operation: F) -> Result<ToolExecOutcome>
    where
        F: std::future::Future<Output = Result<ToolExecOutcome>>,
    {
        let result = if let Some(ms) = self.timeout {
            tokio::time::timeout(Duration::from_millis(ms), operation)
                .await
                .unwrap_or_else(|_| Err(UNKNOWN.into()))
        } else {
            operation.await
        };
        if self.deadline.expired() {
            self.finish("unknown", None);
            return Err(UNKNOWN.into());
        }
        let code = match &result {
            Ok(ToolExecOutcome::Completed(v)) => {
                v["error"]["code"].as_str().unwrap_or("").to_owned()
            }
            Ok(_) => {
                self.finish("pending", None);
                return result;
            }
            Err(s) => s.clone(),
        };
        if let Some(delay) = backoff(&code) {
            self.finish("throttled", Some(delay));
            return Err(format!("{RETRY}{delay}"));
        }
        if code.contains("outcome_unknown")
            || matches!(
                code.as_str(),
                "upstream_timeout_check_delivery"
                    | "upstream_unreachable"
                    | "response_interrupted"
                    | "upstream_closed"
            )
        {
            self.finish("unknown", None);
            return Err(UNKNOWN.into());
        }
        let status = if code.starts_with("upstream_http_5") || code.starts_with("HTTP 5") {
            "downstream-error"
        } else if !code.is_empty() || result.is_err() {
            "failed"
        } else {
            "ok"
        };
        self.finish(status, None);
        result
    }
}
fn backoff(error: &str) -> Option<u64> {
    let value = error.split_once(PROVIDER_RETRY)?.1;
    value
        .split(|c: char| !c.is_ascii_digit())
        .next()?
        .parse::<u64>()
        .ok()
        .map(|v| v.clamp(1, 86_400_000))
}
pub(crate) fn feedback(r: &reqwest::Response) -> Option<String> {
    let header = r.headers().get("retry-after").and_then(|s| s.to_str().ok());
    if r.status().as_u16() != 429 && !(r.status().as_u16() == 503 && header.is_some()) {
        return None;
    }
    let delay = header
        .and_then(|v| {
            v.parse::<u64>()
                .ok()
                .map(|s| s.saturating_mul(1000))
                .or_else(|| {
                    httpdate::parse_http_date(v).ok().map(|when| {
                        when.duration_since(SystemTime::now())
                            .unwrap_or_default()
                            .as_millis() as u64
                    })
                })
        })
        .unwrap_or(1000)
        .clamp(1, 86_400_000);
    Some(format!("{PROVIDER_RETRY}{delay}"))
}

pub(crate) struct Stream {
    pool: Limits,
    actor: String,
}
impl Drop for Stream {
    fn drop(&mut self) {
        let mut s = self.pool.0.lock().unwrap();
        if let Some(n) = s.streams.get_mut(&self.actor) {
            *n = n.saturating_sub(1);
            if *n == 0 {
                s.streams.remove(&self.actor);
            }
        }
    }
}
pub(crate) struct Network {
    engine: LinkEngine,
    app: AppRecord,
    operation: String,
    seen: AtomicUsize,
}
impl Network {
    pub(crate) fn new(e: &LinkEngine, app: &AppRecord, operation: &str) -> Self {
        Self {
            engine: e.clone(),
            app: app.clone(),
            operation: operation.to_owned(),
            seen: AtomicUsize::new(0),
        }
    }
    pub(crate) fn deadline(&self) -> Deadline {
        self.engine.deadline.clone()
    }
    pub(crate) fn next(&self) -> Result<()> {
        if self.engine.deadline.expired() {
            return Err(UNKNOWN.into());
        }
        self.engine.revalidate()?;
        // The enclosing call paid for the first dispatch. Additional HTTP
        // requests consume rate/work units under its existing concurrency slot.
        if self.seen.fetch_add(1, Ordering::Relaxed) > 0 {
            self.engine
                .admit(&self.app, &self.operation, &Value::Null, false, true)?;
        }
        Ok(())
    }
}
impl LinkEngine {
    fn actor_key(&self) -> String {
        if let Some(a) = &self.actor {
            format!(
                "{}:{}",
                if a.role == "service" {
                    "service"
                } else {
                    "user"
                },
                a.subject
            )
        } else if let Some(p) = &self.scope {
            format!("profile:{}", p.slug)
        } else {
            "owner:local".into()
        }
    }
    pub(crate) fn admit(
        &self,
        app: &AppRecord,
        op: &str,
        input: &Value,
        resumed: bool,
        additional: bool,
    ) -> Result<Permit> {
        let mut label = format!("{}.{op}", app.slug);
        let actor = self.actor_key();
        let keys;
        let rules;
        let logging;
        {
            let db = self.db.lock();
            logging = tracing(&db);
            if !clean(&label) || !op.starts_with("schedule.") && !db.query_row(
                "SELECT EXISTS(SELECT 1 FROM tool_search_fts WHERE path=?1 UNION ALL SELECT 1 FROM gateway_tools WHERE path=?1)",
                [format!("tools.{label}")],|r|r.get::<_,bool>(0)).unwrap_or(false){
                label=format!("{}.unlisted",app.slug)
            }
            keys = [
                actor,
                format!("provider:{}", app.slug),
                format!("tool:{label}"),
            ];
            rules = [
                rule(&db, &keys[0])?,
                rule(&db, &keys[1])?,
                rule(&db, &keys[2])?,
            ];
        }
        let pool = self.gateway.limits.clone();
        let mut s = pool.0.lock().unwrap();
        if s.buckets.len() + 3 >= ROWS {
            s.buckets
                .retain(|_, b| b.active != 0 || b.last.elapsed() < Duration::from_secs(86_400));
            if s.buckets.len() + 3 >= ROWS {
                return Err("RateLimited operator capacity reached".into());
            }
        }
        let cost = 1 + input.to_string().len() as u64 / 4096;
        let mut timeout = self.deadline.remaining().map(|d| d.as_millis() as u64);
        if self.deadline.expired() {
            return Err(UNKNOWN.into());
        }
        for (i, setting) in rules.into_iter().enumerate() {
            let cfg = setting.effective(
                self.actor.is_some() || self.scope.is_some() && self.config.public_origin.is_some(),
                i,
            );
            if let Some(ms) = cfg.timeout_ms {
                timeout = Some(timeout.map_or(ms, |v: u64| v.min(ms)))
            }
            let row = s.buckets.entry(keys[i].clone()).or_default();
            if let Err(reason) = row.allow(&cfg, cost, !resumed, !additional) {
                row.throttled += 1;
                s.throttled += 1;
                if logging {
                    s.span(
                        &keys[0],
                        &label,
                        &self.audit.trace,
                        "policy",
                        "throttled",
                        0,
                    )
                }
                return Err(reason);
            }
        }
        for key in &keys {
            let b = s.buckets.get_mut(key).unwrap();
            if !additional {
                b.active += 1;
            }
            if !resumed {
                b.charged += 1;
                b.used = b.used.saturating_add(1);
                b.units = b.units.saturating_add(cost);
            }
        }
        if logging {
            s.span(
                &keys[0],
                &label,
                &self.audit.trace,
                "policy",
                if resumed { "resumed" } else { "allowed" },
                0,
            )
        }
        drop(s);
        Ok(Permit {
            deadline: Deadline {
                end: timeout.map(|ms| Instant::now() + Duration::from_millis(ms)),
                cancelled: self.deadline.cancelled.clone(),
                ..Default::default()
            },
            pool,
            keys,
            trace: self.audit.trace.clone(),
            logging,
            start: Instant::now(),
            timeout,
            active: !additional,
        })
    }
    pub(crate) fn worker_slot(&self) -> Result<(Stream, u64)> {
        let owner = self.actor_key();
        let cfg = rule(&self.db.lock(), &owner)?;
        if cfg.suspended {
            return Err("Actor suspended by operator".into());
        }
        let shared =
            self.actor.is_some() || self.scope.is_some() && self.config.public_origin.is_some();
        let ceiling = if shared { 4 } else { 16 };
        let cap = cfg.concurrency.unwrap_or(ceiling).min(ceiling);
        let timeout = cfg
            .timeout_ms
            .unwrap_or(self.config.timeout_ms)
            .min(self.config.timeout_ms);
        let actor = format!("worker:{owner}");
        let pool = self.gateway.limits.clone();
        let mut state = pool.0.lock().unwrap();
        let current = state.streams.entry(actor.clone()).or_default();
        if *current >= cap {
            return Err("RateLimited retryAfterMs=250 code workers".into());
        }
        *current += 1;
        drop(state);
        Ok((Stream { pool, actor }, timeout))
    }
    pub(crate) fn open_stream(&self) -> Result<Stream> {
        let actor = self.actor_key();
        let settings = rule(&self.db.lock(), &actor)?;
        let pool = self.gateway.limits.clone();
        let mut s = pool.0.lock().unwrap();
        let used = s.streams.entry(actor.clone()).or_default();
        if settings.suspended
            || *used
                >= settings
                    .streams
                    .unwrap_or(if self.actor.is_some() { 8 } else { 128 })
        {
            return Err("Stream limit reached".into());
        }
        *used += 1;
        drop(s);
        Ok(Stream { pool, actor })
    }
    pub(crate) fn waiting(&self, c: &Connection, id: &str, tool: &str) -> Result<()> {
        let actor = self.actor_key();
        let max = rule(c, &actor)?
            .pending
            .unwrap_or(if self.actor.is_some() { 32 } else { 512 });
        let now = chrono::Utc::now().timestamp_millis();
        c.execute("DELETE FROM approval_waits WHERE id NOT IN(SELECT id FROM pending_decisions WHERE claimed=0 AND expires>?)",[now]).map_err(|_|BLOCKED)?;
        let (global, active): (u32, u32) = c
            .query_row(
                "SELECT count(*),count(*) FILTER (WHERE actor=?) FROM approval_waits",
                [&actor],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .map_err(|_| BLOCKED)?;
        if global >= 2048 || active >= max {
            return Err("RateLimited pending approvals. Finish or cancel one first.".into());
        }
        let label = if clean(tool) {
            crate::ids::tool_target(tool)
        } else {
            "unlisted"
        };
        c.execute(
            "INSERT INTO approval_waits(id,actor,started,tool) VALUES(?,?,?,?)",
            params![id, actor, now, label],
        )
        .map_err(|_| BLOCKED)?;
        Ok(())
    }
    pub(crate) fn waited(&self, id: &str) {
        let db = self.db.lock();
        if !tracing(&db) {
            return;
        }
        let Ok((actor, started, tool)) = db.query_row(
            "SELECT actor,started,tool FROM approval_waits WHERE id=?",
            [id],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, i64>(1)?,
                    r.get::<_, String>(2)?,
                ))
            },
        ) else {
            return;
        };
        let elapsed = (chrono::Utc::now().timestamp_millis() - started).max(0) as u64;
        self.gateway.limits.0.lock().unwrap().span(
            &actor,
            &tool,
            &self.audit.trace,
            "approval",
            "resolved",
            elapsed,
        );
    }

    pub(crate) fn limit_control(&self, command: Command) -> Result<Value> {
        if command.action == "status" {
            return self.limit_status();
        }
        if self.actor.is_some() || self.scope.is_some() {
            return Err("Private operator required".into());
        }
        let mut c = self.db.lock();
        let tx = c.transaction().map_err(|_| BLOCKED)?;
        let mut key = command.target.ok_or("Specify a target")?;
        let action = command.action.as_str();
        if action == "traces" {
            match key.as_str() {
                "on" => tx.execute(
                    "INSERT OR IGNORE INTO limit_rules VALUES('traces','{}')",
                    [],
                ),
                "off" => tx.execute("DELETE FROM limit_rules WHERE target='traces'", []),
                _ => return Err("Select traces on or off".into()),
            }
            .map_err(|_| BLOCKED)?;
            key = "traces".into();
        } else {
            let (category, name) = key.split_once(':').ok_or("Use a qualified target")?;
            if !matches!(
                category,
                "user" | "service" | "provider" | "profile" | "tool" | "owner"
            ) || !clean(name)
                || category == "tool" && !name.contains('.')
            {
                return Err("Invalid limit target".into());
            }
            if action == "clear" {
                tx.execute("DELETE FROM limit_rules WHERE target=?", [&key])
                    .map_err(|_| BLOCKED)?;
            } else {
                let mut next = rule(&tx, &key)?;
                match action {
                    "suspend" => next.suspended = true,
                    "resume" => next.suspended = false,
                    "set" => {
                        command.rule.checks()?;
                        next = Rule {
                            suspended: next.suspended,
                            ..command.rule
                        }
                    }
                    _ => return Err("Unsupported limit action".into()),
                }
                tx.execute(
                    "INSERT OR REPLACE INTO limit_rules VALUES(?,?)",
                    params![key, json!(next).to_string()],
                )
                .map_err(|_| BLOCKED)?;
            }
        }
        crate::audit::change(&tx, None, "limits", action)?;
        tx.commit().map_err(|_| BLOCKED)?;
        let mut state = self.gateway.limits.0.lock().unwrap();
        if action == "traces" {
            state.spans.clear()
        } else if let Some(row) = state.buckets.get_mut(&key) {
            row.window = Instant::now();
            row.used = 0;
            row.units = 0;
        }
        Ok(json!({"target":key,"ok":true}))
    }
    fn limit_status(&self) -> Result<Value> {
        self.revalidate()?;
        let actor = self.actor_key();
        let owner = self.actor.is_none() && self.scope.is_none();
        let c = self.db.lock();
        let mut configured = BTreeMap::new();
        let mut q = c
            .prepare("SELECT target,settings FROM limit_rules WHERE target!='traces'")
            .map_err(|_| BLOCKED)?;
        let mut rows = q.query([]).map_err(|_| BLOCKED)?;
        while let Some(row) = rows.next().map_err(|_| BLOCKED)? {
            let key: String = row.get(0).map_err(|_| BLOCKED)?;
            if owner || actor == key {
                let data: String = row.get(1).map_err(|_| BLOCKED)?;
                configured.insert(
                    key,
                    serde_json::from_str::<Value>(&data).map_err(|_| BLOCKED)?,
                );
            }
        }
        let mut discovery = vec![];
        let mut query=c.prepare("SELECT d.address,d.success,d.elapsed,d.state,a.slug FROM discoveries d JOIN gateway_connections g ON g.address=d.address JOIN apps a ON a.id=g.app_id").map_err(|_|BLOCKED)?;
        let mut rows = query.query([]).map_err(|_| BLOCKED)?;
        while let Some(r) = rows.next().map_err(|_| BLOCKED)? {
            let app: String = r.get(4).map_err(|_| BLOCKED)?;
            let address: String = r.get(0).map_err(|_| BLOCKED)?;
            if owner
                || (self
                    .actor
                    .as_ref()
                    .is_some_and(|a| a.policy.allows("app", &app))
                    && self
                        .scope
                        .as_ref()
                        .is_some_and(|p| p.allow.iter().any(|k| k == "*" || k == &app)))
            {
                discovery.push(json!({"address":address,"lastSuccess":r.get::<_,Option<String>>(1).map_err(|_|BLOCKED)?,"latencyMs":r.get::<_,Option<i64>>(2).map_err(|_|BLOCKED)?,"state":r.get::<_,Option<String>>(3).map_err(|_|BLOCKED)?}));
            }
        }
        let enabled = tracing(&c);
        let runtime = self.gateway.limits.0.lock().unwrap();
        let buckets = runtime
            .buckets
            .iter()
            .filter(|(k, _)| owner || **k == actor)
            .map(|(k, v)| (k.clone(), v.status()))
            .collect::<BTreeMap<_, _>>();
        let spans = runtime
            .spans
            .iter()
            .filter(|s| owner || s["actor"] == actor)
            .cloned()
            .collect::<Vec<_>>();
        let throttled = if owner {
            runtime.throttled
        } else {
            runtime.buckets.get(&actor).map_or(0, |v| v.throttled)
        };
        Ok(
            json!({"configured":configured,"buckets":buckets,"queued":0,"throttled":throttled,"traceEnabled":enabled,"spans":spans,"providers":discovery}),
        )
    }
}
pub(crate) async fn api(
    State(e): State<LinkEngine>,
    who: Option<Extension<Actor>>,
    Json(cmd): Json<Command>,
) -> Response {
    let e = match who {
        Some(Extension(a)) if cmd.action == "status" => match e.acting(a) {
            Ok(v) => v,
            Err(_) => return StatusCode::FORBIDDEN.into_response(),
        },
        Some(_) => return StatusCode::FORBIDDEN.into_response(),
        None => e,
    };
    match e.limit_control(cmd) {
        Ok(v) => Json(v).into_response(),
        Err(_) => StatusCode::BAD_REQUEST.into_response(),
    }
}
