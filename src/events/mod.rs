//! Signed, opt-in HTTP events. Provider intake never shares an authorization
//! path with MCP tools, console controls or operator configuration.
mod delivery;
mod intake;
use crate::{
    engine::LinkEngine,
    ids::{sha256_hex, validate_slug},
    workflows::{self, store},
};
use axum::{
    Json,
    extract::Request,
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
};
use base64::{Engine as _, engine::general_purpose::STANDARD};
pub(crate) use delivery::{committed, start};
use hmac::{Hmac, Mac};
pub(crate) use intake::inbound;
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    time::Duration,
};

const INVALID: &str = "Invalid event definition or authorization";
const DISABLED: &str = "Event route is unavailable";
const STALE: &str = "Review the current delivery state first";
type Result<T> = std::result::Result<T, String>;
fn error(_: impl std::fmt::Display) -> String {
    "Event store unavailable".into()
}
fn now() -> i64 {
    chrono::Utc::now().timestamp_millis()
}
fn token() -> String {
    hex::encode(rand::random::<[u8; 20]>())
}
fn text<'a>(v: &'a Value, name: &str) -> Result<&'a str> {
    v[name]
        .as_str()
        .filter(|s| !s.is_empty() && s.len() <= 512)
        .ok_or_else(|| INVALID.into())
}
fn name(v: &Value, k: &str) -> Result<String> {
    let value = text(v, k)?;
    if !validate_slug(value) {
        return Err(INVALID.into());
    }
    Ok(value.into())
}
fn number(v: &Value, k: &str, default: i64, min: i64, max: i64) -> Result<i64> {
    let value = match v.get(k) {
        Some(x) => x.as_i64().ok_or(INVALID)?,
        None => default,
    };
    if !(min..=max).contains(&value) {
        return Err(INVALID.into());
    }
    Ok(value)
}
pub(crate) fn valid_target(kind: &str, path: &str) -> bool {
    let parts = path.split('/').collect::<Vec<_>>();
    parts.len() == if kind == "event" { 2 } else { 3 }
        && validate_slug(parts[0])
        && validate_slug(parts[1])
        && (parts.len() == 2 || workflows::field_ok(parts[2]))
}

pub(crate) fn init(db: &Connection) -> rusqlite::Result<()> {
    db.execute_batch("CREATE TABLE IF NOT EXISTS event_hooks(
        route TEXT PRIMARY KEY,revision TEXT NOT NULL,active INTEGER NOT NULL,config BLOB NOT NULL);
    CREATE TABLE IF NOT EXISTS event_targets(
        name TEXT PRIMARY KEY,route TEXT NOT NULL,revision TEXT NOT NULL,active INTEGER NOT NULL,
        config BLOB NOT NULL,next INTEGER NOT NULL DEFAULT 0);
    CREATE TABLE IF NOT EXISTS event_receipts(
        id TEXT PRIMARY KEY,route TEXT NOT NULL,hook_revision TEXT NOT NULL,message TEXT NOT NULL,
        content TEXT NOT NULL,run TEXT UNIQUE NOT NULL,created INTEGER NOT NULL,duplicates INTEGER NOT NULL DEFAULT 0,UNIQUE(route,message));
    CREATE INDEX IF NOT EXISTS event_age ON event_receipts(created);
    CREATE TABLE IF NOT EXISTS event_deliveries(
        id TEXT PRIMARY KEY,receipt TEXT NOT NULL REFERENCES event_receipts(id) ON DELETE CASCADE,
        name TEXT NOT NULL,revision TEXT NOT NULL,state TEXT NOT NULL,reason TEXT NOT NULL,
        attempt INTEGER NOT NULL DEFAULT 0,sequence INTEGER NOT NULL DEFAULT 0,due INTEGER,updated INTEGER NOT NULL,
        UNIQUE(receipt,name));
    CREATE INDEX IF NOT EXISTS event_due ON event_deliveries(due);")
}

