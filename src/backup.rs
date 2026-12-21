//! Offline recovery and short, coordinated snapshots. Credentials stay under
//! the original vault key. The archive has its own separately stored key.
mod archive;
pub(crate) mod snapshot;
use crate::{
    cli::{clients::private_write, daemon},
    config::Config,
    crypto::Vault,
    ids::sha256_hex,
};
use archive::{Input, Manifest};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    fs::{self, File},
    io::Write,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

type Result<T> = std::result::Result<T, String>;
fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}

#[derive(Debug, clap::Subcommand)]
pub enum Action {
    /// Create a new independent archive key. Keep this outside the installation.
    Keygen {
        #[arg(long)]
        key_file: PathBuf,
    },
    /// Wait for active writes, snapshot all SQLite databases, and resume service.
    Create {
        archive: PathBuf,
        #[arg(long)]
        key_file: PathBuf,
        /// Require a stopped service and fence the source for planned migration.
        #[arg(long)]
        handoff: bool,
    },
    /// Authenticate and summarize the encrypted inventory only.
    Inspect(Input),
    /// Restore into temporary storage and verify integrity and credential access.
    Verify {
        #[command(flatten)]
        input: Input,
        #[arg(long)]
        vault_key_file: Option<PathBuf>,
    },
    /// Prepare a previously nonexistent directory. Activation is always separate.
    Restore {
        #[command(flatten)]
        input: Input,
        #[arg(long)]
        vault_key_file: Option<PathBuf>,
        #[arg(long)]
        to: PathBuf,
    },
    /// Show whether the selected local installation is fenced or staged.
    Status,
    /// Activate a staged profile after checking the previous writer is offline.
    Activate {
        #[arg(long)]
        confirm: String,
        #[arg(long)]
        source_offline: bool,
    },
    /// Fence a stopped migration target and produce a return receipt.
    Retire {
        receipt: PathBuf,
        #[arg(long)]
        key_file: PathBuf,
    },
    /// Require a retirement receipt from the matching migration target.
    Rollback {
        receipt: PathBuf,
        #[arg(long)]
        key_file: PathBuf,
    },
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Fence {
    id: String,
    phase: String,
    handoff: bool,
    archive_key_id: String,
    vault_key_id: String,
}
impl Fence {
    fn file(c: &Config) -> PathBuf {
        c.data_dir.join("backup-state.json")
    }
    fn read(c: &Config) -> Result<Option<Self>> {
        let f = Self::file(c);
        if !exists(&f)? {
            return Ok(None);
        }
        let raw = private_data(&f)?;
        serde_json::from_slice(&raw)
            .map(Some)
            .map_err(|_| "Cannot validate backup state".into())
    }
    fn save(&self, c: &Config) -> Result<()> {
        private_write(&Self::file(c), &serde_json::to_vec(self).map_err(err)?)?;
        sync_dir(&c.data_dir)
    }
    fn public(&self) -> Value {
        json!({"id":self.id,"state":self.phase,"handoff":self.handoff})
    }
}

fn sync_dir(p: &Path) -> Result<()> {
    #[cfg(unix)]
    File::open(p).and_then(|d| d.sync_all()).map_err(err)?;
    #[cfg(not(unix))]
    let _ = p;
    Ok(())
}
fn exists(p: &Path) -> Result<bool> {
    match p.symlink_metadata() {
        Ok(_) => Ok(true),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(err(e)),
    }
}
fn private_data(p: &Path) -> Result<Vec<u8>> {
    let m = p.symlink_metadata().map_err(|_| "Missing protected file")?;
    if !m.is_file() || m.len() > 32768 {
        return Err("Expected a small regular protected file".into());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if m.mode() & 0o077 != 0 || m.uid() != unsafe { libc::geteuid() } || m.nlink() != 1 {
            return Err("Expected a private, user-owned file (0600)".into());
        }
    }
    fs::read(p).map_err(err)
}
fn new_file(p: &Path, bytes: &[u8]) -> Result<()> {
    let mut open = fs::OpenOptions::new();
    open.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        open.mode(0o600);
    }
    let mut file = open.open(p).map_err(err)?;
    file.write_all(bytes)
        .and_then(|_| file.sync_all())
        .map_err(err)?;
    sync_dir(parent(p))
}
fn parent(p: &Path) -> &Path {
    p.parent()
        .filter(|s| !s.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."))
}
fn key_id(v: &Vault) -> String {
    sha256_hex(&v.key)
}
fn key(p: &Path) -> Result<Vault> {
    let raw = private_data(p)?;
    Vault::from_hex(std::str::from_utf8(&raw).map_err(|_| "Invalid archive key")?).map_err(err)
}
fn recover_key(c: &Config, file: Option<&Path>) -> Result<(Vault, bool)> {
    if let Some(s) = &c.encryption_key_hex {
        if file.is_some() {
            return Err("Choose either the environment vault key or --vault-key-file".into());
        }
        return Ok((Vault::from_hex(s).map_err(err)?, false));
    }
    let raw =
        private_data(file.ok_or("Supply the original --vault-key-file or LINK_ENCRYPTION_KEY")?)?;
    let data: Value =
        serde_json::from_slice(&raw).map_err(|_| "Expected the original keys.json")?;
    Ok((
        Vault::from_hex(data["encryptionKey"].as_str().ok_or("Missing vault key")?).map_err(err)?,
        true,
    ))
}

fn lock_file(dir: &Path) -> Result<File> {
    let mut opts = fs::OpenOptions::new();
    opts.read(true).write(true).create(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.custom_flags(libc::O_NOFOLLOW).mode(0o600);
    }
    opts.open(dir.join("snapshot.lock")).map_err(err)
}
pub(crate) fn key_activity(dir: &Path) -> Result<File> {
    let f = lock_file(dir)?;
    f.try_lock_shared()
        .map_err(|_| "A snapshot is in progress. Retry shortly")?;
    Ok(f)
}
pub(crate) fn activity(dir: &Path) -> Result<File> {
    let f = key_activity(dir)?;
    let path = dir.join("backup-state.json");
    if exists(&path)? {
        let state: Fence =
            serde_json::from_slice(&private_data(&path)?).map_err(|_| "Invalid recovery marker")?;
        if state.phase != "active" {
            return Err("This installation is fenced. Review mlink backup status".into());
        }
    }
    Ok(f)
}
fn exclusive(c: &Config) -> Result<File> {
    let file = lock_file(&c.data_dir)?;
    let start = Instant::now();
    loop {
        match file.try_lock() {
            Ok(()) => return Ok(file),
            Err(std::fs::TryLockError::WouldBlock) if start.elapsed() < Duration::from_secs(15) => {
                std::thread::sleep(Duration::from_millis(20))
            }
            Err(_) => {
                return Err(
                    "Profile is busy. Finish active operations and retry the backup".into(),
                );
            }
        }
    }
}
fn require_source(c: &Config) -> Result<()> {
    if !c.db_path().symlink_metadata().is_ok_and(|m| m.is_file()) {
        return Err("No local installation found".into());
    }
    Ok(())
}
pub(crate) fn expected_key(c: &Config) -> Result<Option<String>> {
    let Some(f) = Fence::read(c)? else {
        return Ok(None);
    };
    if c.encryption_key_hex.is_none()
        && !c.key_file_path().is_file()
        && !c.data_dir.join("keychain.id").is_file()
    {
        return Err("The restored vault key is missing. Supply the original key.".into());
    }
    Ok(Some(f.vault_key_id))
}
fn installed_key(c: &Config) -> Result<(Vault, &'static str)> {
    if c.encryption_key_hex.is_none()
        && !c.key_file_path().is_file()
        && !c.data_dir.join("keychain.id").is_file()
    {
        return Err("Restore the existing vault key first".into());
    }
    if c.key_file_path().exists() && c.encryption_key_hex.is_none() {
        private_data(&c.key_file_path())?;
    }
    crate::keys::load(c)
}
fn staging(parent: &Path) -> Result<tempfile::TempDir> {
    let mut b = tempfile::Builder::new();
    b.prefix(".link-recovery-");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        b.permissions(fs::Permissions::from_mode(0o700));
    }
    b.tempdir_in(parent).map_err(err)
}

