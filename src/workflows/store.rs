use super::*;

pub(crate) fn init(c: &Connection) -> rusqlite::Result<()> {
    c.execute_batch("CREATE TABLE IF NOT EXISTS workflows(
       name TEXT PRIMARY KEY,revision TEXT NOT NULL,active INTEGER NOT NULL,definition BLOB NOT NULL,next INTEGER);
    CREATE TABLE IF NOT EXISTS workflow_runs(
       id TEXT PRIMARY KEY,version INTEGER NOT NULL,phase TEXT NOT NULL,due INTEGER,updated INTEGER NOT NULL,
       status TEXT NOT NULL,context BLOB NOT NULL);
    CREATE INDEX IF NOT EXISTS ready_work ON workflow_runs(due) WHERE due IS NOT NULL;
    CREATE TABLE IF NOT EXISTS workflow_history(
       seq INTEGER PRIMARY KEY AUTOINCREMENT,run TEXT NOT NULL REFERENCES workflow_runs(id) ON DELETE CASCADE,entry TEXT NOT NULL);
    CREATE INDEX IF NOT EXISTS run_by_seq ON workflow_history(run,seq);")
}
pub(super) fn now() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Run {
    pub id: String,
    pub name: String,
    pub revision: String,
    pub actor: String,
    pub accounts: Vec<String>,
    pub step: String,
    pub checkpoint: usize,
    pub state: String,
    pub reason: String,
    pub attempt: u32,
    pub next_at: i64,
    pub created: i64,
    pub expires: i64,
    pub late_after: i64,
    pub review: String,
    pub reviewed_by: String,
    pub receipt: String,
    pub version: i64,
    pub writing: bool,
}
impl Run {
    pub fn terminal(&self) -> bool {
        matches!(
            self.state.as_str(),
            "completed" | "cancelled" | "expired" | "skipped" | "failed"
        )
    }
    pub fn set(&mut self, state: &str, reason: &str, due: i64) {
        self.state = state.into();
        self.reason = reason.into();
        self.next_at = due;
        if state != "review" {
            self.review.clear()
        }
        if state != "uncertain" {
            self.receipt.clear()
        }
    }
    pub fn uncertain(&mut self) {
        self.set(
            "uncertain",
            "Verify the provider receipt before reconciling this delivery",
            0,
        );
        self.receipt = key();
        self.reviewed_by.clear();
    }
    pub(super) fn defer(&mut self, step: &Step) {
        self.reviewed_by.clear();
        if self.attempt >= step.max_attempts {
            self.set("failed", "Retry limit reached", 0)
        } else {
            let wait = (step.retry_ms * (1i64 << self.attempt.saturating_sub(1))).min(60000);
            self.set("retry", "Retryable provider result", now() + wait)
        }
    }
    pub fn finish(&mut self, b: &Binding) {
        self.checkpoint += 1;
        self.reviewed_by.clear();
        self.writing = false;
        if let Some(step) = b.spec.steps.get(self.checkpoint) {
            self.step = step.name.clone();
            self.attempt = 0;
            self.set("queued", "Step committed", now())
        } else {
            self.set("completed", "All steps committed", 0)
        }
    }
}

pub(crate) fn definition(e: &LinkEngine, name: &str, rev: &str) -> Result<Binding> {
    let blob: Vec<u8> =
        e.db.lock()
            .query_row(
                "SELECT definition FROM workflows WHERE name=? AND revision=? AND active=1",
                params![name, rev],
                |r| r.get(0),
            )
            .map_err(|_| MISSING)?;
    let raw = e
        .vault
        .decrypt(&format!("workflow:{name}:{rev}"), &blob)
        .map_err(|_| MISSING)?;
    let b: Binding = serde_json::from_slice(&raw).map_err(|_| MISSING)?;
    if b.spec.name != name || b.revision != rev {
        return Err(MISSING.into());
    }
    Ok(b)
}

pub(super) fn define(e: &LinkEngine, b: &Binding, expected: &str) -> Result<Value> {
    let raw = serde_json::to_vec(b).map_err(|_| BAD)?;
    if raw.len() > 128 * 1024 {
        return Err(BAD.into());
    }
    let blob = e
        .vault
        .encrypt(&format!("workflow:{}:{}", b.spec.name, b.revision), &raw)
        .map_err(|_| BAD)?;
    let mut db = e.db.lock();
    let tx = db.transaction().map_err(db_error)?;
    let current: Option<String> = tx
        .query_row(
            "SELECT revision FROM workflows WHERE name=?",
            [&b.spec.name],
            |r| r.get(0),
        )
        .optional()
        .map_err(db_error)?;
    if current.as_deref().unwrap_or("*") != expected {
        return Err(CHANGED.into());
    }
    if current.is_none()
        && tx
            .query_row("SELECT count(*) FROM workflows", [], |r| r.get::<_, i64>(0))
            .map_err(db_error)?
            >= 256
    {
        return Err("Workflow capacity reached".into());
    }
    let next = b.spec.schedule.as_ref().map(Schedule::next).transpose()?;
    tx.execute("INSERT INTO workflows(name,revision,active,definition,next) VALUES(?,?,1,?,?)
       ON CONFLICT(name) DO UPDATE SET revision=excluded.revision,definition=excluded.definition,next=excluded.next,active=1",
       params![b.spec.name,b.revision,blob,next]).map_err(db_error)?;
    crate::audit::change(&tx, None, "workflow", "define")?;
    tx.commit().map_err(db_error)?;
    Ok(
        json!({"name":b.spec.name,"app":b.spec.app,"deployment":b.deployment,"revision":b.revision,"actor":b.actor,"accounts":b.accounts,"nextAt":next}),
    )
}

