//! Machine-local targets. A pinned device credential is never selected by URL
//! guessing and never falls back to ambient CLI or daemon credentials.
use super::{clients::private_write, skills::response};
use crate::{config::Config, crypto::Vault, ids::validate_slug};
use reqwest::{
    Client,
    header::{AUTHORIZATION, HeaderMap, HeaderValue},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{collections::BTreeMap, fs, io::Read, path::PathBuf, time::Duration};

type Result<T> = std::result::Result<T, String>;
#[derive(clap::Subcommand, Debug)]
pub enum Action {
    /// Read a single-use pairing code from stdin. Use a private terminal.
    Add {
        name: String,
        url: String,
        #[arg(long)]
        device: String,
        #[arg(long)]
        ca_file: Option<PathBuf>,
    },
    List,
    Use {
        name: String,
    },
    Test {
        name: String,
    },
    Rotate {
        name: String,
    },
    #[command(alias = "logout")]
    Remove {
        name: String,
        #[arg(long)]
        revoke: bool,
    },
}

#[derive(Debug, Clone)]
pub(crate) struct Resolved {
    pub name: String,
    pub workspace: String,
    pub device_id: String,
    pub url: String,
    pub profile: String,
    pub client: Client,
}
#[derive(Deserialize, Serialize, Clone)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Remote {
    url: String,
    profile: String,
    device_id: String,
    workspace: String,
    credential: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    ca: Option<String>,
}
#[derive(Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Inventory {
    active: Option<String>,
    remotes: BTreeMap<String, Remote>,
}

