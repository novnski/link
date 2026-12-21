//! Durable fan-out is distinct from the MCP client's catalog subscriptions.
//! A retried HTTP request always uses the same signed message ID.
use super::*;

pub(crate) fn committed(tx: &Connection, run: &store::Run) -> Result<()> {
    let (state, due, reason) = if run.state == "completed" {
        ("queued", Some(now()), "Ready for delivery")
    } else {
        ("stopped", None, "Workflow did not complete")
    };
    tx.execute(
        "UPDATE event_deliveries SET state=?,due=?,reason=?,updated=? WHERE state='waiting' AND
        receipt IN (SELECT id FROM event_receipts WHERE run=?)",
        params![state, due, reason, now(), run.id],
    )
    .map_err(error)?;
    Ok(())
}

struct Dispatch {
    id: String,
    target: Target,
    hook: Hook,
    sequence: i64,
    attempt: i64,
    run: String,
    created: i64,
}
impl Dispatch {
    fn load(e: &LinkEngine, id: &str) -> Result<Self> {
        let (name, raw, route, sequence, attempt, run, created): (
            String,
            Vec<u8>,
            String,
            i64,
            i64,
            String,
            i64,
        ) =
            e.db.lock()
                .query_row(
                    "SELECT d.name,t.config,r.route,d.sequence,d.attempt,r.run,r.created
            FROM event_deliveries d JOIN event_receipts r ON r.id=d.receipt
            JOIN event_hooks h ON h.route=r.route AND h.revision=r.hook_revision
            JOIN event_targets t ON d.name=t.name AND t.revision=d.revision
            WHERE d.id=? AND t.active=1 AND h.active=1",
                    [id],
                    |r| {
                        Ok((
                            r.get(0)?,
                            r.get(1)?,
                            r.get(2)?,
                            r.get(3)?,
                            r.get(4)?,
                            r.get(5)?,
                            r.get(6)?,
                        ))
                    },
                )
                .map_err(|_| DISABLED)?;
        let target = unseal(e, "target", &name, &raw)?;
        let hook = hook(e, &route)?;
        Ok(Self {
            id: id.to_owned(),
            target,
            hook,
            sequence,
            attempt,
            run,
            created,
        })
    }
    fn authorize(&self, e: &LinkEngine) -> Result<()> {
        if self.created < now() - 7 * 86400000 {
            return Err(DISABLED.into());
        }
        self.hook.workflow(e)?;
        self.target.allowed(e, &self.hook)
    }
    fn payload(&self, e: &LinkEngine) -> Result<Vec<u8>> {
        let r = store::load(e, &self.run)?;
        if r.state != "completed" || r.revision != self.hook.pin {
            return Err(DISABLED.into());
        }
        let context = store::context(e, &r)?;
        let mut data = json!({});
        for field in &self.target.fields {
            let (from, key) = self
                .hook
                .fields
                .get(field)
                .and_then(|s| s.split_once('.'))
                .ok_or(DISABLED)?;
            let value = &context[from][key];
            if !workflows::scalar(value) {
                return Err(INVALID.into());
            }
            data[field] = value.clone();
        }
        let packet = serde_json::to_vec(
            &json!({"type":self.hook.publish,"data":data,"createdAtMs":self.created}),
        )
        .map_err(error)?;
        if packet.len() > 65536 {
            return Err("Projected event too large".into());
        }
        Ok(packet)
    }
    fn claim(&mut self, e: &LinkEngine) -> Result<bool> {
        let mut db = e.db.lock();
        let tx = db.transaction().map_err(error)?;
        let t = now();
        let next: i64 = tx
            .query_row(
                "SELECT next FROM event_targets WHERE name=? AND revision=? AND active=1",
                params![self.target.name, self.target.revision],
                |r| r.get(0),
            )
            .map_err(|_| DISABLED)?;
        if next > t {
            tx.execute("UPDATE event_deliveries SET due=? WHERE id=? AND sequence=? AND state IN ('queued','retry')",params![next,self.id,self.sequence]).map_err(error)?;
            tx.commit().map_err(error)?;
            return Ok(false);
        }
        if tx.execute("UPDATE event_deliveries SET state='sending',due=?,updated=?,attempt=attempt+1,sequence=sequence+1
                     WHERE id=? AND sequence=? AND due<=? AND state IN ('queued','retry')",
            params![t+15000,t,self.id,self.sequence,t]).map_err(error)?!=1{return Ok(false)}
        tx.execute(
            "UPDATE event_targets SET next=? WHERE name=?",
            params![t + self.target.interval, self.target.name],
        )
        .map_err(error)?;
        crate::audit::change(&tx, None, "event", "dispatch")?;
        tx.commit().map_err(error)?;
        self.sequence += 1;
        self.attempt += 1;
        Ok(true)
    }
    fn complete(&self, e: &LinkEngine, state: &str, reason: &str, due: Option<i64>) -> Result<()> {
        let mut db = e.db.lock();
        let tx = db.transaction().map_err(error)?;
        if tx.execute("UPDATE event_deliveries SET state=?,reason=?,due=?,updated=?,sequence=sequence+1 WHERE id=? AND sequence=? AND state='sending'",
            params![state,reason,due,now(),self.id,self.sequence]).map_err(error)?==1{
             crate::audit::change(&tx,None,"event",state)?;
        }
        tx.commit().map_err(error)
    }
}

