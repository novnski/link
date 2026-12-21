//! Profile-specific native key storage. Never replace a missing key for an existing vault.
use crate::{config::Config, crypto::Vault, db::Database, ids::sha256_hex};
use serde_json::{Value, json};
use std::fs;
const LOCKED: &str = "OS keychain unavailable or locked. Unlock it or configure a file-backed profile with LINK_KEY_STORAGE=file.";
fn account(c: &Config) -> Result<String, String> {
    let path = c
        .data_dir
        .canonicalize()
        .map_err(|_| "Cannot resolve profile directory")?;
    Ok(sha256_hex(path.to_string_lossy().as_bytes()))
}
#[cfg(any(target_os = "macos", windows))]
fn native(id: &str, set: Option<&str>) -> Result<Option<String>, String> {
    let entry = keyring::Entry::new("link.vault", id).map_err(|_| LOCKED)?;
    if let Some(s) = set {
        entry.set_password(s).map_err(|_| LOCKED)?;
    }
    match entry.get_password() {
        Ok(v) => Ok(Some(v)),
        Err(keyring::Error::NoEntry) => Ok(None),
        Err(_) => Err(LOCKED.into()),
    }
}
#[cfg(not(any(target_os = "macos", windows)))]
fn native(id: &str, set: Option<&str>) -> Result<Option<String>, String> {
    use std::{
        io::Write,
        process::{Command, Stdio},
    };
    if std::env::var_os("DBUS_SESSION_BUS_ADDRESS").is_none() {
        return Err(LOCKED.into());
    }
    let cmd = || {
        let mut cmd = Command::new("/usr/bin/secret-tool");
        cmd.env_remove("LINK_GATEWAY_TOKEN")
            .env_remove("LINK_GATEWAY_TOKEN_FILE")
            .env_remove("LINK_ENCRYPTION_KEY")
            .env_remove("LINK_SERVER_TOKEN");
        cmd
    };
    if let Some(s) = set {
        let mut child = cmd()
            .args([
                "store",
                "--label=Link profile key",
                "service",
                "link.vault",
                "account",
                id,
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|_| LOCKED)?;
        child
            .stdin
            .take()
            .ok_or(LOCKED)?
            .write_all(s.as_bytes())
            .map_err(|_| LOCKED)?;
        if !child.wait().map_err(|_| LOCKED)?.success() {
            return Err(LOCKED.into());
        }
    }
    let result = cmd()
        .args(["lookup", "service", "link.vault", "account", id])
        .output()
        .map_err(|_| LOCKED)?;
    if result.status.success() {
        Ok(Some(
            String::from_utf8_lossy(&result.stdout).trim().to_owned(),
        ))
    } else if result.stderr.is_empty() {
        Ok(None)
    } else {
        Err(LOCKED.into())
    }
}
fn marker(c: &Config) -> std::path::PathBuf {
    c.data_dir.join("keychain.id")
}
fn file(c: &Config) -> Result<Vault, String> {
    Vault::load_or_create(&c.key_file_path(), None)
        .map_err(|_| "Cannot open profile key file".into())
}
fn fingerprint(v: &Vault) -> String {
    sha256_hex(&v.key)[..16].to_owned()
}
fn install(c: &Config, v: &Vault) -> Result<(), String> {
    let id = account(c)?;
    let value = hex::encode(v.key);
    if native(&id, None)?.is_some_and(|old| old != value) {
        return Err(
            "A different key already exists for this profile. Restore the matching profile first."
                .into(),
        );
    }
    if native(&id, Some(&value))?.as_deref() != Some(&value) {
        return Err("Keychain verification failed".into());
    }
    crate::cli::clients::private_write(&marker(c), fingerprint(v).as_bytes())
}
pub fn load(c: &Config) -> Result<(Vault, &'static str), String> {
    let expected = crate::backup::expected_key(c)?;
    let (v, backend) = load_backend(c)?;
    if expected.is_some_and(|id| id != sha256_hex(&v.key)) {
        return Err("Incorrect key for restored profile".into());
    }
    Ok((v, backend))
}
fn load_backend(c: &Config) -> Result<(Vault, &'static str), String> {
    if let Some(s) = &c.encryption_key_hex {
        return Ok((Vault::from_hex(s).map_err(|e| e.to_string())?, "env"));
    }
    let mode = c.key_storage.as_str();
    if !matches!(mode, "auto" | "file" | "os") {
        return Err("Unknown key storage".into());
    }
    if mode == "file" || mode == "auto" && c.key_file_path().exists() && !marker(c).exists() {
        if marker(c).exists() && !c.key_file_path().exists() {
            return Err("Use mlink keys export-to-file first".into());
        }
        return Ok((file(c)?, "file"));
    }
    if mode == "os" && c.key_file_path().exists() && !marker(c).exists() {
        return Err("Run mlink keys migrate-to-keychain first".into());
    }
    let native_key = native(&account(c)?, None);
    let vault = match native_key {
        Ok(Some(s)) => Vault::from_hex(&s).map_err(|_| LOCKED)?,
        Err(_)
            if mode == "auto"
                && !marker(c).exists()
                && !cfg!(any(target_os = "macos", windows)) =>
        {
            return Ok((file(c)?, "file"));
        }
        Ok(None) if !marker(c).exists() => {
            let v =
                Vault::from_hex(&hex::encode(rand::random::<[u8; 32]>())).map_err(|_| LOCKED)?;
            install(c, &v)?;
            v
        }
        _ => return Err(LOCKED.into()),
    };
    if marker(c).exists()
        && fs::read_to_string(marker(c)).unwrap_or_default() != fingerprint(&vault)
    {
        return Err("Incorrect profile keychain entry".into());
    }
    Ok((vault, "keychain"))
}
pub fn manage(c: &Config, action: &str, keep: bool) -> Result<Value, String> {
    c.ensure_dirs().map_err(|e| e.to_string())?;
    let _lock = crate::cli::daemon::profile_lock(c)?;
    let _access = crate::backup::key_activity(&c.data_dir)?;
    let (mut vault, mut source) = load(c)?;
    if action != "status" {
        if source == "env" {
            return Err("Unset the environment key before migration".into());
        }
        if c.db_path().exists() {
            let db = Database::open(&c.db_path()).map_err(|e| e.to_string())?;
            let guard = db.lock();
            let mut q=guard.prepare("SELECT id,encrypted_credentials FROM accounts UNION ALL SELECT address,sealed FROM gateway_connections").map_err(|e|e.to_string())?;
            let mut rows = q.query([]).map_err(|e| e.to_string())?;
            while let Some(r) = rows.next().map_err(|e| e.to_string())? {
                vault
                    .decrypt(
                        &r.get::<_, String>(0).map_err(|_| LOCKED)?,
                        &r.get::<_, Vec<u8>>(1).map_err(|_| LOCKED)?,
                    )
                    .map_err(|_| "Existing data could not be decrypted. Migration aborted.")?;
            }
        }
        match action {
            "migrate-to-keychain" => {
                install(c, &vault)?;
                source = "keychain";
                if !keep && c.key_file_path().exists() {
                    fs::remove_file(c.key_file_path()).map_err(|e| e.to_string())?;
                }
            }
            "export-to-file" => {
                if c.key_file_path().exists() && file(c)?.key != vault.key {
                    return Err("Conflicting keys.json".into());
                }
                crate::cli::clients::private_write(
                    &c.key_file_path(),
                    json!({"encryptionKey":hex::encode(vault.key)})
                        .to_string()
                        .as_bytes(),
                )?;
                vault = file(c)?;
                if marker(c).exists() {
                    fs::remove_file(marker(c)).map_err(|e| e.to_string())?;
                }
                source = "file";
            }
            _ => return Err("Invalid key operation".into()),
        }
    }
    Ok(
        json!({"backend":source,"fingerprint":fingerprint(&vault),"canMigrate":source=="file","profile":account(c)?}),
    )
}
