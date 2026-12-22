//! Only the running gateway handles browser callbacks and credential rotation.
use super::*;
pub(crate) mod remote;
use chrono::{DateTime, SecondsFormat, Utc};
use oauth2::{
    AuthType, AuthUrl, ClientId, CsrfToken, EndpointNotSet, EndpointSet, PkceCodeChallenge,
    PkceCodeVerifier, RedirectUrl, Scope, TokenResponse, TokenUrl,
    basic::{BasicClient, BasicTokenResponse, BasicTokenType},
};
use std::{collections::HashMap, process::Stdio, sync::Mutex, time::Duration};
use tokio::sync::{Mutex as AsyncMutex, oneshot, watch};
use url::Url;

type OAuth = BasicClient<EndpointSet, EndpointNotSet, EndpointNotSet, EndpointNotSet, EndpointSet>;
type Lock = Arc<AsyncMutex<()>>;
const LOGIN_SECONDS: u64 = 900;

struct Flow {
    id: String,
    phase: &'static str,
    until: i64,
    challenge: Option<(String, PkceCodeVerifier)>,
    stop: Option<oneshot::Sender<()>>,
}
pub struct Auth {
    flows: Mutex<HashMap<String, Flow>>,
    locks: Mutex<HashMap<String, Lock>>,
    pub revision: watch::Sender<String>,
}
impl Default for Auth {
    fn default() -> Self {
        Self {
            flows: Mutex::default(),
            locks: Mutex::default(),
            revision: watch::channel(crate::ids::new_call_id()).0,
        }
    }
}
impl Auth {
    pub fn changed(&self) {
        self.revision.send_replace(crate::ids::new_call_id());
    }
    pub(crate) fn forget(&self, address: &str) {
        if let Some(mut flow) = self.flows.lock().unwrap().remove(address)
            && let Some(stop) = flow.stop.take()
        {
            let _ = stop.send(());
        }
    }
    pub(crate) fn lock(&self, address: &str) -> Lock {
        self.locks
            .lock()
            .unwrap()
            .entry(address.into())
            .or_default()
            .clone()
    }
    fn running(&self, address: &str) -> bool {
        self.flows.lock().unwrap().contains_key(address)
    }
    fn start(&self, address: &str) -> String {
        let id = crate::ids::new_call_id();
        self.flows.lock().unwrap().insert(
            address.into(),
            Flow {
                id: id.clone(),
                phase: "refreshing",
                until: Utc::now().timestamp_millis() + LOGIN_SECONDS as i64 * 1000,
                challenge: None,
                stop: None,
            },
        );
        self.changed();
        id
    }
}
fn stamp() -> Value {
    json!(Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true))
}
fn iso(time: Option<i64>) -> Value {
    json!(
        time.and_then(DateTime::from_timestamp_millis)
            .map(|t| t.to_rfc3339_opts(SecondsFormat::Millis, true))
    )
}
pub fn validate(g: &Grant) -> Result<()> {
    validate_for(g, None)
}
pub(crate) fn validate_for(g: &Grant, config: Option<&crate::config::Config>) -> Result<()> {
    let issuer = Url::parse(&g.issuer).map_err(|_| "invalid_issuer")?;
    let exceptions = std::env::var("LINK_OAUTH_ENDPOINTS")
        .ok()
        .and_then(|s| serde_json::from_str::<HashMap<String, Vec<String>>>(&s).ok())
        .unwrap_or_default();
    for target in [&g.authorize, &g.token, &g.issuer] {
        let endpoint = Url::parse(target).map_err(|_| "invalid_endpoint")?;
        if !access::safe_endpoint(&endpoint)
            || (endpoint.origin() != issuer.origin()
                && !(issuer.scheme() == "https"
                    && endpoint.scheme() == "https"
                    && exceptions
                        .get(&g.issuer)
                        .is_some_and(|list| list.contains(target))))
            || endpoint.fragment().is_some()
        {
            return Err("invalid_provider".into());
        }
    }
    if config.is_some_and(|c| remote::matches(g, c)) {
        return Ok(());
    }
    let redirect = Url::parse(&g.redirect).map_err(|_| "invalid_redirect")?;
    if redirect.scheme() != "http"
        || !matches!(
            redirect.host_str(),
            Some("localhost" | "127.0.0.1" | "[::1]")
        )
        || redirect.port().is_none()
        || redirect.path() != "/api/oauth/callback"
        || redirect.query().is_some()
        || redirect.fragment().is_some()
        || !redirect.username().is_empty()
        || redirect.password().is_some()
    {
        return Err("invalid_redirect".into());
    }
    Ok(())
}
fn client(g: &Grant, c: &crate::config::Config) -> Result<OAuth> {
    validate_for(g, Some(c))?;
    Ok(BasicClient::new(ClientId::new(g.client.clone()))
        .set_auth_uri(AuthUrl::new(g.authorize.clone()).map_err(err)?)
        .set_token_uri(TokenUrl::new(g.token.clone()).map_err(err)?)
        .set_auth_type(AuthType::RequestBody)
        .set_redirect_uri(RedirectUrl::new(g.redirect.clone()).map_err(err)?))
}
fn destination(url: &str) -> Result<tokio::process::Command> {
    let target = Url::parse(url).map_err(|_| "invalid_provider")?;
    if !access::safe_endpoint(&target) {
        return Err("invalid_provider".into());
    }
    #[cfg(target_os = "macos")]
    let mut cmd = tokio::process::Command::new("/usr/bin/open");
    #[cfg(target_os = "windows")]
    let mut cmd = {
        let mut command = tokio::process::Command::new("rundll32.exe");
        command.arg("url.dll,FileProtocolHandler");
        command
    };
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    let mut cmd = tokio::process::Command::new("xdg-open");
    cmd.arg(url)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    Ok(cmd)
}
pub async fn open_url(url: &str) -> Result<()> {
    let mut cmd = destination(url)?;
    if let Some(exe) = std::env::var_os("LINK_BROWSER") {
        if !std::path::Path::new(&exe).is_absolute() {
            return Err("invalid_browser".into());
        }
        cmd = tokio::process::Command::new(exe);
        cmd.arg(url)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .kill_on_drop(true);
    }
    cmd.env_remove("LINK_GATEWAY_TOKEN")
        .env_remove("LINK_GATEWAY_TOKEN_FILE")
        .env_remove("LINK_ENCRYPTION_KEY")
        .env_remove("LINK_SERVER_TOKEN");
    let status = tokio::time::timeout(Duration::from_secs(8), cmd.status())
        .await
        .map_err(|_| "browser_timeout")?
        .map_err(|_| "browser_unavailable")?;
    if !status.success() {
        return Err("browser_unavailable".into());
    }
    Ok(())
}

