use crate::engine::LinkEngine;
use chrono::{DateTime, Duration as ChronoDuration, Utc};
use cron::Schedule as CronSchedule;
use std::str::FromStr;
use std::time::Duration;

/// Lightweight background scheduler polling enabled app schedules every 15 seconds.
pub fn spawn_scheduler(engine: LinkEngine) {
    tokio::spawn(async move {
        let mut ticker = tokio::time::interval(Duration::from_secs(15));
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            ticker.tick().await;
            let Ok(_activity) = crate::backup::activity(&engine.config.data_dir) else {
                continue;
            };
            let Ok(schedules) = engine.db.list_schedules(None) else {
                continue;
            };
            let now = Utc::now();
            for sch in schedules {
                if !sch.enabled {
                    continue;
                }
                let due = match &sch.next_run_at {
                    Some(ts) => DateTime::parse_from_rfc3339(ts)
                        .map(|dt| dt.with_timezone(&Utc) <= now)
                        .unwrap_or(true),
                    None => true,
                };
                if !due {
                    continue;
                }
                let next = compute_next_run(&sch.kind, &sch.spec, now);
                let run_ts = now.to_rfc3339();
                if next.is_none() {
                    let _ = engine.db.set_schedule_enabled(&sch.id, false);
                    let _ = engine.db.update_schedule_run(
                        &sch.id,
                        &run_ts,
                        None,
                        "error",
                        Some(&format!(
                            "Invalid {} schedule spec '{}'",
                            sch.kind, sch.spec
                        )),
                    );
                    continue;
                }
                match engine.run_schedule(&sch).await {
                    Ok(_) => {
                        let _ = engine.db.update_schedule_run(
                            &sch.id,
                            &run_ts,
                            next.as_deref(),
                            "ok",
                            None,
                        );
                    }
                    Err(err) => {
                        let pending = engine.shared() || engine
                            .db
                            .lock()
                            .query_row(
                                "SELECT EXISTS(SELECT 1 FROM service_schedules WHERE schedule=?)",
                                [&sch.id],
                                |r| r.get::<_, bool>(0),
                            )
                            .unwrap_or(true);
                        if pending {
                            let _ = engine.db.set_schedule_enabled(&sch.id, false);
                        }
                        let _ = engine.db.update_schedule_run(
                            &sch.id,
                            &run_ts,
                            next.as_deref(),
                            if pending {"paused"} else {"error"},
                            Some(if pending{"Review service identity, account and app deployment before re-enabling"}else{&err}),
                        );
                    }
                }
            }
        }
    });
}

pub(crate) fn compute_next_run(kind: &str, spec: &str, from: DateTime<Utc>) -> Option<String> {
    match kind {
        "interval" => {
            let secs = spec.parse::<i64>().unwrap_or(3600).max(10);
            Some((from + ChronoDuration::seconds(secs)).to_rfc3339())
        }
        "cron" => {
            // `cron` crate expects 6 or 7 fields (sec min hr dom mon dow [yr]).
            // Accept standard 5-field cron by prepending "0 ".
            let expr = if spec.split_whitespace().count() == 5 {
                format!("0 {spec}")
            } else {
                spec.to_string()
            };
            CronSchedule::from_str(&expr)
                .ok()
                .and_then(|s| s.after(&from).next())
                .map(|dt| dt.to_rfc3339())
        }
        _ => None,
    }
}
