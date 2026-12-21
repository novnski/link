use super::*;

fn single<'a>(headers: &'a HeaderMap, key: &str) -> Option<&'a str> {
    let mut values = headers.get_all(key).iter();
    let first = values.next()?.to_str().ok()?;
    if values.next().is_some() {
        return None;
    }
    Some(first)
}

fn validate(h: &Hook, headers: &HeaderMap, raw: &[u8]) -> Option<String> {
    let id = single(headers, "webhook-id")?;
    let ts = single(headers, "webhook-timestamp")?;
    let signatures = single(headers, "webhook-signature")?;
    let at = ts.parse::<i64>().ok()?;
    if signatures.len() > 512
        || ts != at.to_string()
        || at.abs_diff(now() / 1000) > 300
        || id.is_empty()
        || id.len() > 128
        || !id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
    {
        return None;
    }
    let previous = h
        .previous
        .as_ref()
        .filter(|(_, until)| *until >= now())
        .map(|(secret, _)| secret);
    for item in signatures.split_ascii_whitespace().take(4) {
        let Some(tag) = item
            .strip_prefix("v1,")
            .and_then(|v| STANDARD.decode(v).ok())
        else {
            continue;
        };
        for key in std::iter::once(&h.current).chain(previous) {
            if signature(key, id, ts, raw).ok()?.verify_slice(&tag).is_ok() {
                return Some(sha256_hex(id.as_bytes()));
            }
        }
    }
    None
}

fn queued(
    e: &LinkEngine,
    h: &Hook,
    headers: &HeaderMap,
    raw: &[u8],
) -> std::result::Result<(StatusCode, Value), StatusCode> {
    let unauth = StatusCode::UNAUTHORIZED;
    let busy = StatusCode::TOO_MANY_REQUESTS;
    let offline = StatusCode::SERVICE_UNAVAILABLE;
    let invalid = StatusCode::UNPROCESSABLE_ENTITY;
    let message = validate(h, headers, raw).ok_or(unauth)?;
    let body: Value = serde_json::from_slice(raw).map_err(|_| StatusCode::BAD_REQUEST)?;
    if body["type"] != h.kind {
        return Err(invalid);
    }
    let binding = h.workflow(e).map_err(|_| offline)?;
    let input = binding.event_input(&body["data"]).map_err(|_| invalid)?;
    let hash = sha256_hex(raw);
    let subscribers =
        e.db.lock()
            .prepare("SELECT name,config FROM event_targets WHERE route=? AND active=1 LIMIT 32")
            .map_err(|_| offline)?
            .query_map([&h.route], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, Vec<u8>>(1)?))
            })
            .map_err(|_| offline)?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(|_| offline)?;
    let mut targets = vec![];
    for (name, blob) in subscribers {
        let t: Target = unseal(e, "target", &name, &blob).map_err(|_| offline)?;
        if t.allowed(e, h).is_ok() {
            targets.push(t)
        }
    }
    let mut db = e.db.lock();
    let tx = db.transaction().map_err(|_| offline)?;
    // Recheck against the current key after acquiring the admission transaction.
    let protected: Vec<u8> = tx
        .query_row(
            "SELECT config FROM event_hooks WHERE route=? AND active=1 AND revision=?",
            params![h.route, h.revision],
            |r| r.get(0),
        )
        .map_err(|_| offline)?;
    let current: Hook = unseal(e, "route", &h.route, &protected).map_err(|_| offline)?;
    validate(&current, headers, raw).ok_or(unauth)?;
    let duplicate: Option<(String, String)> = tx
        .query_row(
            "SELECT id,content FROM event_receipts WHERE route=? AND message=?",
            params![h.route, message],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
        .map_err(|_| offline)?;
    if let Some((receipt, known)) = duplicate {
        if known != hash {
            return Err(StatusCode::CONFLICT);
        }
        tx.execute(
            "UPDATE event_receipts SET duplicates=duplicates+1 WHERE id=?",
            [&receipt],
        )
        .map_err(|_| offline)?;
        tx.commit().map_err(|_| offline)?;
        return Ok((StatusCode::OK, json!({"receipt":receipt,"duplicate":true})));
    }
    let (pending,rate):(i64,i64)=tx.query_row(
        "SELECT count(CASE WHEN w.due IS NOT NULL OR w.phase IN ('uncertain','running') THEN 1 END),
         count(CASE WHEN r.created>? THEN 1 END)
         FROM event_receipts r LEFT JOIN workflow_runs w ON w.id=r.run WHERE r.route=?",
         params![now()-60000,h.route],|r|Ok((r.get(0)?,r.get(1)?))).map_err(|_|offline)?;
    if pending>=h.limit||rate>=120 ||
      tx.query_row("SELECT (SELECT count(*) FROM event_deliveries WHERE due IS NOT NULL)+?1>2048 OR (SELECT count(*) FROM event_receipts)>=20000",[targets.len() as i64],|r|r.get::<_,bool>(0)).map_err(|_|offline)?{return Err(busy)}
    let run = store::enqueue(e, &tx, &binding, &input, h.delay, 60000).map_err(|reason| {
        if reason.contains("queue full") {
            busy
        } else {
            offline
        }
    })?;
    let receipt = token();
    let created = now();
    tx.execute("INSERT INTO event_receipts(id,route,hook_revision,message,content,run,created) VALUES(?,?,?,?,?,?,?)",
      params![receipt,h.route,h.revision,message,hash,run.id,created]).map_err(|_|offline)?;
    for target in targets {
        tx.execute(
            "INSERT INTO event_deliveries(id,receipt,name,revision,state,reason,updated)
            SELECT ?,?,?,?,'waiting','Waiting for workflow',? WHERE EXISTS(
               SELECT 1 FROM event_targets WHERE active=1 AND name=? AND revision=?)",
            params![
                token(),
                receipt,
                target.name,
                target.revision,
                created,
                target.name,
                target.revision
            ],
        )
        .map_err(|_| offline)?;
    }
    crate::audit::change(&tx, None, "event", "accepted").map_err(|_| offline)?;
    tx.commit().map_err(|_| offline)?;
    e.gateway.workflow_wakeup.notify_one();
    Ok((
        StatusCode::ACCEPTED,
        json!({"receipt":receipt,"duplicate":false}),
    ))
}