pub(super) fn withdraw(e: &LinkEngine, name: &str, rev: &str) -> Result<Value> {
    let mut db = e.db.lock();
    let tx = db.transaction().map_err(db_error)?;
    if tx
        .execute(
            "UPDATE workflows SET active=0,next=NULL WHERE name=? AND revision=? AND active=1",
            params![name, rev],
        )
        .map_err(db_error)?
        != 1
    {
        return Err(CHANGED.into());
    }
    crate::audit::change(&tx, None, "workflow", "withdraw")?;
    tx.commit().map_err(db_error)?;
    Ok(json!({"withdrawn":true}))
}

pub(super) fn seal(e: &LinkEngine, run: &Run, context: &Value) -> Result<Vec<u8>> {
    let raw = serde_json::to_vec(context).map_err(|_| BAD)?;
    if raw.len() > 65536 {
        return Err("Workflow checkpoint too large".into());
    }
    e.vault
        .encrypt(&format!("run:{}:{}", run.id, run.revision), &raw)
        .map_err(|_| MISSING.into())
}

pub(crate) fn context(e: &LinkEngine, run: &Run) -> Result<Value> {
    let saved: Vec<u8> =
        e.db.lock()
            .query_row(
                "SELECT context FROM workflow_runs WHERE id=? AND version=?",
                params![run.id, run.version],
                |r| r.get(0),
            )
            .map_err(|_| CHANGED)?;
    let bytes = e
        .vault
        .decrypt(&format!("run:{}:{}", run.id, run.revision), &saved)
        .map_err(|_| MISSING)?;
    serde_json::from_slice(&bytes).map_err(|_| MISSING.into())
}

pub(crate) fn enqueue(
    e: &LinkEngine,
    tx: &Connection,
    b: &Binding,
    input: &Value,
    delay: i64,
    grace: i64,
) -> Result<Run> {
    if !tx
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM workflows WHERE name=? AND revision=? AND active=1)",
            params![b.spec.name, b.revision],
            |r| r.get::<_, bool>(0),
        )
        .map_err(db_error)?
    {
        return Err(CHANGED.into());
    }
    prune(tx)?;
    let count:i64=tx.query_row("SELECT count(*) FROM workflow_runs WHERE due IS NOT NULL OR phase IN ('running','uncertain')",[],|r|r.get(0)).map_err(db_error)?;
    if count >= 128 {
        return Err("Workflow queue full".into());
    }
    let t = now();
    let mut r = Run {
        id: format!("run_{}", key()),
        name: b.spec.name.clone(),
        revision: b.revision.clone(),
        actor: b.actor.clone(),
        accounts: b.accounts.clone(),
        step: b.spec.steps[0].name.clone(),
        checkpoint: 0,
        state: "queued".into(),
        reason: "Accepted".into(),
        attempt: 0,
        next_at: t + delay,
        created: t,
        expires: t + b.spec.lifetime_ms,
        late_after: t + delay + grace,
        review: String::new(),
        reviewed_by: String::new(),
        receipt: String::new(),
        version: 0,
        writing: false,
    };
    let fields = project(&b.spec.fields, input, true)?;
    let sealed = seal(e, &r, &json!({"input":fields}))?;
    persist(tx, &mut r, Some(sealed))?;
    Ok(r)
}

pub(crate) fn load(e: &LinkEngine, id: &str) -> Result<Run> {
    let raw: String =
        e.db.lock()
            .query_row("SELECT status FROM workflow_runs WHERE id=?", [id], |r| {
                r.get(0)
            })
            .map_err(|_| "No such workflow run")?;
    serde_json::from_str(&raw).map_err(|_| MISSING.into())
}

pub(super) fn save(e: &LinkEngine, run: &mut Run, context: Option<&Value>) -> Result<()> {
    let sealed = context.map(|v| seal(e, run, v)).transpose()?;
    let mut db = e.db.lock();
    let tx = db.transaction().map_err(db_error)?;
    persist(&tx, run, sealed)?;
    if run.terminal() {
        crate::events::committed(&tx, run)?
    }
    tx.commit().map_err(db_error)?;
    if run.terminal() {
        e.gateway.event_wakeup.notify_one()
    }
    Ok(())
}

