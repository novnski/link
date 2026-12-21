//! Browser handoff for an upstream OAuth grant. The actual provider URL and
//! PKCE fields are confined to the browser and the sealed callback state.
use super::*;
use crate::ids::sha256_hex;
use axum::{
    extract::Request,
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Redirect, Response},
};
use rusqlite::params;

pub(crate) fn init(c: &rusqlite::Connection) -> rusqlite::Result<()> {
    c.execute_batch(
        "CREATE TABLE IF NOT EXISTS oauth_handoffs(
        address TEXT PRIMARY KEY REFERENCES gateway_connections(address) ON DELETE CASCADE,
        generation INTEGER NOT NULL, digest TEXT NOT NULL UNIQUE, expires INTEGER NOT NULL);
        CREATE TRIGGER IF NOT EXISTS clear_handoff AFTER UPDATE OF generation ON gateway_connections
        BEGIN DELETE FROM oauth_handoffs WHERE address=old.address; END;",
    )
}

pub(crate) fn redirect(base: &str, issuer: &str, issuer_supported: bool) -> String {
    if issuer_supported {
        format!("{base}/api/oauth/callback")
    } else {
        format!(
            "{base}/api/oauth/callback/{}",
            &sha256_hex(issuer.as_bytes())[..24]
        )
    }
}
pub(crate) fn matches(g: &Grant, config: &crate::config::Config) -> bool {
    config.public_origin.as_ref().is_some_and(|o| {
        g.redirect
            == redirect(
                &o.base,
                &g.issuer,
                g.options.get("requireIssuer") == Some(&json!(true)),
            )
    })
}

fn time() -> i64 {
    Utc::now().timestamp_millis()
}
fn key(path: &str) -> String {
    sha256_hex(path.as_bytes())
}
fn single<'a>(q: &'a [(String, String)], name: &str) -> Option<&'a str> {
    let mut fields = q.iter().filter(|v| v.0 == name);
    let first = fields.next()?.1.as_str();
    fields.next().is_none().then_some(first)
}

