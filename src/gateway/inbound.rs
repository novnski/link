//! Opt-in MCP protected resource. The issuer is operator-configured and never
//! derived from a request, a bearer token, or an upstream provider.
use super::*;
use crate::{config::Config, workspace::Actor};
use axum::{
    Json,
    http::StatusCode,
    response::{IntoResponse, Response},
};
use std::{
    fs,
    path::{Path, PathBuf},
    time::Duration,
};

const PREFIX: &str = "/.well-known/oauth-protected-resource";
const SCOPE: &str = "mcp:access";

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Binding {
    client: String,
    subject: String,
    path: String,
    credential: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Settings {
    issuer: String,
    endpoint: String,
    client_id: String,
    secret: String,
    ca_file: Option<PathBuf>,
    grants: Vec<Binding>,
}

pub(crate) struct Server {
    settings: Settings,
    client: reqwest::Client,
    base: String,
    capacity: tokio::sync::Semaphore,
}

pub(crate) fn private_file(path: &Path) -> Result<Vec<u8>> {
    let fail = "Expected an owner-only identity configuration file";
    let metadata = path.symlink_metadata().map_err(|_| fail)?;
    if !metadata.is_file() || metadata.len() > 256 * 1024 {
        return Err(fail.into());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if metadata.uid() != unsafe { libc::geteuid() } || metadata.mode() & 0o077 != 0 {
            return Err(fail.into());
        }
    }
    fs::read(path).map_err(|_| fail.into())
}

fn https(url: &str) -> bool {
    url::Url::parse(url).is_ok_and(|u| {
        u.scheme() == "https"
            && u.host().is_some()
            && u.username().is_empty()
            && u.password().is_none()
            && u.query().is_none()
            && u.fragment().is_none()
    })
}

pub(crate) fn load(c: &Config) -> Result<Option<Server>> {
    let Some(path) = std::env::var_os("LINK_INBOUND_OAUTH_FILE") else {
        return Ok(None);
    };
    let fail = "Invalid inbound OAuth configuration";
    let base = c
        .public_origin
        .as_ref()
        .ok_or("Inbound OAuth requires LINK_PUBLIC_URL")?
        .base
        .clone();
    let settings: Settings =
        serde_json::from_slice(&private_file(Path::new(&path))?).map_err(|_| fail)?;
    if !https(&settings.issuer)
        || !https(&settings.endpoint)
        || settings.client_id.is_empty()
        || settings.client_id.contains(':')
        || settings.secret.len() < 24
        || settings.grants.is_empty()
    {
        return Err(fail.into());
    }
    let mut unique = std::collections::HashSet::new();
    for b in &settings.grants {
        if b.client.is_empty()
            || b.subject.is_empty()
            || !b.credential.starts_with("oauth_")
            || (b.path != "/mcp"
                && !b
                    .path
                    .strip_prefix("/mcp/")
                    .is_some_and(crate::ids::validate_slug))
            || !unique.insert((&b.client, &b.subject, &b.path))
        {
            return Err(fail.into());
        }
    }
    let mut builder = reqwest::Client::builder()
        .https_only(true)
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(4));
    if let Some(root) = &settings.ca_file {
        builder = builder.add_root_certificate(
            reqwest::Certificate::from_pem(&fs::read(root).map_err(|_| fail)?).map_err(|_| fail)?,
        );
    }
    let client = builder.build().map_err(|_| fail)?;
    Ok(Some(Server {
        settings,
        base,
        client,
        capacity: tokio::sync::Semaphore::new(16),
    }))
}

impl Server {
    pub(super) fn protected(&self, path: &str) -> bool {
        self.settings.grants.iter().any(|b| b.path == path)
    }
    pub(super) fn metadata(&self, path: &str) -> Option<Response> {
        let suffix = path.strip_prefix(PREFIX)?;
        let resource = if suffix.is_empty() { "/mcp" } else { suffix };
        if !self.protected(resource) {
            return Some(StatusCode::NOT_FOUND.into_response());
        }
        Some(
            Json(json!({"resource":format!("{}{resource}",self.base),
            "authorization_servers":[self.settings.issuer],"scopes_supported":[SCOPE],
            "bearer_methods_supported":["header"]}))
            .into_response(),
        )
    }
    pub(super) fn challenge(&self, path: &str, invalid: bool) -> Response {
        let mut challenge = format!(
            "Bearer resource_metadata=\"{}{PREFIX}{path}\", scope=\"{SCOPE}\"",
            self.base
        );
        if invalid {
            challenge.push_str(", error=\"invalid_token\"")
        }
        (
            StatusCode::UNAUTHORIZED,
            [
                ("www-authenticate", challenge),
                ("cache-control", "no-store".into()),
            ],
        )
            .into_response()
    }
    async fn introspect(&self, bearer: &str) -> Option<Value> {
        let _slot = self.capacity.try_acquire().ok()?;
        let cfg = &self.settings;
        let mut res = self
            .client
            .post(&cfg.endpoint)
            .basic_auth(&cfg.client_id, Some(&cfg.secret))
            .header("accept", "application/json")
            .form(&[("token", bearer), ("token_type_hint", "access_token")])
            .send()
            .await
            .ok()?;
        if res.status() != StatusCode::OK {
            return None;
        }
        let mut data = Vec::new();
        while let Some(chunk) = res.chunk().await.ok()? {
            if data.len() + chunk.len() > 32768 {
                return None;
            }
            data.extend_from_slice(&chunk);
        }
        serde_json::from_slice(&data).ok()
    }
    pub(super) async fn authorize(
        &self,
        engine: &LinkEngine,
        path: &str,
        raw: &[u8],
    ) -> Option<Actor> {
        if raw.is_empty() || raw.len() > 8192 || !raw.iter().all(|b| b.is_ascii_graphic()) {
            return None;
        }
        let v = self.introspect(std::str::from_utf8(raw).ok()?).await?;
        let now = chrono::Utc::now().timestamp();
        let resource = format!("{}{path}", self.base);
        if v["active"] != true
            || v["iss"] != self.settings.issuer
            || (v["aud"] != resource && v["aud"] != json!([resource]))
            || v["iat"].as_i64()? > now
            || v["exp"].as_i64()? <= now
            || (v.get("nbf").is_some() && v["nbf"].as_i64()? > now)
            || !v["token_type"].as_str()?.eq_ignore_ascii_case("bearer")
            || v.get("token_use")
                .is_some_and(|kind| kind != "access" && kind != "access_token")
            || v.get("cnf").is_some()
            || !v["scope"]
                .as_str()?
                .split_ascii_whitespace()
                .any(|s| s == SCOPE)
        {
            return None;
        }
        let grant = self
            .settings
            .grants
            .iter()
            .find(|g| g.path == path && v["client_id"] == g.client && v["sub"] == g.subject)?;
        let db = engine.db.lock();
        let actor = crate::workspace::actor(&db, &grant.credential).ok()?;
        if path != "/mcp" && path.strip_prefix("/mcp/") != Some(&actor.profile) {
            return None;
        }
        db.execute("UPDATE workspace_devices SET last_used=?1 WHERE credential=?2 AND (last_used IS NULL OR last_used<>?1)",rusqlite::params![now,grant.credential]).ok()?;
        Some(actor)
    }
}