pub fn run(c: &Config, action: Action) -> Result<Value> {
    match action {
        Action::Keygen { key_file } => {
            new_file(
                &key_file,
                hex::encode(rand::random::<[u8; 32]>()).as_bytes(),
            )?;
            Ok(json!({"created":true}))
        }
        Action::Create {
            archive,
            key_file,
            handoff,
        } => create(c, &archive, &key_file, handoff),
        Action::Inspect(input) => {
            let (_, info, _) = archive::open(&input)?;
            Ok(info.public())
        }
        Action::Verify {
            input,
            vault_key_file,
        } => restore(c, input, vault_key_file.as_deref(), None),
        Action::Restore {
            input,
            vault_key_file,
            to,
        } => restore(c, input, vault_key_file.as_deref(), Some(&to)),
        Action::Status => Ok(Fence::read(c)?.map_or(json!({"state":"unfenced"}), |f| f.public())),
        control => transition(c, control),
    }
}

fn create(c: &Config, path: &Path, key_file: &Path, handoff: bool) -> Result<Value> {
    let start = Instant::now();
    require_source(c)?;
    if exists(path)? {
        return Err("Choose a new archive path".into());
    }
    let archive_key = key(key_file)?;
    let work = staging(parent(path))?;
    let _server = if handoff {
        Some(daemon::profile_lock(c)?)
    } else {
        None
    };
    let locked = exclusive(c)?;
    let old = Fence::read(c)?;
    if old.as_ref().is_some_and(|f| f.phase != "active") {
        return Err("Fenced installation".into());
    }
    let (vault, backend) = installed_key(c)?;
    if vault.key == archive_key.key {
        return Err("Use a distinct archive encryption key".into());
    }
    if old
        .as_ref()
        .is_some_and(|f| f.vault_key_id != key_id(&vault))
    {
        return Err("Unexpected vault key".into());
    }
    let files = snapshot::capture(c, work.path())?;
    let pause = start.elapsed().as_millis();
    // Ordinary backups release writers as soon as the consistent copies exist.
    let lock = if handoff {
        Some(locked)
    } else {
        drop(locked);
        None
    };
    let count = snapshot::verify(work.path(), &vault)?;
    let manifest = Manifest::build(work.path(), files, &vault, backend, handoff)?;
    if handoff {
        Fence {
            id: manifest.id.clone(),
            phase: "source-fenced".into(),
            handoff: true,
            archive_key_id: key_id(&archive_key),
            vault_key_id: key_id(&vault),
        }
        .save(c)?;
    }
    if let Err(e) = manifest.write(work.path(), path, &archive_key) {
        // Never unfreeze after a possibly successful publication.
        if handoff && !exists(path)? {
            if let Some(prior) = old {
                prior.save(c)?
            } else {
                fs::remove_file(Fence::file(c)).map_err(err)?;
            }
        }
        return Err(e);
    }
    drop(lock);
    let mut result = manifest.public();
    result["elapsedMs"] = json!(start.elapsed().as_millis());
    result["snapshotMs"] = json!(pause);
    result["credentials"] = json!(count);
    result["integrity"] = json!("ok");
    Ok(result)
}

