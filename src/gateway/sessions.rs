//! Reuse handshakes, never responses. A connection owns one serialized wire.
//! Cancellation drops an in-flight wire rather than replaying a dispatched call.
use super::*;
use reqwest::header::{HeaderMap, HeaderName, HeaderValue};
use std::{
    collections::HashMap,
    process::Stdio,
    sync::Mutex,
    time::{Duration, Instant},
};
use tokio::{
    io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader},
    process::{Child, Command},
    sync::Mutex as AsyncMutex,
};

const LIMIT: usize = 16 * 1024 * 1024;
const PROTOCOL: &str = "2025-11-25";
#[derive(Default)]
pub struct Pool {
    slots: Arc<SlotMap>,
}
type SlotMap = Mutex<HashMap<String, Arc<AsyncMutex<Slot>>>>;
#[derive(Default)]
struct Slot {
    reaping: bool,
    idle: Option<Wire>,
    stamp: Option<Instant>,
    generation: i64,
}
enum Channel {
    Stdio {
        child: Option<Box<Child>>,
        input: Box<dyn AsyncWrite + Send + Unpin>,
        lines: BufReader<Box<dyn AsyncRead + Send + Unpin>>,
    },
    Http {
        url: String,
        headers: HeaderMap,
    },
}
struct Wire {
    modern: bool,
    capabilities: Value,
    channel: Channel,
    id: u64,
}
fn field<'a>(v: &'a Value, key: &str) -> Result<&'a str> {
    v[key].as_str().ok_or_else(|| "invalid_connection".into())
}
pub(crate) fn child_env(cmd: &mut Command) {
    cmd.env_clear().env("LINK_MCP_PARENT", "1");
    for k in [
        "PATH",
        "HOME",
        "USER",
        "LANG",
        "LOGNAME",
        "TMPDIR",
        "TMP",
        "TEMP",
        "SystemRoot",
        "SYSTEMROOT",
        "SHELL",
        "USERPROFILE",
        "APPDATA",
        "LOCALAPPDATA",
        "XDG_CONFIG_HOME",
        "HTTP_PROXY",
        "HTTPS_PROXY",
        "NO_PROXY",
        "SSL_CERT_FILE",
        "NODE_EXTRA_CA_CERTS",
    ] {
        if let Some(v) = std::env::var_os(k) {
            cmd.env(k, v);
        }
    }
    cmd.env("DO_NOT_TRACK", "1")
        .env("DISABLE_TELEMETRY", "1")
        .env("BUN_TELEMETRY_DISABLE", "1")
        .env("OTEL_SDK_DISABLED", "true")
        .kill_on_drop(true);
}
fn string_map(v: &Value) -> Result<BTreeMap<String, String>> {
    if v.is_null() {
        return Ok(BTreeMap::new());
    }
    serde_json::from_value(v.clone()).map_err(|_| "invalid_configuration".into())
}
pub(crate) fn safe_header(h: &mut HeaderMap, k: &str, v: &str) -> Result<()> {
    let key = HeaderName::from_bytes(k.as_bytes()).map_err(|_| "invalid_header")?;
    if matches!(
        key.as_str(),
        "host" | "content-length" | "transfer-encoding" | "connection" | "proxy-authorization"
    ) {
        return Err("reserved_header".into());
    }
    let mut value = HeaderValue::from_str(v).map_err(|_| "invalid_header")?;
    value.set_sensitive(true);
    h.insert(key, value);
    Ok(())
}
async fn channel(
    c: &Connection,
    secret: &PrivateConnection,
    profile: &std::path::Path,
) -> Result<Channel> {
    let cfg = &secret.config;
    let method = cfg["authenticationTemplate"]
        .as_array()
        .and_then(|a| a.iter().find(|m| m["slug"] == c.template))
        .ok_or("unknown_authentication_method")?;
    let secret_value = |k: &str| {
        secret
            .values
            .get(k)
            .filter(|v| !v.is_empty())
            .ok_or_else(|| "credential_missing".to_string())
    };
    match c.transport.as_str() {
        "stdio" if cfg["processScope"]["mode"] == "container" => {
            #[cfg(unix)]
            {
                let socket = super::isolated::connect(&c.integration, &cfg["processScope"]).await?;
                let (read, write) = socket.into_split();
                let output: Box<dyn AsyncRead + Send + Unpin> = Box::new(read);
                Ok(Channel::Stdio {
                    child: None,
                    input: Box::new(write),
                    lines: BufReader::new(output),
                })
            }
            #[cfg(not(unix))]
            Err("isolated_provider_unavailable".into())
        }
        "stdio" => {
            let exe = field(cfg, "command")?;
            let args = cfg["args"]
                .as_array()
                .ok_or("invalid_arguments")?
                .iter()
                .map(|x| x.as_str().ok_or("invalid_argument"))
                .collect::<std::result::Result<Vec<_>, _>>()?;
            let mut cmd = crate::process_scope::command(exe, &cfg["processScope"], profile)?;
            child_env(&mut cmd);
            cmd.args(args).envs(string_map(&cfg["env"])?);
            if let Some(cwd) = cfg["cwd"].as_str() {
                cmd.current_dir(cwd);
            }
            match field(method, "kind")? {
                "none" => {}
                "stdio_env" => {
                    for name in method["vars"].as_array().ok_or("invalid_variables")? {
                        let key = name.as_str().ok_or("invalid_variable")?;
                        cmd.env(key, secret_value(key)?);
                    }
                }
                _ => return Err("unsupported_authentication".into()),
            }
            let mut child = cmd
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::null())
                .spawn()
                .map_err(|_| "connection_rejected")?;
            let input = child.stdin.take().ok_or("missing_stdin")?;
            let output: Box<dyn AsyncRead + Send + Unpin> =
                Box::new(child.stdout.take().ok_or("missing_stdout")?);
            let lines = BufReader::new(output);
            Ok(Channel::Stdio {
                child: Some(Box::new(child)),
                input: Box::new(input),
                lines,
            })
        }
        "remote" | "http" => {
            let mut url =
                url::Url::parse(field(cfg, "endpoint")?).map_err(|_| "invalid_endpoint")?;
            if !crate::gateway::access::safe_endpoint(&url) {
                return Err("invalid_endpoint".into());
            }
            let mut headers = HeaderMap::new();
            for (k, v) in string_map(&cfg["headers"])? {
                safe_header(&mut headers, &k, &v)?;
            }
            for (k, v) in string_map(&cfg["queryParams"])? {
                url.query_pairs_mut().append_pair(&k, &v);
            }
            match field(method, "kind")? {
                "none" => {}
                "oauth2" => safe_header(
                    &mut headers,
                    "authorization",
                    &format!("Bearer {}", secret_value("token")?),
                )?,
                "apikey" => {
                    for p in method["placements"]
                        .as_array()
                        .ok_or("invalid_placements")?
                    {
                        let value = format!(
                            "{}{}",
                            p["prefix"].as_str().unwrap_or_default(),
                            secret_value(p["variable"].as_str().unwrap_or("token"))?
                        );
                        let key = field(p, "name")?;
                        match field(p, "carrier")? {
                            "header" => safe_header(&mut headers, key, &value)?,
                            "query" => {
                                url.query_pairs_mut().append_pair(key, &value);
                            }
                            _ => return Err("invalid_placement".into()),
                        }
                    }
                }
                _ => return Err("unsupported_authentication".into()),
            }
            crate::connectors::reserve_protocol_headers(&mut headers, true);
            Ok(Channel::Http {
                url: url.into(),
                headers,
            })
        }
        _ => Err("unsupported_transport".into()),
    }
}