impl LinkEngine {
    pub(super) fn latest(&self, address: &str) -> Result<Connection> {
        if address.starts_with("member:") {
            return self.employee_state(address);
        }
        self.selected(&json!({"address":address}))
    }
    pub fn refresh_status(&self, c: &Connection) -> Value {
        match self.employee_connection(c, false) {
            Ok(Some(personal)) => {
                let mut status = self.provider_status(&personal);
                status["address"] = json!(c.address);
                status
            }
            Ok(None) => self.provider_status(c),
            Err(_) => {
                json!({"address":c.address,"method":"oauth","state":"sign_in_required","canRefresh":self.can_refresh(c),"canRefreshSilently":false})
            }
        }
    }
    fn provider_status(&self, c: &Connection) -> Value {
        let remote = self.remote_pending(c);
        let flows = self.gateway.auth.flows.lock().unwrap();
        let flow = flows.get(&c.address);
        let status = if remote.is_some() {
            "waiting_for_browser"
        } else if let Some(f) = flow {
            f.phase
        } else if c.method.is_none() {
            "unavailable"
        } else if c.reauth {
            "sign_in_required"
        } else if c.receipt["lastFailure"].is_string() {
            "failed"
        } else if c
            .expires_at
            .is_some_and(|v| v <= Utc::now().timestamp_millis())
        {
            "expired"
        } else if c.receipt["lastRefreshedAt"].is_string()
            || c.receipt["lastVerifiedAt"].is_string()
        {
            "connected"
        } else {
            "available"
        };
        json!({"address":c.address,"method":c.method,"canRefresh":c.method.is_some(),
      "canRefreshSilently":c.renewable&&!c.reauth,"state":status,"expiresAt":iso(c.expires_at),
      "pendingUntil":iso(remote.or_else(||flow.map(|f|f.until))),"lastRefreshedAt":c.receipt["lastRefreshedAt"],
      "lastVerifiedAt":c.receipt["lastVerifiedAt"],"lastMethod":c.receipt["lastMethod"],
      "lastAttemptAt":c.receipt["lastAttemptAt"],"lastFailure":if remote.is_some() || flow.is_some(){Value::Null}else{c.receipt["lastFailure"].clone()}})
    }
    fn finish(
        &self,
        c: &mut Connection,
        id: &str,
        outcome: Result<(&str, Option<&PrivateConnection>)>,
    ) -> Result<()> {
        {
            let mut flows = self.gateway.auth.flows.lock().unwrap();
            if flows.get(&c.address).is_none_or(|v| v.id != id) {
                return Err("sign_in_ended".into());
            }
            flows.remove(&c.address);
        }
        let private = match &outcome {
            Ok((method, p)) => {
                c.receipt["lastFailure"] = Value::Null;
                c.receipt["lastMethod"] = json!(method);
                c.receipt[if *method == "verified" {
                    "lastVerifiedAt"
                } else {
                    "lastRefreshedAt"
                }] = stamp();
                c.reauth = false;
                *p
            }
            Err(code) => {
                if code == "sign_in_required" {
                    c.reauth = true;
                }
                c.receipt["lastFailure"] = json!(code);
                None
            }
        };
        self.record(
            "provider.renew",
            match &outcome {
                Ok(_) => "completed",
                Err(code) if code == "cancelled" => "cancelled",
                _ => "failed",
            },
            None,
            None,
            None,
        )?;
        let saved = self.update_saved(c, private);
        self.gateway.auth.changed();
        saved?;
        outcome.map(|_| ())
    }
    fn save_grant(
        &self,
        c: &mut Connection,
        id: &str,
        mut p: PrivateConnection,
        response: BasicTokenResponse,
        flow: &str,
    ) -> Result<()> {
        if !matches!(response.token_type(), BasicTokenType::Bearer)
            || response.access_token().secret().is_empty()
            || response.expires_in() == Some(Duration::ZERO)
        {
            return self.finish(c, id, Err("invalid_token_response".into()));
        }
        c.expires_at = response
            .expires_in()
            .and_then(|ttl| i64::try_from(ttl.as_millis()).ok())
            .and_then(|ms| Utc::now().timestamp_millis().checked_add(ms));
        p.values
            .insert("token".into(), response.access_token().secret().to_owned());
        if let Some(g) = p.grant.as_mut() {
            if response.refresh_token().is_some() || flow == "browser" {
                g.refresh = response.refresh_token().map(|s| s.secret().to_owned());
            }
            c.renewable = g.refresh.is_some();
        }
        self.finish(c, id, Ok((flow, Some(&p))))
    }
    async fn silent(&self, g: &Grant) -> Result<BasicTokenResponse> {
        self.exchange(g, None).await
    }
    fn flow_credentials(&self, c: &Connection) -> Result<PrivateConnection> {
        let mut private = self.secret_for(c)?;
        if private.grant.is_none()
            && c.method.as_deref() == Some("oauth")
            && let Some(metadata) = private.config.get("oauth")
        {
            let grant: Grant =
                serde_json::from_value(metadata.clone()).map_err(|_| "invalid_public_client")?;
            validate_for(&grant, Some(&self.config))?;
            if grant.resource.as_deref() != private.config["endpoint"].as_str() {
                return Err("invalid_resource_binding".into());
            }
            private.grant = Some(grant);
        }
        Ok(private)
    }

