//! Persist the exclusive claim before dispatch. Only a successful checkpoint
//! moves the cursor. An interrupted write never returns to the ready queue.
use super::*;

fn bound(e: &LinkEngine, r: &Run) -> Result<(Binding, LinkEngine)> {
    if !crate::events::active_source(e, &r.id)? {
        return Err("Event route withdrawn".into());
    }
    let b = store::definition(e, &r.name, &r.revision)?;
    let service = b.authority(e)?;
    if !b
        .spec
        .steps
        .get(r.checkpoint)
        .is_some_and(|s| s.name == r.step)
    {
        return Err(CHANGED.into());
    }
    Ok((b, service))
}

pub(super) fn change(e: &LinkEngine, input: &Value, reviewer: &str) -> Result<Value> {
    let mut r = load(e, text(input, "run")?)?;
    let action = text(input, "action")?;
    if r.terminal() || r.state == "running" {
        return Err(CHANGED.into());
    }
    if action == "cancel" {
        if r.state == "uncertain" {
            return Err("Reconcile the provider outcome first".into());
        }
        r.set("cancelled", "Cancelled by operator", 0);
        save(e, &mut r, None)?;
        return Ok(json!(r));
    }
    if action == "review" {
        if r.state != "review"
            || r.review != text(input, "review")?
            || r.step != text(input, "step")?
        {
            return Err(CHANGED.into());
        }
        if r.next_at <= now() || r.expires <= now() {
            r.set("expired", "Review deadline passed", 0);
            save(e, &mut r, None)?;
            return Err(CHANGED.into());
        }
        if bound(e, &r).is_err() {
            r.set("failed", MISSING, 0);
            save(e, &mut r, None)?;
            return Err(MISSING.into());
        }
        r.reviewed_by = reviewer.to_owned();
        match text(input, "decision")? {
            "accept" => r.set("queued", "Approved for this step", now()),
            "decline" => r.set("cancelled", "Declined by reviewer", 0),
            _ => return Err(BAD.into()),
        }
        save(e, &mut r, None)?;
    } else if action == "reconcile" {
        if r.state != "uncertain" || r.receipt != text(input, "receipt")? {
            return Err(CHANGED.into());
        }
        let outcome = text(input, "outcome")?;
        if outcome == "abandon" {
            r.set(
                "cancelled",
                "Operator abandoned unresolved delivery. Check upstream.",
                0,
            );
            save(e, &mut r, None)?;
            return Ok(json!(r));
        }
        let (b, _) = bound(e, &r)?;
        let step = &b.spec.steps[r.checkpoint];
        if outcome == "delivered" {
            let mut context = store::context(e, &r)?;
            context[&step.name] = project(&step.keep, &input["fields"], true)?;
            r.finish(&b);
            r.reason = "Confirmed upstream delivery".into();
            save(e, &mut r, Some(&context))?;
        } else if outcome == "not_delivered" && step.idempotency_field.is_some() {
            r.defer(step);
            save(e, &mut r, None)?;
        } else {
            return Err(BAD.into());
        }
    } else {
        return Err(BAD.into());
    }
    e.gateway.workflow_wakeup.notify_one();
    Ok(json!(r))
}

fn recover(e: &LinkEngine) -> Result<()> {
    let rows =
        e.db.lock()
            .prepare("SELECT id FROM workflow_runs WHERE phase='running'")
            .map_err(db_error)?
            .query_map([], |r| r.get::<_, String>(0))
            .map_err(db_error)?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(db_error)?;
    for id in rows {
        let mut r = load(e, &id)?;
        if r.writing {
            r.uncertain()
        } else if let Ok((b, _)) = bound(e, &r) {
            r.defer(&b.spec.steps[r.checkpoint])
        } else {
            r.set("failed", MISSING, 0)
        }
        save(e, &mut r, None)?;
    }
    Ok(())
}

