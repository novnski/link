//! A display client. This crate never opens SQLite, decrypts an account or
//! starts another app engine. A blocked provider must not block event delivery.
#[path = "../../src/gateway/token.rs"]
mod token;

use async_channel::Sender;
use serde_json::{Value, json};
use std::{fs, path::PathBuf, thread, time::Duration};

use crate::model::{Catalog, Description};
use serde::{Deserialize, de::DeserializeOwned};

pub enum Update {
    Catalog(Catalog),
    Detail(String, Option<Description>),
    Notice(String),
    SignIn(String),
    Offline,
}
#[derive(Deserialize)]
struct Revision {
    revision: String,
}
#[derive(Deserialize)]
struct Descriptions {
    items: Vec<Description>,
}
#[derive(Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
struct Outcome {
    tool_count: usize,
    pending_until: Option<String>,
    auth_url: Option<String>,
}
#[derive(Deserialize)]
struct Failure {
    message: String,
}
#[derive(Deserialize)]
struct Reply {
    ok: bool,
    data: Option<Outcome>,
    error: Option<Failure>,
}

fn dir() -> PathBuf {
    std::env::var_os("LINK_DATA_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(".link")
        })
}
pub fn paired() -> bool {
    std::env::var_os("LINK_DESKTOP_REMOTE").is_some()
}

fn send_paired<T: DeserializeOwned>(path: &str, body: Option<Value>) -> Option<T> {
    use std::process::{Command, Stdio};
    let name = std::env::var("LINK_DESKTOP_REMOTE").ok()?;
    let exe = PathBuf::from(std::env::var_os("LINK_DESKTOP_CLI")?);
    if !exe.is_absolute() || !exe.is_file() || name.is_empty() || name == "local" {
        return None;
    }
    let mut child = Command::new(exe)
        .arg("--data-dir")
        .arg(dir())
        .args(["--remote", &name, "desktop", "--request"])
        .env_remove("LINK_GATEWAY_TOKEN")
        .env_remove("LINK_GATEWAY_TOKEN_FILE")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let sent = serde_json::to_writer(child.stdin.take()?, &json!({"path":path,"body":body}));
    let reply = child.wait_with_output().ok()?;
    if sent.is_err() || !reply.status.success() || reply.stdout.len() > 8 * 1024 * 1024 {
        return None;
    }
    serde_json::from_slice(&reply.stdout).ok()
}
enum Client {
    Paired,
    Local {
        base: String,
        bearer: String,
        agent: ureq::Agent,
    },
}
impl Client {
    fn local() -> Option<Self> {
        if paired() {
            return Some(Self::Paired);
        }
        let root = dir();
        let bearer = token::read(&root).ok()??;
        let record: Value =
            serde_json::from_slice(&fs::read(root.join("service.json")).ok()?).ok()?;
        let port = u16::try_from(record["port"].as_u64()?).ok()?;
        let base = format!("http://127.0.0.1:{port}");
        if record["url"] != base {
            return None;
        }
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .proxy(None)
            .max_redirects(0)
            .timeout_connect(Some(Duration::from_secs(2)))
            .timeout_global(Some(Duration::from_secs(27)))
            .build()
            .into();
        let live: Value = agent
            .get(format!("{base}/api/service"))
            .call()
            .ok()?
            .body_mut()
            .read_json()
            .ok()?;
        if live["name"] != "link" || live["pid"] != record["pid"] || live["status"] != "ready" {
            return None;
        }
        Some(Self::Local {
            base,
            bearer,
            agent,
        })
    }
    fn send<T: DeserializeOwned>(&self, path: &str, body: Option<Value>) -> Option<T> {
        let Self::Local {
            base,
            bearer,
            agent,
        } = self
        else {
            return send_paired(path, body);
        };
        let url = format!("{base}{path}");
        // The native workspace displays /v1 validation and conflict details.
        // Catalog and watch still require a successful HTTP response.
        let allow_error = path.starts_with("/v1/");
        let auth = format!("Bearer {bearer}");
        let mut resp = if let Some(input) = body {
            agent
                .post(url)
                .config()
                .http_status_as_error(!allow_error)
                .build()
                .header("Authorization", auth)
                .send_json(input)
                .ok()?
        } else {
            agent
                .get(url)
                .config()
                .http_status_as_error(!allow_error)
                .build()
                .header("Authorization", auth)
                .call()
                .ok()?
        };
        if !resp.status().is_success()
            && !(allow_error
                && (resp.status().is_client_error() || resp.status().is_server_error()))
        {
            return None;
        }
        let stream = resp
            .body_mut()
            .with_config()
            .limit(8 * 1024 * 1024)
            .reader();
        serde_json::from_reader(std::io::BufReader::new(stream)).ok()
    }
    fn catalog(&self) -> Option<Catalog> {
        let mut data: Catalog = self.send("/api/gateway/catalog", None)?;
        if let Self::Local { base, .. } = self {
            data.endpoint = format!("{base}/mcp");
            data.context = None
        } else if data.context.is_none() || !data.endpoint.starts_with("https://") {
            return None;
        }
        Some(data)
    }
}
pub fn watch(out: Sender<Update>) {
    thread::spawn(move || {
        let mut backoff = 1;
        while !out.is_closed() {
            if let Some(client) = Client::local()
                && let Some(data) = client.catalog()
            {
                backoff = 1;
                let mut rev = data.revision.clone();
                if out.send_blocking(Update::Catalog(data)).is_err() {
                    return;
                }
                if paired() {
                    // A fresh projection also observes device and policy changes.
                    thread::sleep(Duration::from_secs(5));
                    continue;
                }
                while !out.is_closed() {
                    let Some(next) = client
                        .send::<Revision>(&format!("/api/gateway/auth/status?after={rev}"), None)
                    else {
                        break;
                    };
                    if next.revision != rev {
                        let Some(data) = client.catalog() else { break };
                        rev = data.revision.clone();
                        if out.send_blocking(Update::Catalog(data)).is_err() {
                            return;
                        }
                    }
                }
            }
            if out.send_blocking(Update::Offline).is_err() {
                return;
            }
            thread::sleep(Duration::from_secs(backoff));
            backoff = (backoff * 2).min(12);
        }
    });
}
pub fn reload(out: Sender<Update>) {
    thread::spawn(move || {
        let result = Client::local()
            .and_then(|c| c.catalog())
            .map(Update::Catalog)
            .unwrap_or(Update::Offline);
        let _ = out.send_blocking(result);
    });
}
pub fn describe(out: Sender<Update>, path: String) {
    thread::spawn(move || {
        let item = Client::local()
            .and_then(|c| {
                c.send::<Descriptions>("/v1/tools/describe", Some(json!({"paths":[path]})))
            })
            .and_then(|d| d.items.into_iter().next());
        let _ = out.send_blocking(Update::Detail(path, item));
    });
}
pub fn manage(out: Sender<Update>, op: &'static str, args: Value) {
    thread::spawn(move || {
        let Some(client) = Client::local() else {
            let _ = out.send_blocking(Update::Offline);
            return;
        };
        let response = client.send::<Reply>(&format!("/api/gateway/{op}"), Some(args));
        let failed = response.as_ref().is_none_or(|v| !v.ok);
        let message = match response {
            Some(v) if v.ok => {
                let data = v.data.unwrap_or_default();
                if paired()
                    && let Some(url) = &data.auth_url
                {
                    let _ = out.send_blocking(Update::SignIn(url.clone()));
                }
                match op {
                    "refresh" => format!("Tool list updated · {} tools", data.tool_count),
                    "access" => "Access updated".into(),
                    "auth/cancel" => "Sign-in cancelled".into(),
                    _ if data.pending_until.is_some() => {
                        "Continue sign-in in the provider window".into()
                    }
                    _ => "Connection updated".into(),
                }
            }
            Some(v) => v
                .error
                .map(|e| e.message.replace('_', " "))
                .unwrap_or_else(|| "Action failed".into()),
            None => "Connection interrupted. Reload before retrying.".into(),
        };
        let _ = out.send_blocking(Update::Notice(message));
        // Successful changes publish their own revision. Reconcile ambiguous
        // failures without submitting an action a second time.
        if failed && let Some(data) = client.catalog() {
            let _ = out.send_blocking(Update::Catalog(data));
        }
    });
}

