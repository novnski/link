//! Shared-mode audit stores structured metadata only. Do not pass through
//! arbitrary request values, account labels, headers, URLs or error messages.
use crate::{db::AppRecord, engine::LinkEngine, runtime::ToolExecOutcome, workspace::Actor};
use axum::{
    Json,
    extract::{Extension, Query, State},
    http::StatusCode,
    response::{IntoResponse, Response},
};
use rusqlite::{Connection, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

const UNAVAILABLE: &str = "Workspace audit unavailable. Check storage before retrying.";
type Result<T> = std::result::Result<T, String>;
#[derive(Clone, Default)]
pub(crate) struct Context {
    pub trace: String,
    pub reviewer: Option<String>,
    pub added_by: Option<String>,
}

#[derive(clap::Args, Serialize, Deserialize, Debug, Default)]
pub struct Export {
    #[arg(long)]
    after: Option<u64>,
    #[arg(long)]
    limit: Option<usize>,
    #[arg(long)]
    #[serde(default)]
    health: bool,
}

pub(crate) fn init(db: &Connection) -> rusqlite::Result<()> {
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS workspace_audit(
        id INTEGER PRIMARY KEY AUTOINCREMENT,created INTEGER NOT NULL, entry TEXT NOT NULL);
        CREATE INDEX IF NOT EXISTS workspace_audit_age ON workspace_audit(created);",
    )
}

fn enabled(c: &Connection) -> Result<bool> {
    c.query_row("SELECT EXISTS(SELECT 1 FROM workspace)", [], |r| r.get(0))
        .map_err(|_| UNAVAILABLE.into())
}

fn insert(c: &Connection, entry: &Value) -> Result<()> {
    let now = chrono::Utc::now().timestamp_millis();
    c.execute(
        "INSERT INTO workspace_audit(created,entry) VALUES(?,?)",
        params![now, entry.to_string()],
    )
    .map_err(|_| UNAVAILABLE)?;
    let last = c.last_insert_rowid();
    c.execute(
        "DELETE FROM workspace_audit WHERE id<=? OR created<?",
        params![last - 50000, now - 90 * 86400000i64],
    )
    .map_err(|_| UNAVAILABLE)?;
    Ok(())
}

/// All operation names passed to this function are fixed by the server.
pub(crate) fn change(
    c: &Connection,
    who: Option<&Actor>,
    operation: &str,
    action: &str,
) -> Result<()> {
    if !enabled(c)? {
        return Ok(());
    }
    let mut v = metadata(who);
    v["trace"] = json!(crate::ids::new_call_id());
    v["operation"] = json!(format!("{operation}.{action}"));
    v["outcome"] = json!("completed");
    insert(c, &v)
}

fn metadata(who: Option<&Actor>) -> Value {
    json!({"decision":null,"reviewer":null,"accounts":[],"deployment":null,"durationMs":null,"subject":who.map_or("local",|a|&a.subject),"device":who.map(|a|&a.device_id),
        "profile":who.map(|a|&a.profile),"credentialId":who.map(|a|&a.credential_id)})
}

impl LinkEngine {
    pub(crate) fn traced(&self) -> Self {
        let mut copy = self.clone();
        if copy.audit.trace.is_empty() {
            copy.audit.trace = crate::ids::new_call_id()
        }
        copy
    }

    pub(crate) fn record(
        &self,
        operation: &str,
        outcome: &str,
        app: Option<&AppRecord>,
        decision: Option<&str>,
        elapsed: Option<u64>,
    ) -> Result<()> {
        if !enabled(&self.db.lock())? {
            return Ok(());
        }
        let mut v = metadata(self.actor.as_ref());
        let op = if operation.len() <= 192
            && operation
                .bytes()
                .all(|x| x.is_ascii_alphanumeric() || b"._-".contains(&x))
        {
            operation
        } else {
            "unlisted"
        };
        // A failed lookup may include arbitrary client input. Only retain
        // operator-published paths, never an unrecognized segment.
        let known=!op.starts_with("tools.") || self.db.lock().query_row(
            "SELECT EXISTS(SELECT 1 FROM tool_search_fts WHERE path=?1 UNION ALL SELECT 1 FROM gateway_tools WHERE path=?1)",
            [op],|row|row.get::<_,bool>(0)).map_err(|_|UNAVAILABLE)?;
        v["operation"] = json!(if known { op } else { "unlisted" });
        v["trace"] = json!(if self.audit.trace.is_empty() {
            crate::ids::new_call_id()
        } else {
            self.audit.trace.clone()
        });
        v["outcome"] = json!(outcome);
        v["decision"] = json!(decision);
        v["reviewer"] = json!(self.audit.reviewer);
        v["durationMs"] = json!(elapsed);
        if let Some(app) = app {
            v["deployment"] = json!(app.active_deployment);
            v["accounts"] = json!(self.aliases(&app.id));
        }
        insert(&self.db.lock(), &v)
    }

    pub(crate) fn before_tool(&self, app: &AppRecord, tool: &str, allowed: bool) -> Result<()> {
        let op = format!("tools.{}.{tool}", app.slug);
        self.record(
            &op,
            if allowed { "attempted" } else { "denied" },
            Some(app),
            None,
            None,
        )
    }