fn origin(raw: &str) -> Result<String> {
    let url = url::Url::parse(raw).map_err(|_| "Invalid remote URL")?;
    let base = url.origin().ascii_serialization();
    if url.scheme() != "https" || !(raw == base || raw == format!("{base}/")) {
        return Err("Specify only a canonical HTTPS origin".into());
    }
    Ok(base)
}
fn http(ca: Option<&str>, token: Option<&str>) -> Result<Client> {
    let mut b = Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(320))
        .no_proxy()
        .connect_timeout(Duration::from_secs(8));
    if let Some(pem) = ca {
        if !pem.starts_with("-----BEGIN CERTIFICATE-----") || pem.contains("PRIVATE KEY") {
            return Err("Expected a public CA certificate".into());
        }
        b = b.add_root_certificate(
            reqwest::Certificate::from_pem(pem.as_bytes()).map_err(|_| "Invalid CA file")?,
        );
    }
    if let Some(raw) = token {
        if !raw.starts_with("device_") {
            return Err("Only paired devices may use a named remote".into());
        }
        let mut value = HeaderValue::from_str(&format!("Bearer {raw}"))
            .map_err(|_| "Invalid device credential")?;
        value.set_sensitive(true);
        let mut h = HeaderMap::new();
        h.insert(AUTHORIZATION, value);
        b = b.default_headers(h);
    }
    b.build().map_err(|_| "Remote client unavailable".into())
}
fn folder(config: &Config) -> PathBuf {
    config.data_dir.join("client")
}
fn store(config: &Config) -> Result<Vault> {
    let mut c = config.clone().with_data_dir(folder(config));
    c.ensure_dirs().map_err(|e| e.to_string())?;
    c.encryption_key_hex = None;
    if c.key_storage == "auto" {
        c.key_storage = "os".into()
    }
    if c.key_storage == "file" && c.key_file_path().exists() {
        private(&c.key_file_path())?;
    }
    crate::keys::load(&c).map(|v| v.0)
}
fn private(path: &std::path::Path) -> Result<()> {
    let m = path.symlink_metadata().map_err(|_| "Missing client file")?;
    if !m.is_file() || m.len() > 2 * 1024 * 1024 {
        return Err("Invalid client file".into());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if m.mode() & 0o077 != 0 || m.uid() != unsafe { libc::geteuid() } {
            return Err("Client files must be private".into());
        }
    }
    Ok(())
}
impl Inventory {
    fn open(c: &Config) -> Result<Self> {
        let path = folder(c).join("remotes.json");
        if let Err(e) = path.symlink_metadata()
            && e.kind() == std::io::ErrorKind::NotFound
        {
            return Ok(Self::default());
        }
        private(&path)?;
        serde_json::from_slice(&fs::read(&path).map_err(|_| "Cannot open remote settings")?)
            .map_err(|_| "Invalid remote settings. Refusing fallback.".into())
    }
    fn save(&self, c: &Config) -> Result<()> {
        private_write(
            &folder(c).join("remotes.json"),
            &serde_json::to_vec_pretty(self).map_err(|_| "Invalid remote")?,
        )
    }
    fn get(&self, name: &str) -> Result<&Remote> {
        self.remotes
            .get(name)
            .ok_or_else(|| "Unknown remote. Use mlink remote list".into())
    }
}
impl Remote {
    fn associated(&self, name: &str) -> String {
        format!("remote:{name}:{}", json!(self))
    }
    fn file(&self, c: &Config) -> Result<PathBuf> {
        if self.credential.len() != 32 || !self.credential.bytes().all(|v| v.is_ascii_hexdigit()) {
            return Err("Invalid remote reference".into());
        }
        Ok(folder(c).join(format!("{}.sealed", self.credential)))
    }
    fn save(&self, c: &Config, name: &str, token: &str) -> Result<()> {
        let data = store(c)?
            .encrypt(&self.associated(name), token.as_bytes())
            .map_err(|_| "Cannot seal device")?;
        private_write(&self.file(c)?, &data)
    }
    fn client(&self, c: &Config, name: &str) -> Result<Client> {
        origin(&self.url)?;
        let path = self.file(c)?;
        private(&path)?;
        let raw = store(c)?
            .decrypt(
                &self.associated(name),
                &fs::read(path).map_err(|_| "Read device credential")?,
            )
            .map_err(|_| "Remote binding changed or locked")?;
        http(
            self.ca.as_deref(),
            Some(std::str::from_utf8(&raw).map_err(|_| "Bad device key")?),
        )
    }
    async fn test(&self, client: &Client) -> Result<Value> {
        let me = response(
            client
                .get(format!("{}/v1/me", self.url))
                .timeout(Duration::from_secs(10)),
        )
        .await?;
        if me["deviceId"] != self.device_id
            || me["workspace"] != self.workspace
            || me["profile"] != self.profile
        {
            return Err("Device or workspace identity changed. Pair again.".into());
        }
        let req = json!({"jsonrpc":"2.0","id":1,"method":"tools/list","params":{"_meta":crate::mcp::modern::meta()}});
        let inventory = response(
            client
                .post(format!("{}/mcp/{}", self.url, self.profile))
                .headers(crate::mcp::modern::headers(&req)?)
                .header("x-link-source", "installer")
                .header("accept", "application/json, text/event-stream")
                .json(&req)
                .timeout(Duration::from_secs(12)),
        )
        .await?;
        if !inventory["result"]["tools"].is_array() {
            return Err("MCP capability check failed".into());
        }
        Ok(me)
    }
}
/// Read the switcher without selecting a target, opening its vault or taking a write lock.
pub(crate) fn choices(c: &Config) -> Result<Vec<(String, String)>> {
    Ok(Inventory::open(c)?
        .remotes
        .into_iter()
        .map(|(name, remote)| (name, remote.profile))
        .collect())
}

pub(crate) fn resolve(c: &Config, selected: Option<&str>) -> Result<Option<Resolved>> {
    if selected == Some("local") {
        return Ok(None);
    }
    let list = Inventory::open(c)?;
    let Some(name) = selected.or(list.active.as_deref()) else {
        return Ok(None);
    };
    let remote = list.get(name)?;
    Ok(Some(Resolved {
        name: name.into(),
        workspace: remote.workspace.clone(),
        device_id: remote.device_id.clone(),
        url: remote.url.clone(),
        profile: remote.profile.clone(),
        client: remote.client(c, name)?,
    }))
}