impl LinkEngine {
    pub(crate) fn auth_owner(&self, c: &Connection) -> Result<String> {
        if self.individual(c)? {
            return Ok(self.actor.as_ref().ok_or("Forbidden")?.subject.clone());
        }
        let p = self.secret_for(c)?;
        Ok(p.config["accountOwner"]
            .as_str()
            .unwrap_or("local")
            .to_owned())
    }
    pub(crate) fn can_refresh(&self, c: &Connection) -> bool {
        let Some(a) = &self.actor else {
            return self.scope.is_none();
        };
        let Ok(address) = self.public_address(c) else {
            return false;
        };
        a.role != "service"
            && self.auth_owner(c).is_ok_and(|owner| owner == a.subject)
            && a.policy.allows("account", &format!("saved/{address}"))
            && self.scope.as_ref().is_some_and(|s| {
                s.allow.iter().any(|t| {
                    t == "*" || t == &c.integration || t == address.trim_start_matches("tools.")
                })
            })
    }
    pub(crate) fn remote_pending(&self, c: &Connection) -> Option<i64> {
        self.config.public_origin.as_ref()?;
        self.db
            .lock()
            .query_row(
                "SELECT expires FROM oauth_handoffs WHERE address=? AND generation=? AND expires>?",
                params![c.address, c.generation, time()],
                |row| row.get(0),
            )
            .ok()
    }
    pub(crate) fn cancel_handoff(&self, c: &Connection) -> Result<bool> {
        let changed = self
            .db
            .lock()
            .execute(
                "DELETE FROM oauth_handoffs WHERE address=? AND generation=?",
                params![c.address, c.generation],
            )
            .map_err(err)?;
        if changed != 0 {
            self.gateway.auth.changed();
            self.record("provider.renew", "cancelled", None, None, None)?;
        }
        Ok(changed != 0)
    }
    pub(crate) fn sign_in_link(&self, c: &Connection) -> Result<Value> {
        if !self.can_refresh(c) {
            return Err("account_owner_required".into());
        }
        let p = self.flow_credentials(c)?;
        let g = p.grant.ok_or("oauth_required")?;
        if !matches(&g, &self.config) {
            return Err("configure_public_callback".into());
        }
        let owner = self.auth_owner(c)?;
        let data = json!({"address":c.address,"issuer":g.issuer,"owner":owner,"scope":g.scope,"generation":c.generation,
            "requester":self.scope_id(),"redirect":g.redirect,"resource":g.resource});
        let path = format!("/oauth/start/{}", self.handle("oauth/start", data, 600000)?);
        let until = time() + 600000;
        if self.db.lock().execute("INSERT OR REPLACE INTO oauth_handoffs SELECT address,generation,?1,?2 FROM gateway_connections WHERE address=?3 AND generation=?4",
            params![key(&path),until,c.address,c.generation]).map_err(err)?!=1{return Err("connection_changed".into())}
        self.gateway.auth.changed();
        let mut out = self.refresh_status(c);
        out["authUrl"] = json!(format!("{}{}", self.external_base()?, path));
        out["next"] = json!(
            "Open the Link page in a browser, then check status. Only retry a safe action after confirming the result."
        );
        Ok(out)
    }
    fn pending_target(&self, path: &str, v: &Value) -> Result<Connection> {
        let c = self.latest(v["address"].as_str().ok_or("missing_address")?)?;
        if v["generation"]!=c.generation || self.auth_owner(&c)?!=v["owner"] ||
            !self.db.lock().query_row("SELECT EXISTS(SELECT 1 FROM oauth_handoffs WHERE address=? AND generation=? AND digest=? AND expires>?)",
                params![c.address,c.generation,key(path),time()],|r|r.get::<_,bool>(0)).map_err(err)?{
            return Err("stale_handoff".into())
        }
        let requester = self.request_owner(v["requester"].as_str().ok_or("missing_actor")?)?;
        if !requester.can_refresh(&c) {
            return Err("account_owner_required".into());
        }
        Ok(c)
    }

