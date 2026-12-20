//! A display client. This crate never opens SQLite, decrypts an account or
//! starts another app engine. A blocked provider must not block event delivery.
use async_channel::Sender;
use serde_json::{Value, json};
use std::{fs, path::PathBuf, thread, time::Duration};

pub enum Update {
    Catalog(Value),
    Status(Value),
    Detail(String, Value),
    Notice(String),
    Offline,
}
fn dir() -> PathBuf {
    std::env::var_os("LINK_DATA_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(".link")
        })
}
struct Client {
    base: String,
    bearer: String,
    agent: ureq::Agent,
}
impl Client {
    fn local() -> Option<Self> {
        let root = dir();
        let key = root.join("gateway.token");
        let meta = fs::symlink_metadata(&key).ok()?;
        if !meta.is_file() {
            return None;
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            if meta.permissions().mode() & 0o077 != 0 {
                return None;
            }
        }
        let bearer = fs::read_to_string(key).ok()?.trim().to_owned();
        if bearer.len() < 32 {
            return None;
        }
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
        Some(Self {
            base,
            bearer,
            agent,
        })
    }
    fn send(&self, path: &str, body: Option<Value>) -> Option<Value> {
        let url = format!("{}{path}", self.base);
        let auth = format!("Bearer {}", self.bearer);
        let mut resp = if let Some(input) = body {
            self.agent
                .post(url)
                .header("Authorization", auth)
                .send_json(input)
                .ok()?
        } else {
            self.agent
                .get(url)
                .header("Authorization", auth)
                .call()
                .ok()?
        };
        resp.body_mut()
            .with_config()
            .limit(8 * 1024 * 1024)
            .read_json()
            .ok()
    }
    fn catalog(&self) -> Option<Value> {
        let mut data = self.send("/api/gateway/catalog", None)?;
        data["endpoint"] = json!(format!("{}/mcp", self.base));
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
                let mut rev = data["revision"].clone();
                if out.send_blocking(Update::Catalog(data)).is_err() {
                    return;
                }
                loop {
                    let Some(next) = client.send(
                        &format!(
                            "/api/gateway/auth/status?after={}",
                            rev.as_str().unwrap_or("")
                        ),
                        None,
                    ) else {
                        break;
                    };
                    if next["revision"] != rev {
                        if out.send_blocking(Update::Status(next)).is_err() {
                            return;
                        }
                        // Session changes, rediscovery and policy edits use the same
                        // revision signal. Fetch the inexpensive public catalog on change.
                        let Some(catalog) = client.catalog() else {
                            break;
                        };
                        rev = catalog["revision"].clone();
                        if out.send_blocking(Update::Catalog(catalog)).is_err() {
                            return;
                        }
                    }
                    if out.is_closed() {
                        return;
                    }
                }
            }
            if out.send_blocking(Update::Offline).is_err() {
                return;
            }
            thread::sleep(Duration::from_secs(backoff));
            backoff = (backoff * 2).min(15);
        }
    });
}
pub fn reload(out: Sender<Update>) {
    thread::spawn(move || {
        let m = Client::local()
            .and_then(|c| c.catalog())
            .map(Update::Catalog)
            .unwrap_or(Update::Offline);
        let _ = out.send_blocking(m);
    });
}
pub fn describe(out: Sender<Update>, path: String) {
    thread::spawn(move || {
        let result = Client::local()
            .and_then(|c| c.send("/v1/tools/describe", Some(json!({"paths":[path]}))));
        let _ = out.send_blocking(Update::Detail(path, result.unwrap_or(Value::Null)));
    });
}
pub fn action(out: Sender<Update>, address: String, mode: &'static str) {
    thread::spawn(move || {
        let op = if mode == "cancel" {
            "cancel"
        } else {
            "refresh"
        };
        let result = Client::local().and_then(|c| {
            c.send(
                &format!("/api/gateway/auth/{op}"),
                Some(json!({"address":address,"mode":if op=="cancel"{"auto"}else{mode}})),
            )
        });
        let message = match result {
            Some(ref v) if v["ok"] == true && op == "cancel" => "Sign-in cancelled.".to_string(),
            Some(ref v) if v["ok"] == true && v["data"]["pendingUntil"].is_string() => {
                "Continue sign-in in the provider window.".to_string()
            }
            Some(ref v) if v["ok"] == true => "Connection updated.".to_string(),
            Some(v) => v["error"]["message"]
                .as_str()
                .unwrap_or("Could not refresh.")
                .replace('_', " "),
            None => "Gateway unavailable. Reload to check the last result.".into(),
        };
        let _ = out.send_blocking(Update::Notice(message));
        reload(out);
    });
}
pub fn manage(out: Sender<Update>, op: &'static str, args: Value) {
    thread::spawn(move || {
        let Some(client) = Client::local() else {
            let _ = out.send_blocking(Update::Offline);
            return;
        };
        let result = client.send(&format!("/api/gateway/{op}"), Some(args));
        let message = match result {
            Some(v) if v["ok"] == true && op == "refresh" => {
                format!("Tool list updated  ·  {} tools", v["data"]["toolCount"])
            }
            Some(v) if v["ok"] == true => "Access updated".to_string(),
            Some(v) => v["error"]["message"]
                .as_str()
                .unwrap_or("Action failed")
                .to_string(),
            None => "Connection interrupted. Reload before retrying.".to_string(),
        };
        let _ = out.send_blocking(Update::Notice(message));
        if let Some(data) = client.catalog() {
            let _ = out.send_blocking(Update::Catalog(data));
        }
    });
}