fn timers(e: &LinkEngine) -> Result<()> {
    let due=e.db.lock().prepare("SELECT name,revision,next FROM workflows WHERE active=1 AND next<=? ORDER BY next LIMIT 4").map_err(db_error)?
        .query_map([now()],|r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?,r.get::<_,i64>(2)?)))
        .map_err(db_error)?.collect::<rusqlite::Result<Vec<_>>>().map_err(db_error)?;
    for (name, rev, prior) in due {
        // Only permanent definition, input or authorization failures pause a
        // schedule. Queue pressure and storage failures leave it due for retry.
        let prepared = store::definition(e, &name, &rev).and_then(|binding| {
            let timer = binding.spec.schedule.as_ref().ok_or(BAD)?;
            let next = timer.next()?;
            let input = project(&binding.spec.fields, &timer.input, true)?;
            if serde_json::to_vec(&json!({"input":input}))
                .map_err(|_| BAD)?
                .len()
                > 65536
            {
                return Err(BAD.into());
            }
            if binding.spec.steps.is_empty() {
                return Err(BAD.into());
            }
            binding.authority(e)?;
            Ok((binding, next))
        });
        let mut db = e.db.lock();
        let tx = db.transaction().map_err(db_error)?;
        let next = prepared.as_ref().ok().map(|(_, next)| *next);
        if tx.execute("UPDATE workflows SET next=?,active=? WHERE name=? AND revision=? AND next=? AND active=1",
           params![next,next.is_some(),name,rev,prior]).map_err(db_error)?!=1{continue}
        if let Ok((binding, _)) = prepared {
            let timer = binding.spec.schedule.as_ref().ok_or(BAD)?;
            store::enqueue(e, &tx, &binding, &timer.input, 0, binding.spec.lifetime_ms)?;
        } else {
            crate::audit::change(&tx, None, "workflow", "schedule-paused")?
        }
        tx.commit().map_err(db_error)?;
    }
    Ok(())
}

fn inputs(step: &Step, context: &Value, r: &Run) -> Result<Value> {
    let mut data = json!({});
    for (key, path) in &step.args {
        let (source, field) = path.split_once('.').ok_or(BAD)?;
        let v = &context[source][field];
        if !scalar(v) {
            return Err(BAD.into());
        }
        data[key] = v.clone();
    }
    if let Some(k) = &step.idempotency_field {
        data[k] = json!(ids::sha256_hex(
            format!("link-workflow/v1/{}/{}", r.id, step.name).as_bytes()
        ))
    }
    Ok(data)
}

async fn dispatch(e: &LinkEngine, id: &str) -> Result<()> {
    let _lock = crate::backup::activity(&e.config.data_dir)?;
    let mut r = load(e, id)?;
    let time = now();
    if r.state == "running" {
        // A stopped task or a checkpoint I/O error can leave a claim behind
        // even without a process restart. Never reuse its write automatically.
        if r.next_at > time {
            return Ok(());
        }
        if r.writing {
            r.uncertain()
        } else if let Ok((b, _)) = bound(e, &r) {
            r.defer(&b.spec.steps[r.checkpoint])
        } else {
            r.set("failed", MISSING, 0)
        }
        return save(e, &mut r, None);
    }
    if r.terminal() || r.next_at == 0 || r.next_at.min(r.expires) > time {
        return Ok(());
    }
    if time >= r.expires || r.state == "review" {
        r.set("expired", "Workflow or review expired", 0);
        return save(e, &mut r, None);
    }
    if r.checkpoint == 0
        && r.state == "queued"
        && r.attempt == 0
        && r.reviewed_by.is_empty()
        && time > r.late_after
    {
        r.set("skipped", "Missed the allowed start window", 0);
        return save(e, &mut r, None);
    }
    let Ok((b, mut service)) = bound(e, &r) else {
        r.set("failed", MISSING, 0);
        return save(e, &mut r, None);
    };
    let s = &b.spec.steps[r.checkpoint];
    if s.kind == "wait" {
        if r.state == "waiting" {
            r.finish(&b)
        } else {
            r.set("waiting", "Waiting for the timer", time + s.delay_ms)
        }
        return save(e, &mut r, None);
    }
    if s.review_ms > 0 && r.reviewed_by.is_empty() {
        r.set(
            "review",
            "Approve or decline the named step",
            (time + s.review_ms).min(r.expires),
        );
        r.review = key();
        return save(e, &mut r, None);
    }
    let Ok(mut context) = store::context(e, &r) else {
        r.set("failed", "Cannot verify checkpoint", 0);
        return save(e, &mut r, None);
    };
    let Ok(input) = inputs(s, &context, &r) else {
        r.set("failed", "Missing checkpoint field", 0);
        return save(e, &mut r, None);
    };
    r.writing = s.kind == "write";
    r.attempt += 1;
    r.set("running", "Claimed for delivery", time + 35000);
    save(e, &mut r, None)?;
    service.audit.trace = r.id.clone();
    service.audit.reviewer = (!r.reviewed_by.is_empty()).then(|| r.reviewed_by.clone());
    let path = format!("tools.{}.{}", b.spec.app, s.tool);
    let budget = Duration::from_millis((r.expires - now()).clamp(1, 30000) as u64);
    let response = tokio::time::timeout(
        budget,
        service.invoke_tool_path(&path, input, !r.reviewed_by.is_empty(), None),
    )
    .await;

    let result = match response {
        Ok(Ok(ToolExecOutcome::Completed(v))) => Some(v),
        Ok(Ok(_)) => {
            r.set(
                "failed",
                "Unexpected interactive request. Update the workflow.",
                0,
            );
            return save(e, &mut r, None);
        }
        _ => None,
    };
    let state = result.as_ref().and_then(|v| v["status"].as_str());
    match state {
        Some("ok") => {
            let projected = project(&s.keep, &result.as_ref().unwrap()["data"], false);
            if let Ok(fields) = projected {
                context[&s.name] = fields;
                if context.to_string().len() <= 65536 {
                    r.finish(&b);
                    return save(e, &mut r, Some(&context));
                }
            }
            if r.writing {
                r.uncertain()
            } else {
                r.set("failed", "Missing or oversized output fields", 0)
            }
        }
        Some("permanent") => r.set("failed", "Provider returned a permanent refusal", 0),
        Some("not_delivered") if r.writing && s.idempotency_field.is_some() => r.defer(s),
        Some("retry" | "not_delivered") if !r.writing => r.defer(s),
        _ if r.writing => r.uncertain(),
        None if result.is_none() => r.defer(s),
        _ => r.set("failed", "Expected a workflow status from the tool", 0),
    }
    save(e, &mut r, None)
}