pub(crate) fn invalidate(db: &Connection) -> Result<()> {
    if !db
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='event_hooks')",
            [],
            |r| r.get::<_, bool>(0),
        )
        .map_err(error)?
    {
        return Ok(());
    }
    db.execute_batch("UPDATE event_hooks SET active=0;
       UPDATE event_targets SET active=0;
       UPDATE event_deliveries SET state='revoked',reason='Restored snapshot',due=NULL,sequence=sequence+1 WHERE state!='delivered';").map_err(error)
}
pub(crate) fn active_source(e: &LinkEngine, run: &str) -> Result<bool> {
    e.db.lock()
        .query_row(
            "SELECT NOT EXISTS(
       SELECT 1 FROM event_receipts r LEFT JOIN event_hooks h ON h.route=r.route
       WHERE r.run=? AND (h.active IS NOT 1 OR h.revision!=r.hook_revision))",
            [run],
            |r| r.get(0),
        )
        .map_err(error)
}

#[derive(Serialize, Deserialize)]
struct Hook {
    route: String,
    revision: String,
    app: String,
    kind: String,
    workflow: String,
    pin: String,
    publish: String,
    fields: BTreeMap<String, String>,
    delay: i64,
    limit: i64,
    current: String,
    previous: Option<(String, i64)>,
}
#[derive(Serialize, Deserialize)]
struct Target {
    name: String,
    route: String,
    revision: String,
    hook_revision: String,
    url: String,
    credential: String,
    policy: String,
    fields: BTreeSet<String>,
    secret: String,
    tries: i64,
    backoff: i64,
    interval: i64,
}
fn secret(v: &str) -> Result<Vec<u8>> {
    let bytes = STANDARD
        .decode(v.strip_prefix("whsec_").ok_or(INVALID)?)
        .map_err(|_| INVALID)?;
    if !(24..=64).contains(&bytes.len()) {
        return Err(INVALID.into());
    }
    Ok(bytes)
}
fn signature(key: &str, id: &str, ts: &str, body: &[u8]) -> Result<Hmac<sha2::Sha256>> {
    let mut mac = Hmac::<sha2::Sha256>::new_from_slice(&secret(key)?).map_err(|_| INVALID)?;
    mac.update(id.as_bytes());
    mac.update(b".");
    mac.update(ts.as_bytes());
    mac.update(b".");
    mac.update(body);
    Ok(mac)
}
fn seal<T: Serialize>(e: &LinkEngine, kind: &str, id: &str, v: &T) -> Result<Vec<u8>> {
    let data = serde_json::to_vec(v).map_err(error)?;
    e.vault
        .encrypt(&format!("event:{kind}:{id}"), &data)
        .map_err(error)
}
fn unseal<T: DeserializeOwned>(e: &LinkEngine, kind: &str, id: &str, raw: &[u8]) -> Result<T> {
    let bytes = e
        .vault
        .decrypt(&format!("event:{kind}:{id}"), raw)
        .map_err(error)?;
    serde_json::from_slice(&bytes).map_err(error)
}
fn hook(e: &LinkEngine, route: &str) -> Result<Hook> {
    let raw: Vec<u8> =
        e.db.lock()
            .query_row(
                "SELECT config FROM event_hooks WHERE route=? AND active=1",
                [route],
                |r| r.get(0),
            )
            .map_err(|_| DISABLED)?;
    unseal(e, "route", route, &raw)
}
fn destination(raw: &str) -> Result<String> {
    let u = url::Url::parse(raw).map_err(|_| INVALID)?;
    let origin = u.origin().ascii_serialization();
    let loopback = u.scheme() == "http" && matches!(u.host_str(), Some("127.0.0.1" | "[::1]"));
    if (!loopback && u.scheme() != "https")
        || u.username() != ""
        || u.password().is_some()
        || u.query().is_some()
        || u.fragment().is_some()
        || !std::env::var("LINK_EVENT_DESTINATIONS")
            .unwrap_or_default()
            .split(',')
            .any(|v| v.trim() == origin)
    {
        return Err("Approve the exact HTTPS destination origin before subscribing".into());
    }
    Ok(origin)
}
impl Hook {
    fn workflow(&self, e: &LinkEngine) -> Result<workflows::Binding> {
        let b = store::definition(e, &self.workflow, &self.pin)?;
        b.authority(e)?;
        b.event_source(&self.app, self.delay, &self.fields)?;
        Ok(b)
    }
}
impl Target {
    fn allowed(&self, e: &LinkEngine, h: &Hook) -> Result<()> {
        if h.revision != self.hook_revision || self.route != h.route {
            return Err(DISABLED.into());
        }
        let actor = crate::workspace::actor(&e.db.lock(), &self.credential)?;
        let target = format!("{}/{}", h.app, h.publish);
        if actor.policy.binding != self.policy
            || !actor.policy.allows("event", &target)
            || !actor.policy.allows("app", &h.app)
            || self.fields.iter().any(|k| {
                !h.fields.contains_key(k)
                    || !actor.policy.allows("event-field", &format!("{target}/{k}"))
            })
        {
            return Err("Subscriber lacks an event or field grant".into());
        }
        let app = e.db.get_app(&h.app).map_err(error)?.ok_or(INVALID)?;
        if !e.acting(actor)?.profile_includes(&app, None) {
            return Err(INVALID.into());
        }
        destination(&self.url)?;
        Ok(())
    }
}

