//! An externally pinned installation ID separates private, one-time creation
//! from ordinary container startup. A replacement empty volume fails closed.
use super::{clients::private_write, daemon};
use crate::{config::Config, crypto::Vault, engine::LinkEngine, gateway::access, ids::sha256_hex};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    fs,
    path::{Path, PathBuf},
};

type Result<T> = std::result::Result<T, String>;

#[derive(clap::Subcommand, Debug)]
pub enum Action {
    /// Initialize an empty data volume exactly once
    Init,
    /// Pin an existing, activated installation after inspecting its databases
    Adopt,
    /// Verify identity, service registration and authenticated readiness
    Ready,
    /// Bind a replacement operator credential on a stopped service
    RotateControl {
        #[arg(long)]
        previous: PathBuf,
    },
}

#[derive(Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Identity {
    installation_id: String,
    workspace: String,
    vault_key_id: String,
    control_id: String,
}

pub(crate) fn secret(path: &Path) -> Result<String> {
    let m = path
        .symlink_metadata()
        .map_err(|_| "Missing mounted secret")?;
    if !m.is_file() || m.len() > 4098 {
        return Err("Invalid mounted secret".into());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if m.uid() != unsafe { libc::geteuid() } || m.mode() & 0o077 != 0 {
            return Err("Secrets must be private files owned by the service user".into());
        }
    }
    let value = fs::read_to_string(path).map_err(|_| "Cannot read mounted secret")?;
    Ok(value.trim_end_matches(['\r', '\n']).to_owned())
}
fn settings(c: &Config) -> Result<(Identity, Vault)> {
    let id = std::env::var("LINK_INSTALLATION_ID").map_err(|_| "Missing LINK_INSTALLATION_ID")?;
    if id.len() != 32 || !id.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err("Use a persistent 32-digit hexadecimal LINK_INSTALLATION_ID".into());
    }
    if c.public_origin.is_none() {
        return Err("Configure a trusted HTTPS proxy first".into());
    }
    if std::env::var_os("LINK_GATEWAY_TOKEN_FILE").is_none()
        && std::env::var_os("LINK_GATEWAY_TOKEN").is_none()
    {
        return Err("This installation requires an injected control credential".into());
    }
    let control = access::read_token(c)?.ok_or("Missing control credential")?;
    let key = c
        .encryption_key_hex
        .as_deref()
        .ok_or("Mount the original encryption key")?;
    if control.eq_ignore_ascii_case(key) {
        return Err("Use separate vault and control secrets".into());
    }
    let vault = Vault::from_hex(key).map_err(|_| "Missing or invalid encryption key")?;
    Ok((
        Identity {
            installation_id: id,
            workspace: String::new(),
            vault_key_id: sha256_hex(&vault.key),
            control_id: sha256_hex(control.as_bytes()),
        },
        vault,
    ))
}
fn workspace(c: &Config) -> Result<String> {
    if !c.db_path().symlink_metadata().is_ok_and(|m| m.is_file()) {
        return Err("Missing data volume or workspace database".into());
    }
    let db = rusqlite::Connection::open_with_flags(
        c.db_path(),
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    )
    .map_err(|_| "Cannot read installation database")?;
    db.query_row("SELECT id FROM workspace WHERE singleton=1", [], |r| {
        r.get(0)
    })
    .map_err(|_| "Missing shared workspace".into())
}
fn path(c: &Config) -> PathBuf {
    c.data_dir.join("installation.json")
}
fn recorded(c: &Config) -> Result<Identity> {
    let raw=secret(&path(c)).map_err(|_|"Missing installation marker. Verify the volume or use installation init on a new host.")?;
    serde_json::from_str(&raw).map_err(|_| "Invalid installation marker".into())
}
fn verify(c: &Config) -> Result<Identity> {
    let existing = recorded(c)?;
    let (mut expected, _) = settings(c)?;
    expected.workspace = workspace(c)?;
    if existing != expected {
        return Err("Wrong installation, volume or mounted credentials".into());
    }
    Ok(existing)
}
pub(super) fn check(c: &Config) -> Result<()> {
    if std::env::var_os("LINK_INSTALLATION_ID").is_some()
        || match path(c).symlink_metadata() {
            Ok(_) => true,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => false,
            Err(_) => return Err("Cannot check installation identity".into()),
        }
    {
        verify(c)?;
    }
    Ok(())
}
pub(super) async fn run(c: &Config, action: Action) -> Result<Value> {
    let (mut identity, vault) = settings(c)?;
    if matches!(action, Action::Ready) {
        let id = verify(c)?;
        let url = daemon::read_service_url(c).ok_or("No running gateway")?;
        if daemon::probe_running_daemon(c).await.is_none() {
            return Err("Gateway is not ready".into());
        }
        let res = access::client(c, &url)
            .await?
            .get(format!("{url}/v1/status"))
            .timeout(std::time::Duration::from_secs(3))
            .send()
            .await
            .map_err(|_| "Control endpoint unavailable")?;
        if !res.status().is_success() {
            return Err("Control credential rejected".into());
        }
        return Ok(
            json!({"ready":true,"installationId":id.installation_id,"workspace":id.workspace}),
        );
    }
    let _server = daemon::profile_lock(c)?;
    let _activity = crate::backup::activity(&c.data_dir)?;
    let exists = path(c).symlink_metadata().is_ok();
    match action {
        Action::Init => {
            if exists
                || c.db_path().symlink_metadata().is_ok()
                || c.key_file_path().exists()
                || fs::read_dir(c.app_db_dir())
                    .map_err(|_| "Check app storage")?
                    .next()
                    .is_some()
            {
                return Err("Refusing to initialize an existing installation".into());
            }
            access::protect(c)?;
            let e = LinkEngine::open(c.clone())?;
            let init = serde_json::from_value(json!({"action":"init"}))
                .map_err(|_| "Invalid workspace request")?;
            e.workspace_control(None, init)?;
        }
        Action::Adopt => {
            if exists {
                return Err("This volume already has an identity".into());
            }
            workspace(c)?;
            crate::backup::snapshot::verify(&c.data_dir, &vault)?;
            let _ = crate::keys::load(c)?;
            access::protect(c)?;
        }
        Action::RotateControl { previous } => {
            let mut prior = recorded(c)?;
            if prior.control_id != sha256_hex(secret(&previous)?.as_bytes()) {
                return Err("Previous operator credential does not match".into());
            }
            prior.control_id = identity.control_id.clone();
            identity.workspace = workspace(c)?;
            if prior != identity {
                return Err("Other installation properties changed".into());
            }
        }
        Action::Ready => unreachable!(),
    }
    identity.workspace = workspace(c)?;
    private_write(
        &path(c),
        &serde_json::to_vec(&identity).map_err(|_| "Invalid installation")?,
    )?;
    verify(c)?;
    Ok(json!({"workspace":identity.workspace,"installationId":identity.installation_id}))
}
