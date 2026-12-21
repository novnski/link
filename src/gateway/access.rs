use super::{Result, err};
use crate::{config::Config, engine::LinkEngine};
use axum::{
    extract::{Request, State},
    http::{HeaderMap, HeaderValue, StatusCode},
    middleware::Next,
    response::{IntoResponse, Response},
};
use std::{fs, io::Write, time::Duration};
use subtle::ConstantTimeEq;
use url::Url;

fn path(config: &Config) -> std::path::PathBuf {
    config.data_dir.join("gateway.token")
}

pub fn read_token(config: &Config) -> Result<Option<String>> {
    let direct = std::env::var_os("LINK_GATEWAY_TOKEN");
    let mount = std::env::var_os("LINK_GATEWAY_TOKEN_FILE");
    if direct.is_some() && mount.is_some() {
        return Err("Choose one gateway token source".into());
    }
    if let Some(value) = direct {
        return valid_token(value.into_string().map_err(|_| "Invalid gateway token")?).map(Some);
    }
    let mounted = mount.is_some();
    let file = mount
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| path(config));
    if !mounted
        && config
            .data_dir
            .join("gateway.external")
            .try_exists()
            .map_err(err)?
    {
        return Err("Missing injected server credential".into());
    }
    match fs::symlink_metadata(&file) {
        Ok(meta) => {
            if !meta.is_file() {
                return Err("Invalid gateway token file".into());
            }
            #[cfg(unix)]
            {
                use std::os::unix::fs::MetadataExt;
                if meta.mode() & 0o077 != 0 || meta.uid() != unsafe { libc::geteuid() } {
                    return Err("Gateway token must be private to the current user (0600)".into());
                }
            }
            if meta.len() > 4098 {
                return Err("Invalid gateway token file".into());
            }
            let token = fs::read_to_string(file).map_err(|_| "Cannot read gateway credential")?;
            valid_token(token.trim_end_matches(['\r', '\n']).to_owned()).map(Some)
        }
        Err(e) if !mounted && e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(err(e)),
    }
}

fn valid_token(token: String) -> Result<String> {
    if !(32..=4096).contains(&token.len()) || !token.bytes().all(|b| b.is_ascii_graphic()) {
        return Err("Invalid gateway token".into());
    }
    Ok(token)
}

pub fn install_token(config: &Config, token: &str) -> Result<()> {
    if let Some(current) = read_token(config)? {
        return if current == token {
            Ok(())
        } else {
            Err("Gateway already has a different credential".into())
        };
    }
    let mut open = fs::OpenOptions::new();
    open.create_new(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        open.mode(0o600);
    }
    let mut file = open.open(path(config)).map_err(err)?;
    file.write_all(token.as_bytes()).map_err(err)?;
    file.sync_all().map_err(err)
}
pub fn protect(config: &Config) -> Result<()> {
    config.ensure_dirs().map_err(err)?;
    if let Some(secret) = read_token(config)? {
        let injected = std::env::var_os("LINK_GATEWAY_TOKEN").is_some()
            || std::env::var_os("LINK_GATEWAY_TOKEN_FILE").is_some();
        if config.encryption_key_hex.as_deref() == Some(secret.as_str())
            || injected
                && std::env::var("LINK_SERVER_TOKEN").ok().as_deref() == Some(secret.as_str())
        {
            return Err("Use different secrets for control, clients and encryption".into());
        }
        if injected {
            let marker = config.data_dir.join("gateway.external");
            if !marker.try_exists().map_err(err)? {
                fs::OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .open(marker)
                    .map_err(err)?
                    .sync_all()
                    .map_err(err)?;
            }
        }
    } else {
        if config.public_origin.is_some() && config.db_path().exists() {
            return Err("Missing gateway credential for existing remote data".into());
        }
        install_token(config, &hex::encode(rand::random::<[u8; 32]>()))?;
    }
    Ok(())
}