fn persist(tx: &Connection, r: &mut Run, bytes: Option<Vec<u8>>) -> Result<()> {
    let old = r.version;
    r.version += 1;
    let t = now();
    let status = serde_json::to_string(&r).map_err(|_| BAD)?;
    let due = if r.state == "running" {
        Some(r.next_at)
    } else {
        (r.next_at > 0 && !r.terminal()).then_some(r.next_at.min(r.expires))
    };
    let changed=if old==0{
        tx.execute("INSERT INTO workflow_runs(id,version,phase,due,updated,status,context) VALUES(?,?,?,?,?,?,?)",
          params![r.id,r.version,r.state,due,t,status,bytes])
    }else{
        tx.execute("UPDATE workflow_runs SET version=?,phase=?,due=?,updated=?,status=?,context=COALESCE(?,context) WHERE id=? AND version=?",
          params![r.version,r.state,due,t,status,bytes,r.id,old])
    }.map_err(db_error)?;
    if changed != 1 {
        return Err(CHANGED.into());
    }
    let entry = json!({"at":t,"actor":r.actor,"accounts":r.accounts,"state":r.state,"step":r.step,"reason":r.reason,"attempt":r.attempt,"checkpoint":r.checkpoint,"reviewer":r.reviewed_by});
    tx.execute(
        "INSERT INTO workflow_history(run,entry) VALUES(?,?)",
        params![r.id, entry.to_string()],
    )
    .map_err(db_error)?;
    crate::audit::change(tx, None, "workflow", &r.state)?;
    Ok(())
}

pub(super) fn history(e: &LinkEngine, r: &Run) -> Result<Value> {
    let rows =
        e.db.lock()
            .prepare("SELECT entry FROM workflow_history WHERE run=? ORDER BY seq")
            .map_err(db_error)?
            .query_map([&r.id], |row| row.get::<_, String>(0))
            .map_err(db_error)?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(db_error)?;
    let values = rows
        .iter()
        .map(|s| serde_json::from_str::<Value>(s).map_err(|_| BAD.to_string()))
        .collect::<Result<Vec<_>>>()?;
    Ok(json!({"id":r.id,"history":values}))
}

pub(super) fn list(e: &LinkEngine) -> Result<Value> {
    let db = e.db.lock();
    let definitions=db.prepare("SELECT name,revision,active,next FROM workflows ORDER BY name").map_err(db_error)?
        .query_map([],|r|Ok(json!({"name":r.get::<_,String>(0)?,"revision":r.get::<_,String>(1)?,"active":r.get::<_,bool>(2)?,"nextAt":r.get::<_,Option<i64>>(3)?}))).map_err(db_error)?
        .collect::<rusqlite::Result<Vec<_>>>().map_err(db_error)?;
    let rows = db
        .prepare("SELECT status FROM workflow_runs ORDER BY updated DESC,rowid DESC LIMIT 128")
        .map_err(db_error)?
        .query_map([], |r| r.get::<_, String>(0))
        .map_err(db_error)?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(db_error)?;
    let runs = rows
        .iter()
        .map(|s| serde_json::from_str::<Run>(s).map_err(|_| BAD.to_string()))
        .collect::<Result<Vec<_>>>()?;
    Ok(json!({"workflows":definitions,"runs":runs}))
}

pub(super) fn prune(tx: &Connection) -> Result<()> {
    tx.execute("DELETE FROM workflow_runs WHERE phase IN ('completed','cancelled','expired','skipped','failed') AND
      (updated<? OR id IN (SELECT id FROM workflow_runs WHERE phase IN ('completed','cancelled','expired','skipped','failed') ORDER BY updated DESC LIMIT -1 OFFSET 1000))",[now()-7*86400000]).map_err(db_error)?;
    Ok(())
}

pub(crate) fn invalidate(tx: &Connection) -> Result<()> {
    if !tx
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='workflows')",
            [],
            |r| r.get::<_, bool>(0),
        )
        .map_err(db_error)?
    {
        return Ok(());
    }
    tx.execute("UPDATE workflows SET active=0,next=NULL", [])
        .map_err(db_error)?;
    let rows=tx.prepare("SELECT status FROM workflow_runs WHERE due IS NOT NULL OR phase IN ('running','uncertain')").map_err(db_error)?
      .query_map([],|r|r.get::<_,String>(0)).map_err(db_error)?.collect::<rusqlite::Result<Vec<_>>>().map_err(db_error)?;
    for row in rows {
        let mut r: Run = serde_json::from_str(&row).map_err(|_| BAD)?;
        r.set(
            "cancelled",
            "Restored snapshot. Verify prior effects and authorize a new run.",
            0,
        );
        persist(tx, &mut r, None)?;
    }
    Ok(())
}