async fn send(e: &LinkEngine, id: &str) -> Result<()> {
    let _lease = crate::backup::activity(&e.config.data_dir)?;
    let mut d = Dispatch::load(e, id)?;
    if !d.claim(e)? {
        return Ok(());
    }
    if d.authorize(e).is_err() {
        return d.complete(e, "revoked", "Destination or grant no longer valid", None);
    }
    if d.attempt > d.target.tries {
        return d.complete(e, "dead", "Check the receiver before redelivery", None);
    }
    let Ok(body) = d.payload(e) else {
        return d.complete(e, "dead", "Delivery data unavailable", None);
    };
    let Ok(http) = e.checked_http(&d.target.url).await else {
        return d.complete(e, "revoked", "Destination refused", None);
    };
    let latest = Dispatch::load(e, id)?;
    if latest.sequence != d.sequence || latest.authorize(e).is_err() {
        return d.complete(e, "revoked", "Grant changed", None);
    }
    let ts = (now() / 1000).to_string();
    let digest = signature(&d.target.secret, id, &ts, &body)?
        .finalize()
        .into_bytes();
    let result = http
        .post(&d.target.url)
        .timeout(Duration::from_secs(5))
        .header("content-type", "application/json")
        .header("webhook-id", id)
        .header("webhook-timestamp", ts)
        .header(
            "webhook-signature",
            format!("v1,{}", STANDARD.encode(digest)),
        )
        .body(body)
        .send()
        .await;
    let mut delay = (d.target.backoff * (1i64 << (d.attempt - 1))).min(60000);
    if let Ok(resp) = result {
        let status = resp.status();
        if status.is_success() {
            return d.complete(e, "delivered", "Acknowledged", None);
        }
        if !status.is_server_error() && !matches!(status.as_u16(), 408 | 429) {
            return d.complete(e, "dead", "Non-retryable destination response", None);
        }
        if let Some(secs) = resp
            .headers()
            .get("retry-after")
            .and_then(|s| s.to_str().ok())
            .and_then(|s| s.parse::<i64>().ok())
        {
            delay = delay.max(secs.clamp(0, 60) * 1000)
        }
    }
    if d.attempt == d.target.tries {
        d.complete(e, "dead", "Retry limit reached", None)
    } else {
        d.complete(
            e,
            "retry",
            "Transient or unknown HTTP outcome",
            Some(now() + delay),
        )
    }
}

pub(super) fn redeliver(e: &LinkEngine, id: &str, confirm: Option<&Value>) -> Result<Value> {
    let d = Dispatch::load(e, id)?;
    d.authorize(e)?;
    d.payload(e)?;
    let dead =
        e.db.lock()
            .query_row(
                "SELECT state='dead' AND sequence=? FROM event_deliveries WHERE id=?",
                params![d.sequence, id],
                |r| r.get::<_, bool>(0),
            )
            .map_err(error)?;
    if !dead {
        return Err(STALE.into());
    }
    let rev = sha256_hex(
        json!([id, d.sequence, d.hook.revision, d.target.revision])
            .to_string()
            .as_bytes(),
    );
    if let Some(confirm) = confirm {
        if confirm != &rev {
            return Err(STALE.into());
        }
        let mut db = e.db.lock();
        let tx = db.transaction().map_err(error)?;
        if tx.execute("UPDATE event_deliveries SET state='queued',attempt=0,due=?,reason='Operator redelivery',updated=?,sequence=sequence+1 WHERE id=? AND sequence=? AND state='dead'",
            params![now(),now(),id,d.sequence]).map_err(error)?!=1{return Err(STALE.into())}
        crate::audit::change(&tx, None, "event", "redeliver")?;
        tx.commit().map_err(error)?;
        e.gateway.event_wakeup.notify_one();
        return Ok(json!({"queued":true,"id":id}));
    }
    Ok(
        json!({"preview":true,"revision":rev,"id":id,"event":d.hook.publish,
        "fields":d.target.fields,"destination":destination(&d.target.url)?,"attempts":d.attempt,"target":d.target.name}),
    )
}

