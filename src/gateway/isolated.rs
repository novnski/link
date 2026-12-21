//! Only the operator's local companion may start a shared command provider.
//! The gateway never receives a container runtime socket or a command to run.
use super::*;
use crate::ids::sha256_hex;
use rusqlite::params;
use std::path::{Component, Path};

fn digest(v: &str) -> bool {
    v.len() == 64
        && v.bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
}

pub(super) fn validate(scope: &Value, profile: &Path) -> Result<()> {
    let map = scope.as_object().ok_or("invalid_isolation_manifest")?;
    let simple = |k: &str| {
        scope[k].as_str().is_some_and(|v| {
            !v.is_empty()
                && v.len() <= 128
                && v.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"._-/".contains(&b))
        })
    };
    if map.len() != 9
        || scope["mode"] != "container"
        || !simple("package")
        || !simple("source")
        || !simple("version")
        || !scope["image"]
            .as_str()
            .and_then(|s| s.strip_prefix("sha256:"))
            .is_some_and(digest)
        || scope["scan"] != "passed"
        || scope["destinations"] != json!([])
        || !scope["readSha256"].as_str().is_some_and(digest)
    {
        return Err("invalid_isolation_manifest".into());
    }
    let path = Path::new(scope["readFile"].as_str().ok_or("invalid_provider_input")?);
    let profile = profile.canonicalize().map_err(|_| "invalid_profile_path")?;
    if !path.is_absolute()
        || path.components().any(|c| matches!(c, Component::ParentDir))
        || path.starts_with(&profile)
        || path
            .canonicalize()
            .is_ok_and(|p| p != path || p.starts_with(&profile))
        || path.as_os_str().len() > 1024
    {
        return Err("invalid_provider_input".into());
    }
    Ok(())
}

fn revision(c: &Connection, id: &str, cfg: &Value) -> String {
    sha256_hex(
        json!(["isolated-stdio-v1", id, c.address, c.generation, cfg])
            .to_string()
            .as_bytes(),
    )
}

impl LinkEngine {
    pub(crate) fn requires_isolated_stdio(&self) -> bool {
        self.config.public_origin.is_some()
            || self.actor.is_some()
            || !matches!(self.config.host.as_str(), "127.0.0.1" | "::1" | "localhost")
    }

    pub(super) fn review_isolated(
        &self,
        c: &Connection,
        app_id: &str,
        confirm: &Value,
    ) -> Result<Value> {
        if self.actor.is_some()
            || self.scope.is_some()
            || c.transport != "stdio"
            || c.receipt["processScope"] != "Container"
        {
            return Err("local_provider_review_required".into());
        }
        let private = self.secret_for(c)?;
        let scope = &private.config["processScope"];
        validate(scope, &self.config.data_dir)?;
        let rev = revision(c, app_id, &private.config);
        let mut approved = c.receipt["approvedRevision"] == rev;
        if !confirm.is_null() {
            if confirm != &rev {
                return Err("review_revision_mismatch".into());
            }
            let mut record = c.clone();
            record.receipt["approvedRevision"] = json!(rev);
            let mut db = self.db.lock();
            let tx = db.transaction().map_err(err)?;
            if tx.execute("UPDATE gateway_connections SET public=? WHERE address=? AND generation=? AND app_id=?",
                params![serde_json::to_string(&record).map_err(err)?, c.address,c.generation,app_id]).map_err(err)? !=1 {
                return Err("connection_changed".into())
            }
            crate::audit::change(&tx, None, "provider", "review")?;
            tx.commit().map_err(err)?;
            drop(db);
            self.gateway.sessions.invalidate(&c.address);
            self.gateway.auth.changed();
            approved = true;
        }
        Ok(
            json!({"address":c.address,"revision":rev,"state":if approved{"approved"}else{"quarantined"},"scope":scope,
            "runtime":{"uid":65532,"network":"none","readOnly":true,"memoryMiB":96,"pids":24,"cpu":0.5,"input":"/input/approved.txt"}}),
        )
    }

    /// Recheck the reviewed generation under the wire's lock, even when it is warm.
    pub(super) fn provider_guard(&self, c: &Connection, secret: &PrivateConnection) -> Result<()> {
        if c.transport != "stdio" {
            return Ok(());
        }
        if secret.config["processScope"]["mode"] != "container" {
            if self.requires_isolated_stdio() {
                return Err("shared_stdio_requires_isolation".into());
            }
            return Ok(());
        }
        let (id,approved):(String,Option<String>)=self.db.lock().query_row(
         "SELECT app_id,json_extract(public,'$.receipt.approvedRevision') FROM gateway_connections WHERE address=? AND generation=?",
         params![c.address,c.generation],|r|Ok((r.get(0)?,r.get(1)?))).map_err(|_|"connection_changed")?;
        if approved.as_deref() != Some(&revision(c, &id, &secret.config))
            || secret.grant.is_some()
            || !secret.values.is_empty()
            || secret.helper.is_some()
        {
            return Err("provider_review_required".into());
        }
        Ok(())
    }
}

#[cfg(unix)]
pub(super) async fn connect(slug: &str, scope: &Value) -> Result<tokio::net::UnixStream> {
    use std::os::unix::fs::{FileTypeExt, MetadataExt};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let fail = "isolated_provider_unavailable";
    if !crate::ids::validate_slug(slug) {
        return Err(fail.into());
    }
    let dir = std::path::PathBuf::from(std::env::var_os("LINK_PROVIDER_DIR").ok_or(fail)?);
    let socket = dir.join(format!("{slug}.sock"));
    for path in [&dir, &socket] {
        let md = path.symlink_metadata().map_err(|_| fail)?;
        if !dir.is_absolute()
            || md.uid() != unsafe { libc::geteuid() }
            || md.mode() & 0o077 != 0
            || (path == &dir && !md.is_dir())
            || (path == &socket && !md.file_type().is_socket())
        {
            return Err(fail.into());
        }
    }
    let mut peer = tokio::net::UnixStream::connect(socket)
        .await
        .map_err(|_| fail)?;
    let mut data = serde_json::to_vec(scope).map_err(err)?;
    data.push(b'\n');
    peer.write_all(&data).await.map_err(|_| fail)?;
    match peer.read_u8().await.map_err(|_| fail)? {
        b'+' => Ok(peer),
        b'!' => Err("provider_manifest_mismatch".into()),
        b'?' => Err("provider_input_changed".into()),
        _ => Err(fail.into()),
    }
}