    pub(crate) async fn start_page(&self, req: Request) -> Response {
        let path = req.uri().path().to_string();
        let Some((_, data)) = self.pending_page(&path) else {
            return StatusCode::GONE.into_response();
        };
        let Ok(c) = self.pending_target(&path, &data) else {
            return StatusCode::GONE.into_response();
        };
        let (user, browser) = if self.shared() {
            match self.browser_user(req.headers()) {
                Ok(v) => v,
                Err(status) => return status.into_response(),
            }
        } else {
            (self.clone(), String::new())
        };
        if user.actor.as_ref().map_or("local", |a| a.subject.as_str()) != data["owner"]
            || !user.can_refresh(&c)
        {
            return StatusCode::FORBIDDEN.into_response();
        }
        let csrf = key(&format!("{}:{browser}", data["nonce"]));
        if req.method() == "GET" {
            let field = |k: &str| crate::web::escape(data[k].as_str().unwrap_or(""));
            let Ok(Some(grant)) = self.flow_credentials(&c).map(|p| p.grant) else {
                return StatusCode::GONE.into_response();
            };
            let Ok(endpoint) = url::Url::parse(&grant.authorize) else {
                return StatusCode::GONE.into_response();
            };
            let mut response = crate::web::page(format!(
                "<h1>Connect {}</h1><p>Provider {}</p><p>Account owner {}</p><p>Requested scopes {}</p><form method=post><input type=hidden name=csrf value=\"{csrf}\"><button>Continue to provider</button></form>",
                field("address"),
                field("issuer"),
                field("owner"),
                field("scope")
            ));
            // Chrome checks form-action against the provider redirect too.
            let origin = endpoint.origin().ascii_serialization();
            let csp = format!(
                "default-src 'none'; style-src 'unsafe-inline'; form-action 'self' {origin}; frame-ancestors 'none'; base-uri 'none'"
            );
            if let Ok(value) = csp.parse() {
                response
                    .headers_mut()
                    .insert("content-security-policy", value);
            }
            return response;
        }
        if req.method() != "POST" {
            return StatusCode::METHOD_NOT_ALLOWED.into_response();
        }
        let Ok(body) = axum::body::to_bytes(req.into_body(), 4096).await else {
            return StatusCode::BAD_REQUEST.into_response();
        };
        if !url::form_urlencoded::parse(&body).any(|(k, v)| k == "csrf" && v == csrf) {
            return StatusCode::FORBIDDEN.into_response();
        }
        let lock = self.gateway.auth.lock(&c.address);
        let _guard = lock.lock().await;
        if self.pending_target(&path, &data).is_err() || !self.claim_page(&path) {
            return StatusCode::GONE.into_response();
        }
        let Ok(p) = self.flow_credentials(&c) else {
            return StatusCode::GONE.into_response();
        };
        let Some(g) = p.grant else {
            return StatusCode::GONE.into_response();
        };
        let Ok(client) = client(&g, &self.config) else {
            return StatusCode::BAD_REQUEST.into_response();
        };
        let (challenge, verifier) = PkceCodeChallenge::new_random_sha256();
        let nonce = hex::encode(rand::random::<[u8; 32]>());
        let mut record = data;
        record["browser"] = json!(key(&nonce));
        record["reviewer"] = json!(user.scope_id());
        record["proof"] = json!(verifier.secret());
        let Ok(state) = self.handle("oauth/return", record, 600000) else {
            return StatusCode::SERVICE_UNAVAILABLE.into_response();
        };
        let digest = key(&format!("/oauth/return/{state}"));
        if self
            .db
            .lock()
            .execute(
                "UPDATE oauth_handoffs SET digest=?,expires=? WHERE address=? AND digest=?",
                params![digest, time() + 600000, c.address, key(&path)],
            )
            .ok()
            != Some(1)
        {
            return StatusCode::GONE.into_response();
        }
        let mut auth = client
            .authorize_url(|| CsrfToken::new(state))
            .set_pkce_challenge(challenge);
        if let Some(scope) = &g.scope {
            auth = auth.add_scope(Scope::new(
                scope
                    .split_whitespace()
                    .collect::<Vec<_>>()
                    .join(g.setting("scopeSeparator").unwrap_or(" ")),
            ))
        }
        if let Some(resource) = &g.resource {
            auth = auth.add_extra_param("resource", resource)
        }
        let (url, _) = auth.url();
        let mut response = Redirect::to(url.as_str()).into_response();
        let cookie = format!(
            "__Host-link_oauth_{}={nonce}; Path=/; Secure; HttpOnly; SameSite=Lax; Max-Age=600",
            &digest[..16]
        );
        response
            .headers_mut()
            .insert("set-cookie", cookie.parse().unwrap());
        response
            .headers_mut()
            .insert("cache-control", "no-store".parse().unwrap());
        response
            .headers_mut()
            .insert("referrer-policy", "no-referrer".parse().unwrap());
        self.gateway.auth.changed();
        response
    }

