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
    let file = path(config);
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
            let token = fs::read_to_string(file).map_err(err)?.trim().to_string();
            if token.len() < 32 || !token.bytes().all(|b| b.is_ascii_graphic()) {
                return Err("Invalid gateway token".into());
            }
            Ok(Some(token))
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(err(e)),
    }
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
    if read_token(config)?.is_none() {
        install_token(config, &hex::encode(rand::random::<[u8; 32]>()))?;
    }
    Ok(())
}

/// Never forward a local credential to a remote --server, even across redirects.
pub async fn client(config: &Config, url: &str) -> Result<reqwest::Client> {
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

pub async fn guard(State(engine): State<LinkEngine>, req: Request, next: Next) -> Response {
    if req.uri().path().starts_with("/approve/") || req.uri().path().starts_with("/connect/") {
        return crate::web::serve(engine, req).await;
    }
    let headers = req.headers();
    if headers.contains_key("origin") {
        return StatusCode::FORBIDDEN.into_response();
    }
    let host = headers
        .get("host")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    let port = engine.config.port;
    if engine.gateway.access.is_some()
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
    if !public && let Some(key) = engine.gateway.access.as_ref() {
        let raw = headers
            .get("authorization")
            .and_then(|v| v.as_bytes().strip_prefix(b"Bearer "))
            .unwrap_or_default();
        if !bool::from(raw.ct_eq(key.as_bytes()))
            && !req
                .uri()
                .path()
                .strip_prefix("/mcp/")
                .is_some_and(|slug| engine.profile(slug, Some(raw)).is_ok())
        {
            return StatusCode::UNAUTHORIZED.into_response();
        }
    }
    let mut response = next.run(req).await;
    response
        .headers_mut()
        .insert("cache-control", HeaderValue::from_static("no-store"));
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