pub(super) fn list(e: &LinkEngine) -> Result<Value> {
    let db = e.db.lock();
    let rows=db.prepare("SELECT r.id,r.route,w.phase,r.created,r.duplicates FROM event_receipts r LEFT JOIN workflow_runs w ON r.run=w.id ORDER BY r.created DESC LIMIT 128")
      .map_err(error)?.query_map([],|r|Ok(json!({"receipt":r.get::<_,String>(0)?,"route":r.get::<_,String>(1)?,
        "workflow":r.get::<_,Option<String>>(2)?,"created":r.get::<_,i64>(3)?,"duplicates":r.get::<_,i64>(4)?})))
      .map_err(error)?.collect::<rusqlite::Result<Vec<_>>>().map_err(error)?;
    let routes=db.prepare("SELECT route,revision,active FROM event_hooks ORDER BY route LIMIT 128").map_err(error)?
      .query_map([],|r|Ok(json!({"route":r.get::<_,String>(0)?,"revision":r.get::<_,String>(1)?,"active":r.get::<_,bool>(2)?}))).map_err(error)?
      .collect::<rusqlite::Result<Vec<_>>>().map_err(error)?;
    Ok(json!({"notifications":"signed-http-v1","mcpEvents":false,"receipts":rows,"routes":routes}))
}

pub(super) fn status(e: &LinkEngine, id: &str) -> Result<Value> {
    let db = e.db.lock();
    let (run,phase,duplicates):(String,Option<String>,i64)=db.query_row("SELECT r.run,w.phase,r.duplicates FROM event_receipts r LEFT JOIN workflow_runs w ON w.id=r.run WHERE r.id=?",[id],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?))).map_err(|_|INVALID)?;
    let items=db.prepare("SELECT id,name,state,attempt,due,reason FROM event_deliveries WHERE receipt=? ORDER BY name")
       .map_err(error)?.query_map([id],|r|Ok(json!({"id":r.get::<_,String>(0)?,"name":r.get::<_,String>(1)?,"state":r.get::<_,String>(2)?,
            "attempts":r.get::<_,i64>(3)?,"nextAt":r.get::<_,Option<i64>>(4)?,"reason":r.get::<_,String>(5)?}))).map_err(error)?
       .collect::<rusqlite::Result<Vec<_>>>().map_err(error)?;
    Ok(
        json!({"receipt":id,"run":run,"workflow":phase.unwrap_or_else(||"expired".into()),"duplicates":duplicates,"deliveries":items}),
    )
}

pub(crate) fn start(e: LinkEngine) -> Result<()> {
    e.db.lock().execute("UPDATE event_deliveries SET state='retry',reason='Interrupted attempt',sequence=sequence+1,due=? WHERE state='sending'",[now()]).map_err(error)?;
    tokio::spawn(async move {
        let mut jobs = tokio::task::JoinSet::new();
        let mut prune = now();
        loop {
            let next =
                e.db.lock()
                    .query_row("SELECT min(due) FROM event_deliveries", [], |r| {
                        r.get::<_, Option<i64>>(0)
                    })
                    .ok()
                    .flatten();
            let delay = if jobs.len() >= 4 {
                1000
            } else {
                (next.unwrap_or(prune).min(prune) - now()).clamp(50, 60000)
            };
            tokio::select! {
                _=e.gateway.shutdown()=>break,
                _=e.gateway.event_wakeup.notified()=>{},
                _=jobs.join_next(),if !jobs.is_empty()=>{},
                _=tokio::time::sleep(Duration::from_millis(delay as u64))=>{}
            }
            while jobs.try_join_next().is_some() {}
            if jobs.len() >= 4 {
                continue;
            }
            let Ok(_lease) = crate::backup::activity(&e.config.data_dir) else {
                continue;
            };
            let due = {
                let db = e.db.lock();
                if prune <= now() {
                    let _=db.execute("DELETE FROM event_receipts WHERE created<? AND NOT EXISTS(
                        SELECT 1 FROM workflow_runs w WHERE w.id=event_receipts.run AND (w.due IS NOT NULL OR w.phase='uncertain'))",[now()-7*86400000]);
                    prune = now() + 60000;
                }
                let _=db.execute("UPDATE event_deliveries SET state='retry',sequence=sequence+1 WHERE state='sending' AND due<=?",[now()]);
                let Ok(mut stmt)=db.prepare("SELECT id FROM event_deliveries WHERE due<=? AND state IN ('queued','retry') ORDER BY due,rowid LIMIT 4")else{continue};
                let Ok(rows) = stmt.query_map([now()], |r| r.get::<_, String>(0)) else {
                    continue;
                };
                rows.flatten().collect::<Vec<_>>()
            };
            for id in due {
                if jobs.len() >= 4 {
                    break;
                }
                let gateway = e.clone();
                jobs.spawn(async move { send(&gateway, &id).await });
            }
        }
    });
    Ok(())
}