pub async fn manage(c: &Config, action: Action) -> Result<Value> {
    manage_with_code(c, action, None).await
}
pub(crate) async fn pair(c: &Config, body: &Value) -> Result<Value> {
    let value = |k: &str| {
        body[k]
            .as_str()
            .filter(|v| !v.is_empty())
            .map(str::to_owned)
            .ok_or("Missing pairing field")
    };
    let ca_file = body["caFile"]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(PathBuf::from);
    if let Some(path) = &ca_file
        && (!path.is_absolute()
            || !path
                .metadata()
                .is_ok_and(|m| m.is_file() && m.len() <= 65536))
    {
        return Err("Choose an absolute path to a public CA certificate of at most 64 KiB.".into());
    }
    let command = Action::Add {
        name: value("name")?,
        url: value("url")?,
        device: value("device")?,
        ca_file,
    };
    manage_with_code(c, command, Some(value("invite")?)).await
}
async fn manage_with_code(c: &Config, action: Action, supplied: Option<String>) -> Result<Value> {
    let local = c.clone().with_data_dir(folder(c));
    let _guard = super::daemon::profile_lock(&local)?;
    let mut list = Inventory::open(c)?;
    let out = match action {
        Action::List => {
            return Ok(
                json!({"active":list.active,"remotes":list.remotes.iter().map(|(n,r)|json!({"name":n,"url":r.url,"profile":r.profile,"deviceId":r.device_id})).collect::<Vec<_>>()}),
            );
        }
        Action::Add {
            name,
            url,
            device,
            ca_file,
        } => {
            if name == "local"
                || !validate_slug(&name)
                || !validate_slug(&device)
                || list.remotes.contains_key(&name)
            {
                return Err("Choose a new remote slug and device name".into());
            }
            let url = origin(&url)?;
            let ca = ca_file
                .map(|p| fs::read_to_string(p).map_err(|_| "Cannot read CA certificate"))
                .transpose()?;
            if ca.as_ref().is_some_and(|s| s.len() > 65536) {
                return Err("Certificate too large".into());
            }
            let client = http(ca.as_deref(), None)?;
            store(c)?;
            eprintln!("Pairing device {device} with {url} as {name}");
            let raw = if let Some(raw) = supplied {
                raw
            } else {
                let mut input = String::new();
                std::io::stdin()
                    .take(512)
                    .read_to_string(&mut input)
                    .map_err(|_| "Read a pairing code from stdin")?;
                input
            };
            let code = raw.trim();
            if !code.starts_with("invite_") || code.len() > 160 {
                return Err("Expected a single-use pairing code on stdin".into());
            }
            let v = response(
                client
                    .post(format!("{url}/v1/pair"))
                    .json(&json!({"invite":code,"device":device}))
                    .timeout(Duration::from_secs(12)),
            )
            .await?;
            let field = |k: &str| {
                v["caller"][k]
                    .as_str()
                    .map(str::to_owned)
                    .ok_or("Missing caller field")
            };
            let record = Remote {
                url,
                profile: field("profile")?,
                device_id: field("deviceId")?,
                workspace: field("workspace")?,
                credential: hex::encode(rand::random::<[u8; 16]>()),
                ca,
            };
            if !validate_slug(&record.profile) {
                return Err("Invalid remote profile".into());
            }
            let token = v["token"].as_str().ok_or("Missing device")?;
            let identity = record
                .test(&http(record.ca.as_deref(), Some(token))?)
                .await?;
            record.save(c, &name, token)?;
            list.remotes.insert(name, record);
            identity
        }
        Action::Use { name } if name == "local" => {
            list.active = None;
            json!({"active":"local"})
        }
        Action::Use { name } => {
            let r = list.get(&name)?;
            let identity = r.test(&r.client(c, &name)?).await?;
            list.active = Some(name);
            identity
        }
        Action::Test { name } => {
            let r = list.get(&name)?;
            return r.test(&r.client(c, &name)?).await;
        }
        Action::Rotate { name } => {
            let r = list.get(&name)?;
            let client = r.client(c, &name)?;
            r.test(&client).await?;
            let v = response(
                client
                    .post(format!("{}/v1/device", r.url))
                    .json(&json!({"action":"rotate"})),
            )
            .await?;
            let value = v["token"]
                .as_str()
                .ok_or("Device rotation requires re-pairing")?;
            r.save(c, &name, value)?;
            r.test(&r.client(c, &name)?).await?;
            return Ok(json!({"rotated":true,"name":name,"deviceId":r.device_id}));
        }
        Action::Remove { name, revoke } => {
            let r = list.get(&name)?;
            if revoke {
                let client = r.client(c, &name)?;
                let result = response(
                    client
                        .post(format!("{}/v1/device", r.url))
                        .json(&json!({"action":"revoke"})),
                )
                .await?;
                if result["revoked"] != true {
                    return Err("Device revocation not verified".into());
                }
            }
            let path = r.file(c)?;
            list.remotes.remove(&name);
            if list.active.as_deref() == Some(name.as_str()) {
                list.active = None
            }
            list.save(c)?;
            if path.try_exists().map_err(|e| e.to_string())? {
                fs::remove_file(path).map_err(|_| "Remove the protected client record manually")?
            }
            return Ok(json!({"removed":name,"revoked":revoke}));
        }
    };
    list.save(c)?;
    Ok(out)
}
