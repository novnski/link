//! Expiring, encrypted browser capabilities and operator-issued review sessions.
//! Only hashes of bearer handles are retained. Never log a handle or raw path.
use crate::{engine::LinkEngine, ids::sha256_hex, workspace::Actor};
use axum::{
    Json,
    extract::{Extension, Request, State},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
};
use rusqlite::{Connection, params};
use serde_json::{Value, json};

const COOKIE: &str = "__Host-link_session";
fn now() -> i64 {
    chrono::Utc::now().timestamp_millis()
}
fn random() -> String {
    hex::encode(rand::random::<[u8; 32]>())
}
fn err(_: rusqlite::Error) -> String {
    "Browser state unavailable".into()
}

pub(crate) fn init(c: &Connection) -> rusqlite::Result<()> {
    c.execute_batch("
    CREATE TABLE IF NOT EXISTS web_capabilities(digest TEXT PRIMARY KEY,expires INTEGER NOT NULL,payload BLOB NOT NULL);
    CREATE TABLE IF NOT EXISTS web_sessions(digest TEXT PRIMARY KEY,expires INTEGER NOT NULL,binding TEXT NOT NULL);
    CREATE TABLE IF NOT EXISTS web_answers(digest TEXT PRIMARY KEY,expires INTEGER NOT NULL,payload BLOB NOT NULL);")
}
pub(crate) fn prune(c: &Connection) -> Result<(), String> {
    for table in ["web_capabilities", "web_sessions", "web_answers"] {
        c.execute(&format!("DELETE FROM {table} WHERE expires<=?"), [now()])
            .map_err(err)?;
    }
    Ok(())
}

impl LinkEngine {
    pub(crate) fn shared(&self) -> bool {
        self.db
            .lock()
            .query_row("SELECT EXISTS(SELECT 1 FROM workspace)", [], |r| r.get(0))
            .unwrap_or(true)
    }

    pub(crate) fn external_base(&self) -> Result<String, String> {
        if let Some(public) = &self.config.public_origin {
            return Ok(public.base.clone());
        }
        if !matches!(self.config.host.as_str(), "127.0.0.1" | "localhost") {
            return Err("Browser links require a trusted origin".into());
        }
        Ok(format!("http://127.0.0.1:{}", self.config.port))
    }

    pub(crate) fn handle(&self, kind: &str, mut data: Value, ttl: i64) -> Result<String, String> {
        let value = random();
        let digest = sha256_hex(format!("/{kind}/{value}").as_bytes());
        let expires = now() + ttl;
        data["origin"] = json!(if kind == "input" {
            self.config.base_url()
        } else {
            self.external_base()?
        });
        data["nonce"] = json!(random());
        // Store the return path only inside the existing encrypted, expiring
        // capability. A console reviewer can never enumerate other links.
        if matches!(kind, "approve" | "review") && crate::console::enabled(self) {
            data["consolePath"] = json!(format!("/{kind}/{value}"));
        }
        let payload = self
            .vault
            .encrypt(
                &format!("web:{digest}:{expires}"),
                &serde_json::to_vec(&data).map_err(|_| "Invalid browser request")?,
            )
            .map_err(|_| "Cannot protect browser request")?;
        let db = self.db.lock();
        prune(&db)?;
        if db.execute("INSERT INTO web_capabilities SELECT ?1,?2,?3 WHERE (SELECT count(*) FROM web_capabilities)<256",params![digest,expires,payload]).map_err(err)?!=1{return Err("Too many open browser requests".into())}
        Ok(value)
    }

    pub(crate) fn capability(&self, kind: &str, data: Value) -> Result<String, String> {
        let base = self.external_base()?;
        Ok(format!(
            "{base}/{kind}/{}",
            self.handle(kind, data, 600000)?
        ))
    }

    pub(crate) fn pending_page(&self, path: &str) -> Option<(i64, Value)> {
        let digest = sha256_hex(path.as_bytes());
        let (until, bytes): (i64, Vec<u8>) = self
            .db
            .lock()
            .query_row(
                "SELECT expires,payload FROM web_capabilities WHERE digest=? AND expires>?",
                params![digest, now()],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .ok()?;
        let raw = self
            .vault
            .decrypt(&format!("web:{digest}:{until}"), &bytes)
            .ok()?;
        let value: Value = serde_json::from_slice(&raw).ok()?;
        let origin = if path.starts_with("/input/") {
            self.config.base_url()
        } else {
            self.external_base().ok()?
        };
        (value["origin"] == origin).then_some((until, value))
    }

    pub(crate) fn claim_page(&self, path: &str) -> bool {
        self.db
            .lock()
            .execute(
                "DELETE FROM web_capabilities WHERE digest=? AND expires>?",
                params![sha256_hex(path.as_bytes()), now()],
            )
            .ok()
            == Some(1)
    }

    pub(crate) fn store_answer(
        &self,
        scope: &str,
        id: &str,
        until: i64,
        data: &Value,
    ) -> Result<(), String> {
        let digest = sha256_hex(format!("{scope}/{id}").as_bytes());
        let sealed = self
            .vault
            .encrypt(
                &format!("answer:{digest}:{until}"),
                &serde_json::to_vec(data).map_err(|_| "Invalid answer")?,
            )
            .map_err(|_| "Cannot save answer")?;
        if self.db.lock().execute("INSERT INTO web_answers SELECT ?1,?2,?3 WHERE (SELECT count(*) FROM web_answers)<256",params![digest,until,sealed]).map_err(err)?!=1{return Err("Answer capacity reached".into())}
        Ok(())
    }

    pub fn browser_result(&self, id: &str) -> Option<Value> {
        self.revalidate().ok()?;
        let digest = sha256_hex(format!("{}/{id}", self.scope_id()).as_bytes());
        let (until, bytes): (i64, Vec<u8>) = self
            .db
            .lock()
            .query_row(
                "DELETE FROM web_answers WHERE digest=? AND expires>? RETURNING expires,payload",
                params![digest, now()],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .ok()?;
        serde_json::from_slice(
            &self
                .vault
                .decrypt(&format!("answer:{digest}:{until}"), &bytes)
                .ok()?,
        )
        .ok()
    }

    fn owner_stamp(&self) -> Result<String, String> {
        let key = self
            .gateway
            .access
            .as_ref()
            .ok_or("Use the running gateway")?;
        Ok(format!(
            "owner:{}",
            sha256_hex(format!("{key}:{}:{}", self.external_base()?, self.shared()).as_bytes())
        ))
    }

    pub(crate) fn login_code(&self, actor: Option<&Actor>) -> Result<Value, String> {
        if self.config.public_origin.is_none() || !(self.shared() || crate::console::enabled(self))
        {
            return Err("Configure a shared HTTPS gateway first".into());
        }
        let binding = match actor {
            None => self.owner_stamp()?,
            Some(a) if a.role != "service" => a.policy.binding.clone(),
            Some(_) => return Err("Interactive user required".into()),
        };
        Ok(
            json!({"url":format!("{}/session",self.external_base()?),"code":self.handle("login",json!({"binding":binding}),120000)?,"expiresIn":120}),
        )
    }

    pub(crate) fn browser_user(&self, h: &HeaderMap) -> Result<(LinkEngine, String), StatusCode> {
        let raw = h
            .get("cookie")
            .and_then(|v| v.to_str().ok())
            .and_then(|line| {
                line.split(';')
                    .find_map(|part| part.trim().strip_prefix(&format!("{COOKIE}=")))
            })
            .ok_or(StatusCode::UNAUTHORIZED)?;
        let digest = sha256_hex(raw.as_bytes());
        let binding: String = self
            .db
            .lock()
            .query_row(
                "SELECT binding FROM web_sessions WHERE digest=? AND expires>?",
                params![digest, now()],
                |r| r.get(0),
            )
            .map_err(|_| StatusCode::UNAUTHORIZED)?;
        if binding == self.owner_stamp().map_err(|_| StatusCode::FORBIDDEN)? {
            return Ok((self.clone(), digest));
        }
        let user = self
            .request_owner(&binding)
            .map_err(|_| StatusCode::FORBIDDEN)?;
        if !user.actor.as_ref().is_some_and(|a| a.role != "service") {
            return Err(StatusCode::FORBIDDEN);
        }
        Ok((user, digest))
    }
}

pub async fn issue(State(e): State<LinkEngine>, a: Option<Extension<Actor>>) -> Response {
    match e.login_code(a.as_ref().map(|x| &x.0)) {
        Ok(code) => Json(code).into_response(),
        Err(_) => StatusCode::FORBIDDEN.into_response(),
    }
}

pub async fn login(e: LinkEngine, req: Request) -> Response {
    if req.method() == "GET" {
        let directory = if e.gateway.directory.is_some() {
            r#"<p><a href="/sso/start">Sign in with your organization</a></p>"#
        } else {
            ""
        };
        let offer = if e.shared() && crate::console::enabled(&e) {
            r#"<small>Sign-in codes expire after two minutes.</small><details><summary>Have an invitation?</summary><p>Join this workspace for one browser session of up to 15 minutes. This uses the code once. To keep access on your computer, accept it in the Link app or terminal instead.</p><form method=post><label>Invitation code<input type=password name=invite autocomplete=off required maxlength=80></label><button>Accept invitation</button></form></details>"#
        } else {
            ""
        };
        return crate::web::page(format!(
            "<h1>Sign in to Link</h1>{directory}<form method=post><label>One-time code from your device<input type=password name=code autocomplete=off required></label><button>Sign in</button></form>{offer}"
        ));
    }
    if req.method() != "POST" {
        return StatusCode::METHOD_NOT_ALLOWED.into_response();
    }
    let Ok(body) = axum::body::to_bytes(req.into_body(), 2048).await else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    let fields = url::form_urlencoded::parse(&body).collect::<Vec<_>>();
    let [(key, code)] = fields.as_slice() else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    if key == "invite" && e.shared() && crate::console::enabled(&e) {
        let Ok(member) = e.accept_browser_invite(code.trim().to_string()) else {
            let mut response=crate::web::page(r#"<h1>Invitation unavailable</h1><p>Check the workspace address or ask for a new code.</p><a href="/session">Try again</a>"#.into());
            *response.status_mut() = StatusCode::UNAUTHORIZED;
            return response;
        };
        let ttl = (member.expires_at - chrono::Utc::now().timestamp()).clamp(1, 900);
        return session(&e, &member.policy.binding, ttl, None);
    }
    if key != "code" {
        return StatusCode::BAD_REQUEST.into_response();
    }
    let path = format!("/login/{code}");
    let Some((_, data)) = e.pending_page(&path) else {
        return StatusCode::UNAUTHORIZED.into_response();
    };
    if !e.claim_page(&path) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    session(&e, data["binding"].as_str().unwrap_or_default(), 900, None)
}

pub(crate) fn session(e: &LinkEngine, bind: &str, ttl: i64, location: Option<&str>) -> Response {
    let key = random();
    let Ok(operator) = e.owner_stamp() else {
        return StatusCode::FORBIDDEN.into_response();
    };
    if bind != operator && e.request_owner(bind).is_err() {
        return StatusCode::FORBIDDEN.into_response();
    }
    let digest = sha256_hex(key.as_bytes());
    let saved = e.db.lock().execute(
        "INSERT INTO web_sessions SELECT ?1,?2,?3 WHERE (SELECT count(*) FROM web_sessions)<512",
        params![digest, now() + ttl * 1000, bind],
    );
    if saved.ok() != Some(1) {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    }
    let mut response = crate::web::page(if crate::console::enabled(e) {
        r#"<h1>Signed in</h1><p>Your Link session is ready.</p><a href="/console">Open console</a>"#
            .into()
    } else {
        "<h1>Signed in</h1><p>Return to the review or account page in this browser.</p>".into()
    });
    if let Some(url) = location {
        *response.status_mut() = StatusCode::SEE_OTHER;
        response
            .headers_mut()
            .insert("location", url.parse().unwrap());
    }
    response.headers_mut().insert(
        "set-cookie",
        format!("{COOKIE}={key}; Path=/; Secure; HttpOnly; SameSite=Strict; Max-Age={ttl}")
            .parse()
            .unwrap(),
    );
    response
}