fn restore(
    c: &Config,
    input: Input,
    vault_file: Option<&Path>,
    to: Option<&Path>,
) -> Result<Value> {
    let (handle, manifest, archive_key) = archive::open(&input)?;
    let (vault, write_key) = recover_key(c, vault_file)?;
    if key_id(&vault) != manifest.vault_key_id {
        return Err("Incorrect installation vault key".into());
    }
    if let Some(dest) = to
        && exists(dest)?
    {
        return Err("Choose a new directory. An existing installation is never replaced.".into());
    }
    let scratch = staging(parent(to.unwrap_or(&input.archive)))?;
    let dir = scratch.path();
    manifest.extract(handle, dir, &archive_key)?;
    let count = snapshot::verify(dir, &vault)?;
    let mut result = manifest.public();
    result["integrity"] = json!("ok");
    result["credentials"] = json!(count);
    if let Some(dest) = to {
        snapshot::invalidate(dir)?;
        if snapshot::verify(dir, &vault)? != count {
            return Err("Credential inventory changed".into());
        }
        let cfg = c.clone().with_data_dir(dir);
        if write_key {
            new_file(
                &cfg.key_file_path(),
                json!({"encryptionKey":hex::encode(vault.key)})
                    .to_string()
                    .as_bytes(),
            )?;
        }
        let f = Fence {
            id: manifest.id,
            phase: "staged".into(),
            handoff: manifest.handoff,
            archive_key_id: key_id(&archive_key),
            vault_key_id: key_id(&vault),
        };
        f.save(&cfg)?;
        if exists(dest)? {
            return Err("Destination appeared during recovery".into());
        }
        fs::rename(dir, dest).map_err(err)?;
        let _ = scratch.keep();
        sync_dir(parent(dest))?;
        result["state"] = json!("staged");
        result["schedules"] = json!("disabled");
        result["devices"] = json!("revoked");
    }
    Ok(result)
}

