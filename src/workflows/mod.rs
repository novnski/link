//! Durable workflows checkpoint only explicitly selected scalar fields.
//! A workflow invokes existing app tools under an active service identity.
//! Unlike a live JavaScript continuation, it has no stack to serialize.
mod driver;
pub(crate) mod store;
use crate::{
    engine::LinkEngine,
    ids::{self, validate_slug},
    runtime::ToolExecOutcome,
};
use axum::{
    extract::Request,
    http::StatusCode,
    response::{IntoResponse, Response},
};
pub(crate) use driver::start;
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;
use store::{Run, load, now, save};
pub(crate) use store::{init, invalidate};

type Result<T> = std::result::Result<T, String>;
const BAD: &str = "Check the workflow definition and step inputs";
const MISSING: &str = "Workflow is unavailable. Check the deployment and service grant.";
const CHANGED: &str = "Workflow state changed. Reload before deciding.";
fn db_error(_: impl std::fmt::Display) -> String {
    "Workflow store unavailable".into()
}
fn text<'a>(v: &'a Value, k: &str) -> Result<&'a str> {
    v[k].as_str()
        .filter(|s| !s.is_empty() && s.len() <= 256)
        .ok_or_else(|| BAD.into())
}
fn key() -> String {
    hex::encode(rand::random::<[u8; 24]>())
}
pub(crate) fn field_ok(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 64
        && s.starts_with(|c: char| c.is_ascii_alphabetic())
        && s.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_')
        && !matches!(s, "constructor" | "prototype")
}
pub(crate) fn scalar(value: &Value) -> bool {
    value.is_number() || value.is_boolean() || value.as_str().is_some_and(|s| s.len() <= 4096)
}
fn project(fields: &[String], v: &Value, strict: bool) -> Result<Value> {
    let Some(m) = v.as_object() else {
        return Err(BAD.into());
    };
    if strict && m.len() != fields.len() {
        return Err(BAD.into());
    }
    let mut output = json!({});
    for name in fields {
        let value = m.get(name).filter(|v| scalar(v)).ok_or(BAD)?;
        output[name] = value.clone();
    }
    if output.to_string().len() > 16384 {
        return Err(BAD.into());
    }
    Ok(output)
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Schedule {
    kind: String,
    spec: String,
    input: Value,
}
impl Schedule {
    fn next(&self) -> Result<i64> {
        if self.kind == "interval"
            && !self
                .spec
                .parse::<i64>()
                .is_ok_and(|v| (10..=31_536_000).contains(&v))
        {
            return Err(BAD.into());
        }
        let value = crate::scheduler::compute_next_run(&self.kind, &self.spec, chrono::Utc::now())
            .ok_or(BAD)?;
        let date = chrono::DateTime::parse_from_rfc3339(&value).map_err(|_| BAD)?;
        Ok(date.timestamp_millis())
    }
}

fn one() -> u32 {
    1
}
fn retry_default() -> i64 {
    1000
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Step {
    name: String,
    kind: String,
    #[serde(default)]
    tool: String,
    #[serde(default)]
    args: BTreeMap<String, String>,
    #[serde(default)]
    keep: Vec<String>,
    #[serde(default)]
    delay_ms: i64,
    #[serde(default)]
    review_ms: i64,
    #[serde(default)]
    idempotency_field: Option<String>,
    #[serde(default = "one")]
    max_attempts: u32,
    #[serde(default = "retry_default")]
    retry_ms: i64,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Definition {
    version: u8,
    name: String,
    app: String,
    device: String,
    fields: Vec<String>,
    destinations: BTreeSet<String>,
    steps: Vec<Step>,
    lifetime_ms: i64,
    schedule: Option<Schedule>,
}

#[derive(Serialize, Deserialize)]
pub(crate) struct Binding {
    spec: Definition,
    app_id: String,
    deployment: String,
    credential: String,
    scope: String,
    actor: String,
    accounts: Vec<String>,
    pub(crate) revision: String,
}

impl Binding {
    fn prepare(e: &LinkEngine, v: &Value) -> Result<Self> {
        let spec: Definition = serde_json::from_value(v.clone()).map_err(|_| BAD)?;
        if spec.version != 1
            || !validate_slug(&spec.name)
            || !validate_slug(&spec.app)
            || spec.steps.is_empty()
            || spec.steps.len() > 32
            || !fields_ok(&spec.fields)
            || !(1000..=30 * 86400000).contains(&spec.lifetime_ms)
            || spec.destinations.len() > 32
            || spec.destinations.iter().any(|d| {
                d.is_empty()
                    || d.len() > 253
                    || !d
                        .bytes()
                        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"-.".contains(&b))
            })
        {
            return Err(BAD.into());
        }
        if let Some(timer) = &spec.schedule {
            timer.next()?;
            project(&spec.fields, &timer.input, true)?;
        }
        let app = e
            .db
            .get_app(&spec.app)
            .map_err(db_error)?
            .filter(|a| a.slug == spec.app && a.kind == "script" && !crate::packages::managed(a))
            .ok_or(BAD)?;
        let actor = {
            let db = e.db.lock();
            let credential: String = db
                .query_row(
                    "SELECT credential FROM workspace_devices WHERE id=?",
                    [&spec.device],
                    |r| r.get(0),
                )
                .map_err(|_| MISSING)?;
            crate::workspace::actor(&db, &credential)?
        };
        if actor.role != "service" {
            return Err(MISSING.into());
        }
        let scoped = e.acting(actor.clone())?;
        let manifest = crate::runtime::evaluate_app_source(
            &e.db.get_active_source_files(&app).map_err(db_error)?,
            e.config.js_memory_limit_bytes,
        )?;
        let links = scoped.resolved_links(&app.id)?;
        if manifest
            .providers
            .iter()
            .any(|p| !links.iter().any(|l| l.requirement == p.requirement))
        {
            return Err("Bind all required accounts to this service first".into());
        }
        let mut available = BTreeMap::from([("input".to_owned(), spec.fields.clone())]);
        for s in &spec.steps {
            if !validate_slug(&s.name)
                || available.contains_key(&s.name)
                || !fields_ok(&s.keep)
                || !(1..=5).contains(&s.max_attempts)
                || !(100..=60000).contains(&s.retry_ms)
                || !(0..=600000).contains(&s.review_ms)
                || s.args.len() > 32
            {
                return Err(BAD.into());
            }
            if s.kind == "wait" {
                if !(1..=spec.lifetime_ms).contains(&s.delay_ms)
                    || !s.tool.is_empty()
                    || !s.keep.is_empty()
                    || s.review_ms != 0
                    || !s.args.is_empty()
                    || s.idempotency_field.is_some()
                {
                    return Err(BAD.into());
                }
            } else {
                let tool = manifest
                    .tools
                    .iter()
                    .find(|t| t.name == s.tool)
                    .ok_or(BAD)?;
                if !scoped.permitted_tool(&app, tool)
                    || s.delay_ms != 0
                    || !matches!(s.kind.as_str(), "read" | "write")
                    || s.kind == "read"
                        && (tool.kind != "query"
                            || tool.annotations["destructiveHint"] == true
                            || s.idempotency_field.is_some())
                    || s.kind == "write"
                        && (tool.kind != "mutation"
                            || (s.idempotency_field.is_none()
                                && (s.review_ms == 0 || s.max_attempts > 1)))
                    || tool.has_approval && s.review_ms == 0
                {
                    return Err(BAD.into());
                }
                if let Some(k) = &s.idempotency_field
                    && (!field_ok(k) || s.args.contains_key(k))
                {
                    return Err(BAD.into());
                }
                for (k, path) in &s.args {
                    let (source, item) = path.split_once('.').ok_or(BAD)?;
                    if !field_ok(k)
                        || !available
                            .get(source)
                            .is_some_and(|a| a.iter().any(|x| x == item))
                    {
                        return Err(BAD.into());
                    }
                }
            }
            available.insert(s.name.clone(), s.keep.clone());
        }
        let mut accounts = scoped.aliases(&app.id);
        accounts.sort();
        let mut binding = Self {
            app_id: app.id,
            deployment: app.active_deployment.ok_or(BAD)?,
            credential: actor.credential_id,
            scope: actor.policy.binding,
            actor: actor.subject,
            accounts,
            spec,
            revision: key(),
        };
        binding.revision = ids::sha256_hex(json!(binding).to_string().as_bytes());
        Ok(binding)
    }
    pub(crate) fn authority(&self, e: &LinkEngine) -> Result<LinkEngine> {
        let actor = crate::workspace::actor(&e.db.lock(), &self.credential).map_err(|_| MISSING)?;
        if actor.role != "service"
            || actor.policy.binding != self.scope
            || actor.subject != self.actor
        {
            return Err(MISSING.into());
        }
        let app =
            e.db.get_app(&self.app_id)
                .map_err(db_error)?
                .ok_or(MISSING)?;
        if app.active_deployment.as_ref() != Some(&self.deployment) || app.slug != self.spec.app {
            return Err(MISSING.into());
        }
        let mut scoped = e.acting(actor)?;
        let mut accounts = scoped.aliases(&self.app_id);
        accounts.sort();
        if accounts != self.accounts {
            return Err(MISSING.into());
        }
        scoped.operation_hosts = Some(self.spec.destinations.clone());
        scoped.pinned_deployment = Some(self.deployment.clone());
        Ok(scoped)
    }
}
fn fields_ok(fields: &[String]) -> bool {
    fields.len() <= 32
        && fields.iter().all(|k| field_ok(k))
        && fields.iter().collect::<BTreeSet<_>>().len() == fields.len()
}

impl LinkEngine {
    pub(crate) fn workflow_control(&self, input: Value) -> Result<Value> {
        if self.scope.is_some() || self.actor.is_some() {
            return Err("Use a private operator session".into());
        }
        let action = text(&input, "action")?;
        match action {
            "define" => {
                let b = Binding::prepare(self, &input["definition"])?;
                let expected = text(&input, "expected")?;
                let res = store::define(self, &b, expected)?;
                self.gateway.workflow_wakeup.notify_one();
                Ok(res)
            }
            "start" => {
                let definition =
                    store::definition(self, text(&input, "name")?, text(&input, "revision")?)?;
                definition.authority(self)?;
                let delay = input["delayMs"].as_i64().unwrap_or(0);
                let grace = input["maxLatenessMs"]
                    .as_i64()
                    .unwrap_or(definition.spec.lifetime_ms);
                if !(0..definition.spec.lifetime_ms).contains(&delay)
                    || !(1..=30 * 86400000).contains(&grace)
                {
                    return Err(BAD.into());
                }
                let mut db = self.db.lock();
                let tx = db.transaction().map_err(db_error)?;
                let r = store::enqueue(self, &tx, &definition, &input["input"], delay, grace)?;
                tx.commit().map_err(db_error)?;
                self.gateway.workflow_wakeup.notify_one();
                Ok(json!(r))
            }
            "list" => store::list(self),
            "status" | "history" => {
                let r = load(self, text(&input, "run")?)?;
                if action == "history" {
                    store::history(self, &r)
                } else {
                    Ok(json!(r))
                }
            }
            "review-link" => {
                let r = load(self, text(&input, "run")?)?;
                if r.state != "review" || now() >= r.next_at {
                    return Err(CHANGED.into());
                }
                let definition = store::definition(self, &r.name, &r.revision)?;
                definition.authority(self)?;
                let step = definition.spec.steps.get(r.checkpoint).ok_or(CHANGED)?;
                let v = json!({"kind":"review","workflow":true,"requester":"","subject":r.actor,
                    "preview":{"name":r.name,"run":r.id,"step":r.step,"revision":r.revision,"accounts":r.accounts,
                    "target":format!("tools.{}.{}",definition.spec.app,step.tool),"effect":step.kind,
                    "destinations":definition.spec.destinations,"fields":step.args.keys().collect::<Vec<_>>(),"deadline":r.next_at},
                    "review":r.review});
                Ok(json!({"reviewUrl":self.capability("review",v)?}))
            }
            "review" | "cancel" | "reconcile" => driver::change(self, &input, "local"),
            "withdraw" => store::withdraw(self, text(&input, "name")?, text(&input, "revision")?),
            _ => Err(BAD.into()),
        }
    }

    pub(crate) async fn workflow_review(
        &self,
        req: Request,
        viewer: &LinkEngine,
        session: &str,
        d: &Value,
    ) -> Response {
        if !viewer.operator_for("review") {
            return StatusCode::FORBIDDEN.into_response();
        }
        let preview = &d["preview"];
        let Ok(r) = load(self, preview["run"].as_str().unwrap_or_default()) else {
            return StatusCode::GONE.into_response();
        };
        if r.state != "review"
            || r.review != d["review"]
            || r.next_at <= now()
            || r.step != preview["step"]
            || r.revision != preview["revision"]
        {
            return StatusCode::GONE.into_response();
        }
        let csrf = ids::sha256_hex(format!("{}:{session}", d["nonce"]).as_bytes());
        if req.method() == "GET" {
            return crate::web::page(format!(
                r#"<h1>Review workflow step</h1><pre>{}</pre><form method=post><input type=hidden name=csrf value="{csrf}"><button name=action value=accept>Approve once</button><button name=action value=decline>Decline</button></form>"#,
                crate::web::escape(&serde_json::to_string_pretty(preview).unwrap_or_default())
            ));
        }
        if req.method() != "POST" {
            return StatusCode::METHOD_NOT_ALLOWED.into_response();
        }
        let path = req.uri().path().to_owned();
        let Ok(bytes) = axum::body::to_bytes(req.into_body(), 4096).await else {
            return StatusCode::BAD_REQUEST.into_response();
        };
        let form = url::form_urlencoded::parse(&bytes).collect::<BTreeMap<_, _>>();
        if !form.get("csrf").is_some_and(|v| v == &csrf)
            || viewer.revalidate().is_err()
            || !matches!(
                form.get("action").map(|v| v.as_ref()),
                Some("accept" | "decline")
            )
        {
            return StatusCode::FORBIDDEN.into_response();
        }
        if !self.claim_page(&path) {
            return StatusCode::GONE.into_response();
        }
        let decision = json!({"action":"review","run":r.id,"step":r.step,"review":r.review,"decision":form.get("action")});
        let reviewer = viewer.actor.as_ref().map_or("local", |a| &a.subject);
        if driver::change(self, &decision, reviewer).is_err() {
            return StatusCode::CONFLICT.into_response();
        }
        crate::web::page("<h1>Decision recorded</h1>".into())
    }
}
pub(crate) fn current_review(e: &LinkEngine, id: &str, review: &Value) -> bool {
    load(e, id).is_ok_and(|r| {
        r.state == "review"
            && r.review == *review
            && r.next_at > now()
            && store::definition(e, &r.name, &r.revision).is_ok()
    })
}

impl Binding {
    pub(crate) fn event_source(
        &self,
        app: &str,
        delay: i64,
        fields: &BTreeMap<String, String>,
    ) -> Result<()> {
        if app != self.spec.app
            || !(0..self.spec.lifetime_ms).contains(&delay)
            || fields.is_empty()
            || fields.len() > 32
        {
            return Err(BAD.into());
        }
        for (label, selector) in fields {
            let (name, k) = selector.split_once('.').ok_or(BAD)?;
            let source = if name == "input" {
                &self.spec.fields
            } else {
                &self
                    .spec
                    .steps
                    .iter()
                    .find(|s| s.name == name)
                    .ok_or(BAD)?
                    .keep
            };
            if !field_ok(label) || !source.iter().any(|s| s == k) {
                return Err(BAD.into());
            }
        }
        Ok(())
    }
    pub(crate) fn event_input(&self, raw: &Value) -> Result<Value> {
        project(&self.spec.fields, raw, false)
    }
}