    pub(crate) async fn remote_callback(
        &self,
        callback: &str,
        h: &HeaderMap,
        q: &[(String, String)],
    ) -> Result<()> {
        let state = single(q, "state")
            .filter(|s| s.len() == 64)
            .ok_or("invalid_state")?;
        let path = format!("/oauth/return/{state}");
        let (_, record) = self.pending_page(&path).ok_or("invalid_state")?;
        let name = format!("__Host-link_oauth_{}=", &key(&path)[..16]);
        let cookie = h
            .get("cookie")
            .and_then(|v| v.to_str().ok())
            .and_then(|s| s.split(';').find_map(|k| k.trim().strip_prefix(&name)))
            .ok_or("missing_browser")?;
        if key(cookie) != record["browser"] || record["redirect"] != callback {
            return Err("invalid_callback".into());
        }
        let address = record["address"].as_str().ok_or("invalid_address")?;
        let lock = self.gateway.auth.lock(address);
        let _guard = lock.lock().await;
        let mut c = self.pending_target(&path, &record)?;
        let operator =
            self.request_owner(record["reviewer"].as_str().ok_or("invalid_reviewer")?)?;
        if !operator.can_refresh(&c) {
            return Err("invalid_reviewer".into());
        }
        let p = operator.flow_credentials(&c)?;
        let g = p.grant.as_ref().ok_or("oauth_required")?;
        if !matches(g, &self.config)
            || g.redirect != callback
            || g.issuer != record["issuer"]
            || json!(g.resource) != record["resource"]
        {
            return Err("binding_changed".into());
        }
        if (g.options.get("requireIssuer") == Some(&json!(true)) || q.iter().any(|p| p.0 == "iss"))
            && single(q, "iss") != Some(&g.issuer)
        {
            return Err("wrong_issuer".into());
        }
        if !self.claim_page(&path) {
            return Err("already_used".into());
        }
        self.cancel_handoff_silent(&c)?;
        let id = self.gateway.auth.start(address);
        c.receipt["lastAttemptAt"] = stamp();
        let Some(code) =
            single(q, "code").filter(|s| !s.is_empty() && !q.iter().any(|x| x.0 == "error"))
        else {
            return operator.finish(&mut c, &id, Err("sign_in_declined".into()));
        };
        let verifier = record["proof"].as_str().ok_or("invalid_verifier")?;
        match operator.exchange(g, Some((code, verifier))).await {
            Ok(token) if operator.revalidate().is_ok() => {
                operator.save_grant(&mut c, &id, p, token, "browser")
            }
            _ => operator.finish(&mut c, &id, Err("sign_in_failed".into())),
        }
    }
    fn cancel_handoff_silent(&self, c: &Connection) -> Result<()> {
        self.db
            .lock()
            .execute(
                "DELETE FROM oauth_handoffs WHERE address=? AND generation=?",
                params![c.address, c.generation],
            )
            .map_err(err)?;
        Ok(())
    }
}

impl LinkEngine {
    pub(crate) fn add_consent(&self, c: &Connection, value: &mut Value) -> Result<()> {
        if self.config.public_origin.is_some()
            && self.can_refresh(c)
            && c.method.as_deref() == Some("oauth")
        {
            let live = self.latest(&c.address)?;
            let account = self.employee_connection(&live, true)?.unwrap_or(live);
            let mut link = self.sign_in_link(&account)?;
            link["address"] = json!(c.address);
            for key in ["authUrl", "pendingUntil", "state", "address", "next"] {
                value[key] = link[key].clone()
            }
        }
        Ok(())
    }
    pub(crate) fn consent_hint(&self, payload: &Value) -> Option<Value> {
        let v = &payload["execution"]["value"]["value"];
        let target = if v["authUrl"].is_string() {
            v
        } else {
            &v["data"]
        };
        let url = target["authUrl"].as_str()?;
        let path = url.strip_prefix(&self.external_base().ok()?)?;
        if !path.starts_with("/oauth/start/") {
            return None;
        }
        let (_, data) = self.pending_page(path)?;
        if data["requester"] != self.scope_id() {
            return None;
        }
        let c = self.pending_target(path, &data).ok()?;
        Some(
            json!({"url":url,"address":self.public_address(&c).ok()?,"mode":"url","message":"Open Link to review and authorize this account. Check status before retrying."}),
        )
    }
    pub(crate) fn consent_status(&self, address: &str) -> Result<Value> {
        let c = self.latest(address)?;
        if !self.can_refresh(&c) {
            return Err("Forbidden".into());
        }
        Ok(self.refresh_status(&c))
    }
}