fn transition(c: &Config, action: Action) -> Result<Value> {
    require_source(c)?;
    let _server = daemon::profile_lock(c)?;
    let _lock = exclusive(c)?;
    let mut f = Fence::read(c)?.ok_or("No handoff for this installation")?;
    match action {
        Action::Activate {
            confirm,
            source_offline,
        } if f.phase == "staged" => {
            if confirm != f.id || (!f.handoff && !source_offline) {
                return Err("Confirm the backup ID. For disaster recovery, fence the old writer before passing --source-offline.".into());
            }
            let (vault, _) = installed_key(c)?;
            if key_id(&vault) != f.vault_key_id {
                return Err("Incorrect installation vault key".into());
            }
            snapshot::verify(&c.data_dir, &vault)?;
            f.phase = "active".into();
            f.save(c)?;
        }
        Action::Retire { receipt, key_file }
            if f.handoff && matches!(f.phase.as_str(), "active" | "staged" | "retired") =>
        {
            let k = key(&key_file)?;
            if f.archive_key_id != key_id(&k) || exists(&receipt)? {
                return Err("Wrong handoff key or receipt path already exists".into());
            }
            let proof = k
                .encrypt("mlink-retirement-v1", f.id.as_bytes())
                .map_err(err)?;
            f.phase = "retired".into();
            f.save(c)?;
            new_file(&receipt, &proof)?;
        }
        Action::Rollback { receipt, key_file } if f.handoff && f.phase == "source-fenced" => {
            let k = key(&key_file)?;
            let id = k
                .decrypt("mlink-retirement-v1", &private_data(&receipt)?)
                .map_err(|_| "Invalid return receipt")?;
            if f.archive_key_id != key_id(&k) || id != f.id.as_bytes() {
                return Err("Receipt belongs to a different handoff".into());
            }
            let (v, _) = installed_key(c)?;
            if key_id(&v) != f.vault_key_id {
                return Err("Incorrect source key".into());
            }
            snapshot::verify(&c.data_dir, &v)?;
            f.phase = "active".into();
            f.handoff = false;
            f.save(c)?;
        }
        _ => return Err("This transition is not permitted for the current installation".into()),
    }
    Ok(f.public())
}