// Bound the read itself, including an unterminated line from a child.
pub(crate) async fn read_frame(
    reader: &mut (impl tokio::io::AsyncBufRead + Unpin),
) -> Result<String> {
    let mut bytes = Vec::new();
    let n = reader
        .take(LIMIT as u64 + 1)
        .read_until(b'\n', &mut bytes)
        .await
        .map_err(|_| "invalid_upstream_response")?;
    if n == 0 {
        return Err("upstream_closed".into());
    }
    if n > LIMIT {
        return Err("response_too_large".into());
    }
    String::from_utf8(bytes).map_err(|_| "invalid_upstream_response".into())
}

pub(crate) async fn response(resp: reqwest::Response, id: &Value) -> Result<Value> {
    matching_response(resp, |packet| packet.get("id") == Some(id)).await
}

pub(crate) async fn matching_response(
    mut resp: reqwest::Response,
    matches: impl Fn(&Value) -> bool,
) -> Result<Value> {
    if let Some(reason) = crate::limits::feedback(&resp) {
        return Err(reason);
    }
    if resp.status().as_u16() == 403
        && let Some(auth) = resp
            .headers()
            .get("www-authenticate")
            .and_then(|v| v.to_str().ok())
        && auth.contains("insufficient_scope")
        && let Some((_, tail)) = auth.split_once("scope=\"")
        && let Some((scope, _)) = tail.split_once('"')
        && scope.len() <= 1024
        && scope
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b" ._-:/".contains(&c))
    {
        return Err(format!("insufficient_scope:{scope}"));
    }
    if resp.status().as_u16() == 401 {
        return Err("oauth_reauth_required".into());
    }
    if !resp.status().is_success() {
        return Err(format!("upstream_http_{}", resp.status().as_u16()));
    }
    let mut bytes = Vec::new();
    let mut scanned = 0;
    let mut frame = Vec::new();
    while let Some(chunk) = resp.chunk().await.map_err(|_| "response_interrupted")? {
        if bytes.len() + chunk.len() > LIMIT {
            return Err("response_too_large".into());
        }
        bytes.extend_from_slice(&chunk);
        if matches!(
            bytes.iter().copied().find(|x| !x.is_ascii_whitespace()),
            Some(b'{' | b'[')
        ) {
            continue;
        }
        while let Some(end) = bytes[scanned..].iter().position(|b| *b == b'\n') {
            let line = &bytes[scanned..scanned + end];
            let line = line.strip_suffix(b"\r").unwrap_or(line);
            scanned += end + 1;
            if let Some(data) = line.strip_prefix(b"data:") {
                frame.extend_from_slice(data);
                frame.push(b'\n');
            } else if line.is_empty() && !frame.is_empty() {
                if let Ok(packet) = serde_json::from_slice::<Value>(&frame)
                    && matches(&packet)
                {
                    return Ok(packet);
                }
                frame.clear();
            }
        }
    }
    let packet: Value = serde_json::from_slice(if frame.is_empty() { &bytes } else { &frame })
        .map_err(|_| "invalid_upstream_response")?;
    if !matches(&packet) {
        return Err("unexpected_response_id".into());
    }
    Ok(packet)
}