impl LinkEngine {
    pub(crate) fn events_control(&self, input: Value) -> Result<Value> {
        if self.actor.is_some()
            || self.scope.is_some()
            || !self.shared()
            || self.config.public_origin.is_none()
        {
            return Err("A shared HTTPS gateway and private operator are required".into());
        }
        let action = text(&input, "action")?;
        let v = &input;
        match action {
            "register" => {
                let app = name(v, "app")?;
                let route = format!("{app}/{}", name(v, "name")?);
                let current = text(v, "secret")?.to_owned();
                secret(&current)?;
                let kind = text(v, "type")?.to_owned();
                if !kind.split('.').all(validate_slug) {
                    return Err(INVALID.into());
                }
                let h = Hook {
                    route: route.clone(),
                    revision: token(),
                    app,
                    kind,
                    workflow: name(v, "workflow")?,
                    pin: text(v, "workflowRevision")?.to_owned(),
                    fields: serde_json::from_value(v["fields"].clone()).map_err(|_| INVALID)?,
                    publish: name(v, "publish")?,
                    current,
                    previous: None,
                    delay: number(v, "delayMs", 0, 0, 60000)?,
                    limit: number(v, "maxPending", 32, 1, 128)?,
                };
                h.workflow(self)?;
                let sealed = seal(self, "route", &route, &h)?;
                let mut db = self.db.lock();
                let tx = db.transaction().map_err(error)?;
                if tx.execute("INSERT INTO event_hooks(route,revision,active,config) SELECT ?,?,1,? WHERE (SELECT count(*) FROM event_hooks WHERE active=1)<128
                   ON CONFLICT(route) DO UPDATE SET revision=excluded.revision,active=1,config=excluded.config WHERE event_hooks.active=0",
                    params![route,h.revision,sealed]).map_err(error)?!=1{return Err("Withdraw the active route or free capacity first".into())}
                crate::audit::change(&tx, None, "event", "register")?;
                tx.commit().map_err(error)?;
                Ok(
                    json!({"route":format!("/hooks/{route}"),"revision":h.revision,"publish":h.publish,"type":h.kind}),
                )
            }
            "rotate" => {
                let route = format!("{}/{}", name(v, "app")?, name(v, "name")?);
                let mut h = hook(self, &route)?;
                let proposed = text(v, "secret")?.to_string();
                secret(&proposed)?;
                if h.current == proposed {
                    return Err("Supply a new key".into());
                }
                let grace = number(v, "graceSeconds", 0, 0, 300)?;
                h.previous = (grace > 0).then(|| (h.current.clone(), now() + grace * 1000));
                h.current = proposed;
                let encrypted = seal(self, "route", &route, &h)?;
                let mut db = self.db.lock();
                let tx = db.transaction().map_err(error)?;
                if tx
                    .execute(
                        "UPDATE event_hooks SET config=? WHERE route=? AND revision=? AND active=1",
                        params![encrypted, route, h.revision],
                    )
                    .map_err(error)?
                    != 1
                {
                    return Err(STALE.into());
                }
                crate::audit::change(&tx, None, "event", "rotate")?;
                tx.commit().map_err(error)?;
                Ok(json!({"rotated":true,"overlapSeconds":grace}))
            }
            "subscribe" => {
                let route = format!("{}/{}", name(v, "app")?, name(v, "hook")?);
                let h = hook(self, &route)?;
                if h.revision != v["revision"] {
                    return Err(STALE.into());
                }
                h.workflow(self)?;
                let device = text(v, "device")?;
                let actor = {
                    let db = self.db.lock();
                    let key: String = db
                        .query_row(
                            "SELECT credential FROM workspace_devices WHERE id=?",
                            [device],
                            |r| r.get(0),
                        )
                        .map_err(|_| INVALID)?;
                    crate::workspace::actor(&db, &key)?
                };
                let sub = Target {
                    name: name(v, "name")?,
                    route: route.clone(),
                    revision: token(),
                    hook_revision: h.revision.clone(),
                    url: text(v, "url")?.to_owned(),
                    fields: serde_json::from_value(v["fields"].clone()).map_err(|_| INVALID)?,
                    credential: actor.credential_id,
                    policy: actor.policy.binding,
                    secret: text(v, "secret")?.to_owned(),
                    tries: number(v, "maxAttempts", 3, 1, 5)?,
                    backoff: number(v, "retryMs", 1000, 100, 60000)?,
                    interval: number(v, "minIntervalMs", 1000, 50, 60000)?,
                };
                if sub.fields.is_empty() || sub.secret == h.current {
                    return Err(INVALID.into());
                }
                secret(&sub.secret)?;
                sub.allowed(self, &h)?;
                let sealed = seal(self, "target", &sub.name, &sub)?;
                let mut db = self.db.lock();
                let tx = db.transaction().map_err(error)?;
                if tx.execute("INSERT INTO event_targets(name,route,revision,config,active)
                    SELECT ?,?,?,?,1 WHERE (SELECT count(*) FROM event_targets WHERE active=1 AND route=?)<32
                    AND EXISTS(SELECT 1 FROM event_hooks WHERE route=? AND active=1 AND revision=?)
                    ON CONFLICT(name) DO UPDATE SET config=excluded.config,revision=excluded.revision,
                    route=excluded.route,active=1,next=0 WHERE event_targets.active=0",
                    params![sub.name,route,sub.revision,sealed,route,route,h.revision]).map_err(error)?!=1{return Err("Unsubscribe the previous target or free capacity".into())}
                crate::audit::change(&tx, None, "event", "subscribe")?;
                tx.commit().map_err(error)?;
                Ok(json!({"subscriber":sub.name,"fields":sub.fields,"revision":sub.revision}))
            }
            "unsubscribe" | "withdraw" => {
                let name = name(v, "name")?;
                let mut db = self.db.lock();
                let tx = db.transaction().map_err(error)?;
                let changed = if action == "withdraw" {
                    let route = format!("{}/{}", self::name(v, "app")?, name);
                    tx.execute("UPDATE event_targets SET active=0 WHERE route=?", [&route])
                        .map_err(error)?;
                    tx.execute(
                        "UPDATE event_hooks SET active=0 WHERE route=? AND active=1",
                        [route],
                    )
                } else {
                    tx.execute(
                        "UPDATE event_targets SET active=0 WHERE name=? AND active=1",
                        [name],
                    )
                }
                .map_err(error)?;
                if changed != 1 {
                    return Err(DISABLED.into());
                }
                tx.execute("UPDATE event_deliveries SET state='revoked',due=NULL,reason='Subscription retired',sequence=sequence+1
                      WHERE state!='delivered' AND name IN(SELECT name FROM event_targets WHERE active=0)",[]).map_err(error)?;
                crate::audit::change(&tx, None, "event", action)?;
                tx.commit().map_err(error)?;
                Ok(json!({"disabled":true}))
            }
            "list" => delivery::list(self),
            "status" => delivery::status(self, text(v, "receipt")?),
            "redeliver" => delivery::redeliver(self, text(v, "delivery")?, v.get("confirm")),
            _ => Err(INVALID.into()),
        }
    }
}