#[cfg(target_os = "macos")]
pub fn workspace(selected: Option<&str>) {
    unsafe extern "C" {
        fn link_workspace(path: *const std::ffi::c_char);
    }
    let path = selected.and_then(|s| std::ffi::CString::new(s).ok());
    unsafe { link_workspace(path.as_ref().map_or(std::ptr::null(), |s| s.as_ptr())) }
}
#[cfg(target_os = "macos")]
#[unsafe(no_mangle)]
unsafe extern "C" fn link_desk_send(
    path: *const std::ffi::c_char,
    body: *const std::ffi::c_char,
) -> *mut std::ffi::c_char {
    if path.is_null() {
        return std::ptr::null_mut();
    }
    let send = || -> Option<std::ffi::CString> {
        let route = unsafe { std::ffi::CStr::from_ptr(path) }.to_str().ok()?;
        if !route.starts_with("/v1/") && route != "/api/gateway/access" {
            return None;
        }
        let data = if body.is_null() {
            None
        } else {
            Some(
                serde_json::from_slice(unsafe { std::ffi::CStr::from_ptr(body) }.to_bytes())
                    .ok()?,
            )
        };
        let reply: Value = Client::local()?.send(route, data)?;
        std::ffi::CString::new(reply.to_string()).ok()
    };
    send().map_or(std::ptr::null_mut(), |v| v.into_raw())
}
#[cfg(target_os = "macos")]
#[unsafe(no_mangle)]
unsafe extern "C" fn link_desk_free(s: *mut std::ffi::c_char) {
    if !s.is_null() {
        drop(unsafe { std::ffi::CString::from_raw(s) })
    }
}