    pub(crate) fn after_tool(
        &self,
        app: &AppRecord,
        tool: &str,
        result: &Result<ToolExecOutcome>,
        elapsed: u64,
    ) -> Result<()> {
        let op = format!("tools.{}.{tool}", app.slug);
        let status = match result {
            Ok(
                ToolExecOutcome::ApprovalRequired { .. } | ToolExecOutcome::InputRequired { .. },
            ) => "pending",
            Ok(ToolExecOutcome::Completed(v)) if v["error"]["code"] == "policy_denied" => "denied",
            Ok(ToolExecOutcome::Completed(v)) => {
                self.record(&op, "dispatched", Some(app), None, None)?;
                if v["isError"] == true || v["ok"] == false {
                    "failed"
                } else {
                    "completed"
                }
            }
            Err(e) if e.starts_with("Forbidden") || e.starts_with("AccountRequired") => "denied",
            Err(_) => "unknown",
        };
        self.record(&op, status, Some(app), None, Some(elapsed))
            .map_err(|_| "Action outcome unknown. Reconcile before retrying.".to_string())
    }

    /// Latest workspace events for the console. Exclude identifiers, account bindings and payloads.
    pub(crate) fn console_activity(&self) -> Result<Value> {
        if !self.operator_for("audit") {
            return Err("Forbidden".into());
        }
        let events = {
            let db = self.db.lock();
            let mut query = db.prepare(
                "SELECT created,entry FROM workspace_audit WHERE created>=? ORDER BY id DESC LIMIT 50"
            ).map_err(|_| UNAVAILABLE)?;
            let from = chrono::Utc::now().timestamp_millis() - 90 * 86_400_000;
            query
                .query_map([from], |r| {
                    Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?))
                })
                .map_err(|_| UNAVAILABLE)?
                .collect::<rusqlite::Result<Vec<_>>>()
                .map_err(|_| UNAVAILABLE)?
        };
        self.revalidate()?;
        let mut rows = Vec::with_capacity(events.len());
        for (time, raw) in events {
            let entry: Value = serde_json::from_str(&raw).map_err(|_| UNAVAILABLE)?;
            rows.push(json!({
               "timeMs":time, "operation":entry["operation"], "subject":entry["subject"],
               "reviewer":entry["reviewer"], "outcome":entry["outcome"], "durationMs":entry["durationMs"]
            }));
        }
        Ok(json!({"events":rows}))
    }

    pub fn audit_export(&self, export: Export) -> Result<Value> {
        let mut db = self.db.lock();
        if !enabled(&db)? {
            return Ok(json!({"enabled":false,"events":[]}));
        }
        if export.health {
            let ready = db.transaction().is_ok_and(|tx| {
                insert(&tx, &json!({"probe":true})).is_ok() && tx.rollback().is_ok()
            });
            return Ok(
                json!({"enabled":true,"healthy":ready,"retentionDays":90,"maxEvents":50000}),
            );
        }
        let limit = export.limit.unwrap_or(100).clamp(1, 500);
        let mut stmt=db.prepare("SELECT id,created,entry FROM workspace_audit WHERE id>?1 AND created>=?2 ORDER BY id LIMIT ?3").map_err(|_|UNAVAILABLE)?;
        let mut rows = stmt
            .query(params![
                export.after.unwrap_or(0),
                chrono::Utc::now().timestamp_millis() - 90 * 86400000i64,
                limit + 1
            ])
            .map_err(|_| UNAVAILABLE)?;
        let mut events: Vec<Value> = Vec::new();
        let mut next = Value::Null;
        while let Some(row) = rows.next().map_err(|_| UNAVAILABLE)? {
            if events.len() == limit {
                next = events[limit - 1]["id"].clone();
                break;
            }
            let mut v: Value =
                serde_json::from_str(&row.get::<_, String>(2).map_err(|_| UNAVAILABLE)?)
                    .map_err(|_| UNAVAILABLE)?;
            v["id"] = json!(row.get::<_, i64>(0).map_err(|_| UNAVAILABLE)?);
            v["timeMs"] = json!(row.get::<_, i64>(1).map_err(|_| UNAVAILABLE)?);
            events.push(v);
        }
        Ok(json!({"enabled":true,"events":events,"next":next}))
    }

    pub(crate) fn request_owner(&self, scope: &str) -> Result<Self> {
        let mut base = self.clone();
        base.scope = None;
        base.actor = None;
        if scope.is_empty() {
            return Ok(base);
        }
        if let Some((key, _)) = scope.split_once(':') {
            let caller = crate::workspace::actor(&self.db.lock(), key)?;
            if caller.policy.binding != scope {
                return Err("Access changed before approval".into());
            }
            return base.acting(caller);
        }
        let raw: String = self
            .db
            .lock()
            .query_row("SELECT settings FROM profiles WHERE id=?", [scope], |r| {
                r.get(0)
            })
            .map_err(|_| "Profile no longer exists")?;
        Ok(base.scoped(serde_json::from_str(&raw).map_err(|_| "Invalid profile")?))
    }
}

pub(crate) async fn handler(
    State(engine): State<LinkEngine>,
    who: Option<Extension<Actor>>,
    Query(options): Query<Export>,
) -> Response {
    if let Some(Extension(a)) = who
        && (!a.policy.allows("admin", "audit") || a.role == "service")
    {
        return StatusCode::FORBIDDEN.into_response();
    }
    match engine.audit_export(options) {
        Ok(page) => Json(page).into_response(),
        Err(_) => StatusCode::SERVICE_UNAVAILABLE.into_response(),
    }
}
