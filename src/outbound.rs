//! Resolve once, check every address and pin the validated set to the TLS hostname.
use std::{
    net::{IpAddr, SocketAddr},
    time::Duration,
};

fn public(ip: IpAddr) -> bool {
    match ip.to_canonical() {
        IpAddr::V4(a) => {
            let [x, y, z, _] = a.octets();
            !(a.is_private()
                || a.is_loopback()
                || a.is_link_local()
                || a.is_documentation()
                || a.is_multicast()
                || x == 0
                || x >= 240
                || (x == 100 && (64..128).contains(&y))
                || (x == 192 && (y == 0 && z == 0 || y == 88 && z == 99))
                || (x == 198 && matches!(y, 18 | 19)))
        }
        IpAddr::V6(a) => {
            let s = a.segments();
            (s[0] & 0xe000) == 0x2000
                && s[0] != 0x2002
                && !(s[0] == 0x2001 && (s[1] < 0x200 || s[1] == 0xdb8))
                && (s[0] & 0xfff0) != 0x3ff0
        }
    }
}

pub async fn client(raw: &str, allowed: &[String]) -> Result<reqwest::Client, String> {
    let url = url::Url::parse(raw).map_err(|_| "NetworkRefused: invalid URL")?;
    if !matches!(url.scheme(), "http" | "https")
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return Err("NetworkRefused: expected an HTTP(S) URL without user information".into());
    }
    let host = url
        .host_str()
        .ok_or("NetworkRefused: missing host")?
        .trim_matches(['[', ']']);
    let port = url
        .port_or_known_default()
        .ok_or("NetworkRefused: missing port")?;
    let permitted = allowed
        .iter()
        .any(|item| host.eq_ignore_ascii_case(item.trim_matches(['[', ']'])));
    let addresses = if let Ok(ip) = host.parse::<IpAddr>() {
        vec![SocketAddr::new(ip, port)]
    } else {
        tokio::time::timeout(
            Duration::from_secs(5),
            tokio::net::lookup_host((host, port)),
        )
        .await
        .map_err(|_| "NetworkRefused: DNS timeout")?
        .map_err(|_| "NetworkRefused: resolution failed")?
        .collect::<Vec<_>>()
    };
    if addresses.is_empty() || (!permitted && addresses.iter().any(|a| !public(a.ip()))) {
        return Err("NetworkRefused: non-public destination needs explicit LINK_ALLOW_PRIVATE_HOSTS permission".into());
    }
    reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .resolve_to_addrs(host, &addresses)
        .timeout(Duration::from_secs(60))
        .pool_max_idle_per_host(0)
        .user_agent(concat!("link/", env!("CARGO_PKG_VERSION")))
        .build()
        .map_err(|_| "HTTP client initialization failed".into())
}

/// Count decoded bytes, even for chunked and compressed responses.
pub(crate) async fn read_body(
    mut response: reqwest::Response,
    limit: usize,
) -> Result<Vec<u8>, String> {
    let mut bytes = Vec::new();
    while let Some(part) = response.chunk().await.map_err(|_| "response_interrupted")? {
        if part.len() > limit - bytes.len() {
            return Err("response_too_large".into());
        }
        bytes.extend_from_slice(&part);
    }
    Ok(bytes)
}
pub(crate) async fn read_json(
    response: reqwest::Response,
    limit: usize,
) -> Result<serde_json::Value, String> {
    serde_json::from_slice(&read_body(response, limit).await?)
        .map_err(|_| "invalid_json_response".into())
}