/// Never forward a local credential to a remote --server, even across redirects.
pub async fn client(config: &Config, url: &str) -> Result<reqwest::Client> {
    if let Some(target) = &config.remote {
        if url != target.url {
            return Err("Refusing to forward device credentials to another gateway".into());
        }
        return Ok(target.client.clone());
    }
    let mut headers = HeaderMap::new();
    let local = Url::parse(url).ok().is_some_and(|u| {
        u.scheme() == "http"
            && matches!(u.host_str(), Some("127.0.0.1" | "localhost" | "[::1]"))
            && u.username().is_empty()
            && u.password().is_none()
    });
    let token = if local
        && let Some(rec) = crate::cli::daemon::read_service_record(config)
        && rec.url.trim_end_matches('/') == url.trim_end_matches('/')
    {
        if crate::cli::daemon::probe_record(&rec).await.is_some() {
            read_token(config)?
        } else {
            None
        }
    } else {
        std::env::var("LINK_SERVER_TOKEN").ok()
    };
    if let Some(key) = token {
        let mut v = HeaderValue::from_str(&format!("Bearer {key}"))
            .map_err(|_| "Invalid gateway credential")?;
        v.set_sensitive(true);
        headers.insert(reqwest::header::AUTHORIZATION, v);
    }
    let mut builder = reqwest::Client::builder()
        .timeout(Duration::from_secs(320))
        .redirect(reqwest::redirect::Policy::none())
        .default_headers(headers);
    if local {
        builder = builder.no_proxy();
    }
    builder.build().map_err(err)
}

