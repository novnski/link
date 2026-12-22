//! The public origin never changes local daemon discovery. Only the TCP peer
//! can establish a proxy boundary. Forwarded client addresses are not trusted.
use axum::extract::{ConnectInfo, Request};
use axum::http::{HeaderMap, Method, StatusCode};
use std::net::{IpAddr, SocketAddr};
use url::Url;

#[derive(Clone, Debug)]
pub struct PublicOrigin {
    pub base: String,
    authority: String,
    peers: Vec<IpAddr>,
}

fn env(name: &str) -> Result<Option<String>, String> {
    std::env::var_os(name)
        .map(|s| s.into_string().map_err(|_| format!("Invalid {name}")))
        .transpose()
}

fn single<'a>(h: &'a HeaderMap, key: &str) -> Result<Option<&'a str>, StatusCode> {
    let mut all = h.get_all(key).iter();
    let first = all
        .next()
        .map(|v| v.to_str().map_err(|_| StatusCode::FORBIDDEN))
        .transpose()?;
    if all.next().is_some() {
        return Err(StatusCode::FORBIDDEN);
    }
    Ok(first)
}

impl PublicOrigin {
    pub fn load() -> Result<Option<Self>, String> {
        let peers = env("LINK_TRUSTED_PROXIES")?;
        let Some(raw) = env("LINK_PUBLIC_URL")? else {
            if peers.is_some() {
                return Err("LINK_TRUSTED_PROXIES requires LINK_PUBLIC_URL".into());
            }
            return Ok(None);
        };
        let bad = "LINK_PUBLIC_URL must be a canonical HTTPS origin without credentials, path, query or fragment";
        let parsed = Url::parse(&raw).map_err(|_| bad)?;
        let base = parsed.origin().ascii_serialization();
        if parsed.scheme() != "https" || !(raw == base || raw == format!("{base}/")) {
            return Err(bad.into());
        }
        let peers = peers
            .ok_or("Set LINK_TRUSTED_PROXIES to the exact IP of the TLS proxy")?
            .split(',')
            .map(|v| {
                v.trim()
                    .parse::<IpAddr>()
                    .map(|ip| ip.to_canonical())
                    .map_err(|_| "Invalid trusted proxy IP")
            })
            .collect::<Result<Vec<_>, _>>()?;
        if peers.iter().any(IpAddr::is_unspecified) {
            return Err("A wildcard is not a trusted proxy".into());
        }
        Ok(Some(Self {
            authority: base["https://".len()..].to_owned(),
            base,
            peers,
        }))
    }

    /// True for an authenticated transport boundary, never a user identity.
    pub fn external(&self, req: &Request, port: u16) -> Result<bool, StatusCode> {
        let h = req.headers();
        let peer = req
            .extensions()
            .get::<ConnectInfo<SocketAddr>>()
            .ok_or(StatusCode::FORBIDDEN)?
            .0
            .ip()
            .to_canonical();
        let host = single(h, "host")?.ok_or(StatusCode::FORBIDDEN)?;
        let proto = single(h, "x-forwarded-proto")?;
        let forwarded = single(h, "x-forwarded-host")?;
        if h.contains_key("forwarded") {
            return Err(StatusCode::FORBIDDEN);
        }
        if peer.is_loopback()
            && proto.is_none()
            && forwarded.is_none()
            && !h.contains_key("x-forwarded-for")
            && [
                format!("127.0.0.1:{port}"),
                format!("localhost:{port}"),
                format!("[::1]:{port}"),
            ]
            .contains(&host.to_string())
        {
            return Ok(false);
        }
        if !self.peers.contains(&peer)
            || host != self.authority
            || proto != Some("https")
            || forwarded != Some(self.authority.as_str())
            || single(h, "origin")?.is_some_and(|v| v != self.base)
        {
            return Err(StatusCode::FORBIDDEN);
        }
        Ok(true)
    }
}

pub fn browser_path(path: &str) -> bool {
    matches!(
        path,
        "/session" | "/sso/start" | "/sso/callback" | "/sso/account" | "/console" | "/console/api"
    ) || path.starts_with("/review/")
        || path.starts_with("/oauth/start/")
        || path.starts_with("/approve/")
        || path.starts_with("/connect/")
}

pub fn public_route(req: &Request) -> bool {
    let path = req.uri().path();
    (req.method() == Method::GET && super::discovery::metadata_path(path))
        || matches!(
            path,
            "/v1/pair"
                | "/v1/me"
                | "/v1/browser-login"
                | "/v1/workspace"
                | "/v1/audit"
                | "/v1/limits"
                | "/v1/packages"
        )
        || (req.method() == Method::GET
            && (matches!(
                path,
                "/health" | "/api/oauth/callback" | "/api/oauth/failed" | "/api/oauth/connected"
            ) || path.starts_with("/api/oauth/callback/")))
        || matches!(
            path,
            "/api/gateway/auth/status" | "/api/gateway/auth/refresh" | "/api/gateway/auth/cancel"
        )
        || crate::skill_catalog::path(path)
        || path.starts_with("/client/")
        || path == "/v1/device"
        || browser_path(path)
        || path == "/mcp"
        || path
            .strip_prefix("/mcp/")
            .is_some_and(|p| p != "whoami" && crate::ids::validate_slug(p))
}