pub(crate) fn start(e: LinkEngine) -> Result<()> {
    // The service already owns the exclusive installation lock. Recover
    // abandoned claims before any new HTTP or scheduled intake is serviced.
    recover(&e)?;
    tokio::spawn(async move {
        let mut running = tokio::task::JoinSet::new();
        let mut sweep = now();
        let mut retry_timers = 0i64;
        loop {
            // Sleep until a due instant, a completed step, or new intake.
            // An idle gateway should not poll its storage for work every tick.
            let delay = if running.len() >= 4 {
                1000
            } else {
                let at=e.db.lock().query_row(
                    "SELECT min(t) FROM (SELECT min(due) AS t FROM workflow_runs UNION ALL SELECT max(min(next),?) FROM workflows WHERE active=1)",
                    [retry_timers], |r|r.get::<_,Option<i64>>(0)
                ).ok().flatten();
                (at.unwrap_or(sweep).min(sweep) - now()).clamp(30, 60000) as u64
            };
            tokio::select! {
                _=e.gateway.shutdown()=>break,
                _=e.gateway.workflow_wakeup.notified()=>{},
                _=running.join_next(), if !running.is_empty()=>{},
                _=tokio::time::sleep(Duration::from_millis(delay))=>{}
            }
            while running.try_join_next().is_some() {}
            if running.len() >= 4 {
                continue;
            }
            let Ok(_activity) = crate::backup::activity(&e.config.data_dir) else {
                continue;
            };
            if now() >= sweep {
                let _ = store::prune(&e.db.lock());
                sweep = now() + 60000;
            }
            if now() >= retry_timers && timers(&e).is_err() {
                retry_timers = now() + 1000;
            }
            let work = {
                let db = e.db.lock();
                let Ok(mut query) = db.prepare(
                    "SELECT id FROM workflow_runs WHERE due<=? ORDER BY due,rowid LIMIT 4",
                ) else {
                    continue;
                };
                let Ok(items) = query.query_map([now()], |r| r.get::<_, String>(0)) else {
                    continue;
                };
                items.flatten().collect::<Vec<_>>()
            };
            for id in work {
                if running.len() >= 4 {
                    break;
                }
                let engine = e.clone();
                running.spawn(async move { dispatch(&engine, &id).await });
            }
        }
    });
    Ok(())
}