pub(crate) async fn inbound(e: &LinkEngine, request: Request) -> Response {
    let mut response = match receive(e, request).await {
        Ok((status, value)) => (status, Json(value)).into_response(),
        Err(status) => status.into_response(),
    };
    response
        .headers_mut()
        .insert("cache-control", "no-store".parse().unwrap());
    if response.status() == StatusCode::TOO_MANY_REQUESTS {
        response
            .headers_mut()
            .insert("retry-after", "5".parse().unwrap());
    }
    response
}
async fn receive(
    e: &LinkEngine,
    request: Request,
) -> std::result::Result<(StatusCode, Value), StatusCode> {
    let missing = StatusCode::NOT_FOUND;
    let route = request
        .uri()
        .path()
        .strip_prefix("/hooks/")
        .ok_or(missing)?;
    if request.method() != "POST"
        || request.uri().query().is_some()
        || !valid_target("event", route)
    {
        return Err(missing);
    }
    let registered = hook(e, route).map_err(|_| missing)?;
    if !single(request.headers(), "content-type")
        .is_some_and(|v| v.split(';').next() == Some("application/json"))
        || request.headers().contains_key("content-encoding")
    {
        return Err(StatusCode::UNSUPPORTED_MEDIA_TYPE);
    }
    let (parts, stream) = request.into_parts();
    let raw = tokio::time::timeout(Duration::from_secs(5), axum::body::to_bytes(stream, 65536))
        .await
        .map_err(|_| StatusCode::REQUEST_TIMEOUT)?
        .map_err(|_| StatusCode::PAYLOAD_TOO_LARGE)?;
    queued(e, &registered, &parts.headers, &raw)
}