    async fn start_refresh(&self, c: &mut Connection, mode: &str) -> Result<()> {
        let p = self.flow_credentials(c)?;
        if p.grant.is_none() && p.helper.is_none() {
            return Err("provider_does_not_offer_refresh".into());
        }
        if mode == "silent" && (!c.renewable || c.reauth) {
            return Err("sign_in_required".into());
        }
        let id = self.gateway.auth.start(&c.address);
        c.receipt["lastAttemptAt"] = stamp();
        if let Some(g) = &p.grant {
            if mode != "browser" && !c.reauth {
                match self.silent(g).await {
                    Ok(response) => return self.save_grant(c, &id, p, response, "refresh_token"),
                    Err(code) if code == "sign_in_required" && mode == "auto" => {
                        c.reauth = true;
                    }
                    Err(code) => return self.finish(c, &id, Err(code)),
                }
            }
            if Url::parse(&g.redirect).ok().and_then(|u| u.port()) != Some(self.config.port) {
                return self.finish(c, &id, Err("callback_port_mismatch".into()));
            }
            let oauth = match client(g, &self.config) {
                Ok(v) => v,
                Err(_) => return self.finish(c, &id, Err("invalid_provider".into())),
            };
            let (challenge, verifier) = PkceCodeChallenge::new_random_sha256();
            let mut request = oauth
                .authorize_url(CsrfToken::new_random)
                .set_pkce_challenge(challenge);
            if let Some(scopes) = &g.scope {
                let value = scopes
                    .split_whitespace()
                    .collect::<Vec<_>>()
                    .join(g.setting("scopeSeparator").unwrap_or(" "));
                request = request.add_scope(Scope::new(value));
            }
            if let Some(resource) = &g.resource {
                request = request.add_extra_param("resource", resource);
            }
            let (url, state) = request.url();
            {
                let mut flows = self.gateway.auth.flows.lock().unwrap();
                let f = flows.get_mut(&c.address).ok_or("sign_in_ended")?;
                f.phase = "waiting_for_browser";
                f.challenge = Some((state.secret().clone(), verifier));
            }
            self.gateway.auth.changed();
            if let Err(e) = open_url(url.as_str()).await {
                return self.finish(c, &id, Err(e));
            }
            let engine = self.clone();
            let mut target = c.clone();
            tokio::spawn(async move {
                tokio::time::sleep(Duration::from_secs(LOGIN_SECONDS)).await;
                if engine
                    .gateway
                    .auth
                    .flows
                    .lock()
                    .unwrap()
                    .get(&target.address)
                    .is_some_and(|f| f.id == id && f.phase == "waiting_for_browser")
                {
                    let _ = engine.finish(&mut target, &id, Err("timed_out".into()));
                }
            });
            return Ok(());
        }
        if self.config.public_origin.is_some() {
            return self.finish(c, &id, Err("local_helper_unavailable".into()));
        }
        let h = p.helper.ok_or("helper_missing")?;
        self.gateway.sessions.invalidate(&c.address);

        let (tx, rx) = oneshot::channel();
        {
            let mut flows = self.gateway.auth.flows.lock().unwrap();
            let f = flows.get_mut(&c.address).ok_or("sign_in_ended")?;
            f.phase = "waiting_for_browser";
            f.stop = Some(tx);
        }
        self.gateway.auth.changed();
        let engine = self.clone();
        let mut target = c.clone();
        tokio::spawn(async move {
            let result = tokio::select! {
              _=rx=>return,
              exit=tokio::time::timeout(Duration::from_secs(LOGIN_SECONDS),CommandBuilder::run(&h))=>match exit{
                 Ok(Ok(true))=>Ok((if h.verified_only{"verified"}else{"helper"},None)),
                 Err(_)=>Err("timed_out".into()),
                 _=>Err("sign_in_failed".into())
              }
            };
            let _ = engine.finish(&mut target, &id, result);
        });
        Ok(())
    }
    pub async fn auth_action(&self, action: &str, input: &Value) -> Result<Value> {
        if input.as_object().is_none_or(|obj| {
            obj.keys().any(|k| {
                !matches!(
                    k.as_str(),
                    "address" | "integration" | "owner" | "name" | "mode"
                )
            })
        }) {
            return Err("unexpected_field".into());
        }
        let selected = self.selected(input)?;
        if !self.can_refresh(&selected) {
            return Err("account_owner_required".into());
        }
        let mut result =
            if let Some(personal) = self.employee_connection(&selected, action == "refresh")? {
                self.auth_selected(action, input, personal).await?
            } else {
                return self.auth_selected(action, input, selected).await;
            };
        result["address"] = json!(selected.address);
        Ok(result)
    }
    async fn auth_selected(
        &self,
        action: &str,
        input: &Value,
        selected: Connection,
    ) -> Result<Value> {
        let key = self.gateway.auth.lock(&selected.address);
        let guard = key.lock().await;
        let mut c = self.latest(&selected.address)?;
        if action == "cancel" {
            if self.cancel_handoff(&c)? {
                return Ok(self.refresh_status(&c));
            }
            let id = {
                let mut flows = self.gateway.auth.flows.lock().unwrap();
                let f = flows.get_mut(&c.address).ok_or("nothing_pending")?;
                if f.phase != "waiting_for_browser" {
                    return Err("exchange_in_progress".into());
                }
                if let Some(stop) = f.stop.take() {
                    let _ = stop.send(());
                }
                f.id.clone()
            };
            let _ = self.finish(&mut c, &id, Err("cancelled".into()));
        } else if action == "refresh" {
            let mode = input
                .get("mode")
                .map(|m| m.as_str().unwrap_or(""))
                .unwrap_or("auto");
            if self.config.public_origin.is_some() && c.method.as_deref() == Some("oauth") {
                if matches!(mode, "browser" | "link")
                    || mode == "auto" && (c.reauth || !c.renewable)
                {
                    return self.sign_in_link(&c);
                }
                if mode == "auto" && c.generation == selected.generation {
                    return match self.start_refresh(&mut c, "silent").await {
                        Ok(()) => Ok(self.refresh_status(&c)),
                        Err(reason) if reason == "sign_in_required" => {
                            self.sign_in_link(&self.latest(&selected.address)?)
                        }
                        Err(reason) => Err(reason),
                    };
                }
            }
            if !matches!(mode, "silent" | "browser" | "auto") {
                return Err("invalid_mode".into());
            }
            if c.generation == selected.generation && !self.gateway.auth.running(&c.address) {
                self.start_refresh(&mut c, mode).await?;
            }
        } else {
            return Err("unknown_action".into());
        }
        drop(guard);
        Ok(self.refresh_status(&self.latest(&c.address)?))
    }
    pub(crate) async fn ensure_token(&self, c: &Connection) -> Result<Connection> {
        if c.method.as_deref() != Some("oauth") {
            return Ok(c.clone());
        }
        if c.reauth {
            return Err("oauth_reauth_required".into());
        }
        if c.expires_at
            .is_some_and(|v| v <= Utc::now().timestamp_millis() + 60_000)
        {
            let guard = self.gateway.auth.lock(&c.address);
            let _g = guard.lock().await;
            let mut latest = self.latest(&c.address)?;
            if latest.reauth || self.gateway.auth.running(&c.address) {
                return Err("oauth_reauth_required".into());
            }
            if latest.generation == c.generation {
                self.start_refresh(&mut latest, "silent")
                    .await
                    .map_err(|e| {
                        if e == "sign_in_required" {
                            "oauth_reauth_required".into()
                        } else {
                            e
                        }
                    })?;
            }
            return Ok(latest);
        }
        Ok(c.clone())
    }
    pub async fn oauth_callback(&self, host: &str, q: &[(String, String)]) -> Result<()> {
        let single = |k: &str| {
            let mut v = q.iter().filter(|p| p.0 == k).map(|p| p.1.as_str());
            let first = v.next()?;
            v.next().is_none().then_some(first)
        };
        use subtle::ConstantTimeEq;
        let state = single("state").ok_or("invalid_callback")?;
        let matches_state =
            |expected: &str| bool::from(expected.as_bytes().ct_eq(state.as_bytes()));
        let address = {
            let flows = self.gateway.auth.flows.lock().unwrap();
            flows
                .iter()
                .find(|(_, f)| {
                    f.challenge.as_ref().is_some_and(|p| matches_state(&p.0))
                        && f.until > Utc::now().timestamp_millis()
                })
                .map(|(k, _)| k.clone())
                .ok_or("invalid_callback")?
        };
        let lock = self.gateway.auth.lock(&address);
        let _guard = lock.lock().await;
        let mut c = self.latest(&address)?;
        let p = self.flow_credentials(&c)?;
        let g = p.grant.as_ref().ok_or("unsupported")?;
        if g.redirect != format!("http://{host}/api/oauth/callback") {
            return Err("invalid_callback".into());
        }
        let (id, verifier) = {
            let mut flows = self.gateway.auth.flows.lock().unwrap();
            let f = flows.get_mut(&address).ok_or("invalid_callback")?;
            if f.challenge.as_ref().is_none_or(|v| !matches_state(&v.0)) {
                return Err("invalid_callback".into());
            }
            f.phase = "exchanging";
            (
                f.id.clone(),
                f.challenge.take().ok_or("invalid_callback")?.1,
            )
        };
        self.gateway.auth.changed();
        c.receipt["lastAttemptAt"] = stamp();
        let Some(code) =
            single("code").filter(|code| !code.is_empty() && !q.iter().any(|p| p.0 == "error"))
        else {
            return self.finish(&mut c, &id, Err("sign_in_declined".into()));
        };
        if (g.options.get("requireIssuer") == Some(&json!(true)) || q.iter().any(|p| p.0 == "iss"))
            && single("iss") != Some(g.issuer.as_str())
        {
            return self.finish(&mut c, &id, Err("wrong_issuer".into()));
        }
        match self.exchange(g, Some((code, verifier.secret()))).await {
            Ok(response) => self.save_grant(&mut c, &id, p, response, "browser"),
            Err(_) => self.finish(&mut c, &id, Err("sign_in_failed".into())),
        }
    }
}
struct CommandBuilder;
impl CommandBuilder {
    async fn run(h: &Helper) -> std::io::Result<bool> {
        if h.terminal {
            #[cfg(unix)]
            return super::terminal::login(h).await;
            #[cfg(not(unix))]
            return Err(std::io::ErrorKind::Unsupported.into());
        }
        let mut cmd = tokio::process::Command::new(&h.program);
        sessions::child_env(&mut cmd);
        cmd.args(&h.args)
            .envs(&h.env)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        Ok(cmd.status().await?.success())
    }
}