pub async fn guard(State(engine): State<LinkEngine>, mut req: Request, next: Next) -> Response {
    // Health remains available while a consistent backup excludes writers.
    let _activity = if matches!(
        req.uri().path(),
        "/health"
            | "/api/service"
            | "/api/gateway/auth/status"
            | "/client/api/gateway/auth/status"
            | "/v1/skills/manifest"
    ) {
        None
    } else {
        let Ok(lock) = crate::backup::activity(&engine.config.data_dir) else {
            return StatusCode::SERVICE_UNAVAILABLE.into_response();
        };
        Some(lock)
    };
    let external = match &engine.config.public_origin {
        Some(public) => match public.external(&req, engine.config.port) {
            Ok(external) => external,
            Err(status) => return status.into_response(),
        },
        None => false,
    };
    let inbound = engine.gateway.inbound.as_ref().filter(|_| external);
    if req.method() == "GET"
        && let Some(response) = inbound.and_then(|s| s.metadata(req.uri().path()))
    {
        return response;
    }
    if external && req.uri().path().starts_with("/hooks/") {
        return crate::events::inbound(&engine, req).await;
    }
    if external && !super::origin::public_route(&req) {
        return StatusCode::NOT_FOUND.into_response();
    }
    if super::origin::browser_path(req.uri().path()) {
        return crate::web::serve(engine, req, external).await;
    }
    if external && req.uri().path() == "/health" {
        return axum::Json(serde_json::json!({"status":"ready"})).into_response();
    }
    let headers = req.headers();
    if !external && headers.contains_key("origin") {
        return StatusCode::FORBIDDEN.into_response();
    }
    let host = headers
        .get("host")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    let port = engine.config.port;
    if !external
        && engine.gateway.access.is_some()
        && matches!(
            engine.config.host.as_str(),
            "127.0.0.1" | "::1" | "localhost"
        )
        && ![
            format!("127.0.0.1:{port}"),
            format!("localhost:{port}"),
            format!("[::1]:{port}"),
        ]
        .iter()
        .any(|v| v == host)
    {
        return StatusCode::FORBIDDEN.into_response();
    }
    let public = req.method() == axum::http::Method::GET
        && matches!(
            req.uri().path(),
            "/health"
                | "/api/service"
                | "/api/oauth/callback"
                | "/api/oauth/connected"
                | "/api/oauth/failed"
        );
    let public = public
        || external
            && req.method() == "GET"
            && req.uri().path().starts_with("/api/oauth/callback/");
    let public =
        public || req.method() == "GET" && super::discovery::metadata_path(req.uri().path());
    let skill_request = crate::skill_catalog::path(req.uri().path());
    let known = req
        .headers()
        .get("x-link-skills-revision")
        .and_then(|v| v.to_str().ok())
        .map(str::to_string);
    let mut reader = engine.clone();
    let pairing = req.method() == axum::http::Method::POST && req.uri().path() == "/v1/pair";
    if !public
        && !pairing
        && let Some(key) = engine.gateway.access.as_ref()
    {
        if headers.get_all("authorization").iter().count() > 1 {
            return StatusCode::UNAUTHORIZED.into_response();
        }
        let raw = headers
            .get("authorization")
            .and_then(|v| v.as_bytes().strip_prefix(b"Bearer "))
            .unwrap_or_default();
        if raw.starts_with(b"device_") && !bool::from(raw.ct_eq(key.as_bytes())) {
            let Ok(actor) = engine.device(raw) else {
                return StatusCode::UNAUTHORIZED.into_response();
            };
            let p = req.uri().path();
            if !skill_request
                && !p.starts_with("/client/")
                && p != "/v1/device"
                && !matches!(
                    p,
                    "/mcp"
                        | "/api/gateway/auth/status"
                        | "/api/gateway/auth/refresh"
                        | "/api/gateway/auth/cancel"
                        | "/v1/me"
                        | "/v1/browser-login"
                        | "/v1/workspace"
                        | "/v1/audit"
                        | "/v1/limits"
                        | "/v1/packages"
                )
                && p.strip_prefix("/mcp/") != Some(&actor.profile)
            {
                return StatusCode::UNAUTHORIZED.into_response();
            }
            if skill_request || known.is_some() {
                let Ok(scoped) = engine.acting(actor.clone()) else {
                    return StatusCode::UNAUTHORIZED.into_response();
                };
                reader = scoped;
            }
            req.extensions_mut().insert(actor);
        } else if skill_request && (external || !bool::from(raw.ct_eq(key.as_bytes()))) {
            let Some(name) = headers.get("x-link-profile").and_then(|v| v.to_str().ok()) else {
                return StatusCode::UNAUTHORIZED.into_response();
            };
            let Ok(profile) = engine.profile(name, Some(raw)) else {
                return StatusCode::UNAUTHORIZED.into_response();
            };
            reader = engine.scoped(profile);
        } else if (external
            || req.uri().path() == "/v1/me"
            || !bool::from(raw.ct_eq(key.as_bytes())))
            && !req
                .uri()
                .path()
                .strip_prefix("/mcp/")
                .is_some_and(|slug| engine.profile(slug, Some(raw)).is_ok())
        {
            let path = req.uri().path();
            let Some(server) = inbound.filter(|s| s.protected(path)) else {
                return StatusCode::UNAUTHORIZED.into_response();
            };
            // Never send a local control key, profile token or device secret
            // to the authorization server.
            if bool::from(raw.ct_eq(key.as_bytes()))
                || raw.starts_with(b"device_")
                || (raw.len() == 64
                    && raw.iter().all(u8::is_ascii_hexdigit)
                    && engine
                        .db
                        .lock()
                        .query_row(
                            "SELECT EXISTS(SELECT 1 FROM profiles WHERE token_hash=?)",
                            [crate::ids::sha256_hex(raw)],
                            |row| row.get::<_, bool>(0),
                        )
                        .unwrap_or(true))
            {
                return server.challenge(path, true);
            }
            let Some(actor) = server.authorize(&engine, path, raw).await else {
                return server.challenge(path, !raw.is_empty());
            };
            let Ok(scoped) = engine.acting(actor.clone()) else {
                return server.challenge(path, true);
            };
            reader = scoped;
            req.headers_mut().remove("authorization");
            req.extensions_mut().insert(actor);
        }
    }
    if skill_request {
        req.extensions_mut()
            .insert(crate::skill_catalog::Reader(reader.clone()));
    } else if known.is_some()
        && let Some(profile) = req.uri().path().strip_prefix("/mcp/")
        && reader.actor.is_none()
    {
        let Ok(scope) = engine.profile(profile, None) else {
            return StatusCode::UNAUTHORIZED.into_response();
        };
        reader = engine.scoped(scope);
    }
    let mcp = req.uri().path() == "/mcp" || req.uri().path().starts_with("/mcp/");
    let mut response = next.run(req).await;
    if mcp
        && response.status().is_success()
        && let Some(prior) = known
        && let Ok(view) = reader.skill_catalog().await
    {
        response.headers_mut().insert(
            "x-link-skills-status",
            HeaderValue::from_static(if prior == view.digest {
                "current"
            } else {
                "stale"
            }),
        );
        response
            .headers_mut()
            .insert("x-link-skills-revision", view.digest.parse().unwrap());
    }
    response.headers_mut().insert(
        "cache-control",
        HeaderValue::from_static(if skill_request {
            "private, no-cache"
        } else {
            "no-store"
        }),
    );
    response
        .headers_mut()
        .insert("referrer-policy", HeaderValue::from_static("no-referrer"));
    response.headers_mut().insert(
        "x-content-type-options",
        HeaderValue::from_static("nosniff"),
    );
    response
}

pub fn safe_endpoint(u: &Url) -> bool {
    u.has_authority()
        && u.username().is_empty()
        && u.password().is_none()
        && (u.scheme() == "https"
            || u.scheme() == "http"
                && matches!(u.host_str(), Some("localhost" | "127.0.0.1" | "[::1]")))
}