impl Wire {
    async fn open(engine: &LinkEngine, c: &Connection, secret: &PrivateConnection) -> Result<Self> {
        let mut wire = Self {
            modern: true,
            capabilities: Value::Null,
            channel: channel(c, secret, &engine.config.data_dir).await?,
            id: 0,
        };
        if matches!(wire.channel, Channel::Stdio { .. }) {
            // Long-lived legacy children may exit on an unknown first method.
            // Retry only negotiation, never the actual business operation.
            wire.modern = false;
            // A stdio bridge can establish a remote session during initialize.
            // Wire::open already has a deadline covering the entire handshake.
            let init = wire
                .rpc(
                    engine,
                    "initialize",
                    json!({"protocolVersion":PROTOCOL,"capabilities":{},"clientInfo":{"name":"link","version":env!("CARGO_PKG_VERSION")}}),
                )
                .await;
            match init {
                Ok(info) if info["protocolVersion"].is_string() => {
                    wire.capabilities = info["capabilities"].clone();
                    wire.rpc(engine, "notifications/initialized", json!({}))
                        .await?;
                    return Ok(wire);
                }
                Err(msg) if msg == "upstream_rpc_error" => wire.modern = true,
                Err(msg) => return Err(msg),
                _ => return Err("invalid_stdio_handshake".into()),
            }
        }
        let probe = tokio::time::timeout(
            Duration::from_secs(3),
            wire.rpc(engine, "server/discover", json!({})),
        )
        .await;
        match probe {
            Ok(Ok(v))
                if v["supportedVersions"]
                    .as_array()
                    .is_some_and(|a| a.iter().any(|v| v == crate::mcp::modern::VERSION)) =>
            {
                wire.capabilities = v["capabilities"].clone();
                return Ok(wire);
            }
            Ok(Err(ref msg))
                if msg == "oauth_reauth_required"
                    || msg == "upstream_http_401"
                    || msg.starts_with("ProviderRateLimited ")
                    || msg.starts_with("insufficient_scope:") =>
            {
                return Err(msg.clone());
            }
            _ if matches!(wire.channel, Channel::Stdio { .. }) => {
                return Err("unsupported_stdio_protocol".into());
            }
            _ => {}
        }
        wire.modern = false;
        let init=wire.rpc(engine,"initialize",json!({"protocolVersion":PROTOCOL,"capabilities":{},"clientInfo":{"name":"link","version":env!("CARGO_PKG_VERSION")}})).await?;
        wire.capabilities = init["capabilities"].clone();
        if let Channel::Http { headers, .. } = &mut wire.channel {
            safe_header(
                headers,
                "mcp-protocol-version",
                init["protocolVersion"].as_str().unwrap_or(PROTOCOL),
            )?;
        }
        wire.rpc(engine, "notifications/initialized", json!({}))
            .await?;
        Ok(wire)
    }
    async fn rpc(&mut self, engine: &LinkEngine, method: &str, params: Value) -> Result<Value> {
        if method == crate::mcp::upstream::CAPABILITIES {
            return Ok(self.capabilities.clone());
        }
        let notify = method.starts_with("notifications/");
        let mut packet = json!({"jsonrpc":"2.0","method":method,"params":params});
        if !notify {
            self.id += 1;
            packet["id"] = json!(self.id);
        }
        if self.modern {
            packet["params"]["_meta"] = crate::mcp::modern::meta()
        }
        let id = self.id;
        let reply = match &mut self.channel {
            Channel::Http { url, headers } => {
                let mut send_headers = headers.clone();
                if self.modern {
                    send_headers.extend(crate::mcp::modern::headers(&packet)?);
                }
                let resp = engine
                    .checked_http(url)
                    .await?
                    .post(url.as_str())
                    .headers(send_headers)
                    .header("Accept", "application/json, text/event-stream")
                    .json(&packet)
                    .send()
                    .await
                    .map_err(|_| "upstream_unreachable")?;
                if !self.modern
                    && let Some(s) = resp.headers().get("mcp-session-id")
                {
                    headers.insert("mcp-session-id", s.clone());
                }
                if notify {
                    return if resp.status().is_success() {
                        Ok(Value::Null)
                    } else {
                        Err("initialization_refused".into())
                    };
                }
                response(resp, &json!(id)).await?
            }
            Channel::Stdio {
                child,
                input,
                lines,
            } => {
                if let Some(child) = child
                    && child.try_wait().map_err(|_| "process_failed")?.is_some()
                {
                    return Err("upstream_closed".into());
                }
                let mut bytes = serde_json::to_vec(&packet).map_err(err)?;
                bytes.push(b'\n');
                input
                    .write_all(&bytes)
                    .await
                    .map_err(|_| "process_closed")?;
                input.flush().await.map_err(|_| "process_closed")?;
                if notify {
                    return Ok(Value::Null);
                }
                loop {
                    let line = read_frame(lines).await?;
                    if let Ok(msg) = serde_json::from_str::<Value>(&line)
                        && msg["id"] == id
                    {
                        break msg;
                    }
                }
            }
        };
        if !reply["error"].is_null() {
            return Err("upstream_rpc_error".into());
        }
        reply
            .get("result")
            .cloned()
            .ok_or_else(|| "invalid_upstream_response".into())
    }
}
impl Pool {
    pub fn invalidate(&self, address: &str) {
        let prefix = format!("{address}|");
        self.slots
            .lock()
            .unwrap()
            .retain(|k, _| k != address && !k.starts_with(&prefix));
    }
    pub async fn request(
        &self,
        engine: &LinkEngine,
        c: &Connection,
        secret: Arc<PrivateConnection>,
        method: &str,
        params: Value,
    ) -> Result<Value> {
        let key = if engine.actor.is_some() {
            format!("{}|{}", c.address, engine.scope_id())
        } else {
            c.address.clone()
        };
        let entry = self
            .slots
            .lock()
            .unwrap()
            .entry(key.clone())
            .or_default()
            .clone();
        let mut slot = entry.lock().await;
        engine.provider_guard(c, &secret)?;
        // Install one expiry loop per slot, including failed initializations.
        // A burst only moves the last-use timestamp. No per-request timers.
        if !slot.reaping {
            slot.reaping = true;
            let slots = Arc::downgrade(&self.slots);
            let weak = Arc::downgrade(&entry);

            let ttl = Duration::from_secs(if c.transport == "stdio" { 10 } else { 20 });
            tokio::spawn(async move {
                let mut wait = ttl;
                loop {
                    tokio::time::sleep(wait).await;
                    let (Some(pool), Some(current)) = (slots.upgrade(), weak.upgrade()) else {
                        return;
                    };
                    let mut state = current.lock().await;
                    if let Some(remaining) = state.stamp.and_then(|t| ttl.checked_sub(t.elapsed()))
                    {
                        wait = remaining;
                        continue;
                    }
                    state.idle.take();
                    let mut map = pool.lock().unwrap();
                    if !map.get(&key).is_some_and(|e| Arc::ptr_eq(e, &current)) {
                        return;
                    }
                    if Arc::strong_count(&current) == 2 {
                        map.remove(&key);
                        return;
                    }
                    wait = ttl;
                }
            });
        }
        let mut channel = slot.idle.take().filter(|_| slot.generation == c.generation);
        if let Some(Wire {
            channel: Channel::Stdio {
                child: Some(child), ..
            },
            ..
        }) = &mut channel
            && child.try_wait().ok().flatten().is_some()
        {
            channel = None;
        }
        let mut wire = match channel {
            Some(w) => w,
            None => tokio::time::timeout(Duration::from_secs(25), Wire::open(engine, c, &secret))
                .await
                .map_err(|_| "initialize_timeout")??,
        };
        engine.revalidate()?;
        engine.provider_guard(c, &secret)?;
        let result = tokio::time::timeout(
            Duration::from_millis(engine.config.timeout_ms),
            wire.rpc(engine, method, params),
        )
        .await
        .map_err(|_| "upstream_timeout_check_delivery")??;
        if secret.config["spawnPerCall"] != true {
            let stamp = Instant::now();
            slot.generation = c.generation;
            slot.stamp = Some(stamp);
            // The current slot is already locked and never counted below.
            // Retain one other recently used personal stdio child. A paired
            // identity or isolated companion must still evict other idle wires.
            let personal = matches!(&wire.channel, Channel::Stdio { child: Some(_), .. })
                && !engine.requires_isolated_stdio();
            slot.idle = Some(wire);
            let slots = self.slots.lock().unwrap();
            let local = c.transport == "stdio";
            let mut idle = slots
                .values()
                .filter_map(|v| {
                    let g = v.try_lock().ok()?;
                    if let Some(w) = &g.idle
                        && matches!(w.channel, Channel::Stdio { .. }) == local
                    {
                        let direct = matches!(&w.channel, Channel::Stdio { child: Some(_), .. });
                        Some((g.stamp, v, direct))
                    } else {
                        None
                    }
                })
                .collect::<Vec<_>>();
            idle.sort_by_key(|x| x.0);
            let mut remaining = if local { usize::from(personal) } else { 2 };
            for (_, v, direct) in idle.iter().rev() {
                if remaining > 0 && (!local || *direct) {
                    remaining -= 1;
                    continue;
                }
                if let Ok(mut g) = v.try_lock() {
                    g.idle.take();
                }
            }
        }
        Ok(result)
    }
}
