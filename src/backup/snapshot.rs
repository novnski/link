use super::*;
use rusqlite::{Connection, DatabaseName, OpenFlags};

fn source(path: &Path) -> Result<Connection> {
    if !path.symlink_metadata().map_err(err)?.is_file() {
        return Err("Unsafe database path".into());
    }
    let db = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY).map_err(err)?;
    db.execute_batch("PRAGMA trusted_schema=OFF; PRAGMA query_only=ON;")
        .map_err(err)?;
    Ok(db)
}
fn databases(dir: &Path) -> Result<Vec<String>> {
    let path = dir.join("app_dbs");
    if !path.symlink_metadata().map_err(err)?.is_dir() {
        return Err("Missing app database directory".into());
    }
    let mut names = vec![];
    for f in fs::read_dir(&path).map_err(err)? {
        let entry = f.map_err(err)?;
        let name = entry
            .file_name()
            .into_string()
            .map_err(|_| "Unrecognized database name")?;
        if !entry.file_type().map_err(err)?.is_file() {
            return Err("Unexpected database directory entry".into());
        }
        if archive::app(&name) {
            names.push(format!("app_dbs/{name}"));
        } else if !["-wal", "-shm", "-journal"].iter().any(|s| {
            name.strip_suffix(s)
                .is_some_and(|p| archive::app(p) && path.join(p).is_file())
        }) {
            return Err("Unrecognized file in app_dbs. Preserve it separately and retry.".into());
        }
    }
    names.sort();
    names.insert(0, "link.db".into());
    Ok(names)
}
fn options(dir: &Path) -> Result<Option<Vec<u8>>> {
    let p = dir.join("profile.json");
    if !exists(&p)? {
        return Ok(None);
    }
    let original = private_data(&p)?;
    let v: Value = serde_json::from_slice(&original).map_err(|_| "Invalid profile settings")?;
    let fields = v.as_object().ok_or("Invalid profile settings")?;
    for (name, value) in fields {
        let ok = match name.as_str() {
            "tool_mode" => matches!(value.as_str(), Some("codemode" | "direct" | "per-app")),
            "direct_max_tools" | "max_result_bytes" => value.is_u64(),
            _ => false,
        };
        if !ok {
            return Err("Unsupported setting in profile.json. Preserve it separately.".into());
        }
    }
    Ok(Some(original))
}
/// Take the Link-wide exclusive lease first. Additional SQLite writer
/// transactions fence other SQLite connections while the backup API reads WAL.
pub(super) fn capture(c: &Config, dir: &Path) -> Result<Vec<String>> {
    let mut files = databases(&c.data_dir)?;
    let settings = options(&c.data_dir)?;
    let mut writers = vec![];
    fs::create_dir(dir.join("app_dbs")).map_err(err)?;
    for name in &files {
        let path = c.data_dir.join(name);
        let lock =
            Connection::open_with_flags(&path, OpenFlags::SQLITE_OPEN_READ_WRITE).map_err(err)?;
        lock.busy_timeout(Duration::from_secs(2)).map_err(err)?;
        lock.execute_batch("BEGIN IMMEDIATE").map_err(err)?;
        writers.push(lock);
    }
    for name in &files {
        let input = source(&c.data_dir.join(name))?;
        input
            .backup(DatabaseName::Main, dir.join(name), None)
            .map_err(err)?;
    }
    if databases(&c.data_dir)? != files || options(&c.data_dir)? != settings {
        return Err("Installation changed during backup".into());
    }
    if let Some(raw) = settings {
        new_file(&dir.join("profile.json"), &raw)?;
        files.push("profile.json".into());
    }
    drop(writers);
    Ok(files)
}
fn secrets(db: &Connection, vault: &Vault) -> Result<usize> {
    let mut count = 0;
    let mut stmt=db.prepare("SELECT id,encrypted_credentials FROM accounts UNION ALL SELECT address,sealed FROM gateway_connections").map_err(err)?;
    let mut rows = stmt.query([]).map_err(err)?;
    while let Some(row) = rows.next().map_err(err)? {
        let id: String = row.get(0).map_err(err)?;
        let sealed: Vec<u8> = row.get(1).map_err(err)?;
        vault
            .decrypt(&id, &sealed)
            .map_err(|_| "Cannot unlock saved account or provider")?;
        count += 1;
    }
    let mut stmt=db.prepare("SELECT id,json_extract(config_json,'$.sealedV1') FROM apps WHERE json_type(config_json,'$.sealedV1') IS NOT NULL").map_err(err)?;
    let mut rows = stmt.query([]).map_err(err)?;
    while let Some(row) = rows.next().map_err(err)? {
        let id: String = row.get(0).map_err(err)?;
        let sealed = hex::decode(row.get::<_, String>(1).map_err(err)?)
            .map_err(|_| "Damaged sealed connector")?;
        vault
            .decrypt(&format!("connector:{id}"), &sealed)
            .map_err(|_| "Cannot unlock app connector")?;
        count += 1;
    }
    Ok(count)
}
pub(crate) fn verify(dir: &Path, vault: &Vault) -> Result<usize> {
    options(dir)?;
    for db in databases(dir)? {
        let con = source(&dir.join(db))?;
        let verdict: String = con
            .query_row("PRAGMA integrity_check", [], |r| r.get(0))
            .map_err(err)?;
        if verdict != "ok" {
            return Err("SQLite integrity verification failed".into());
        }
    }
    let db = source(&dir.join("link.db"))?;
    if db
        .prepare("PRAGMA foreign_key_check")
        .map_err(err)?
        .exists([])
        .map_err(err)?
    {
        return Err("Broken relationship in the restored installation".into());
    }
    let inconsistent:bool=db.query_row("SELECT EXISTS(SELECT 1 FROM apps a WHERE a.kind='script' AND a.active_deployment IS NOT NULL AND NOT EXISTS(SELECT 1 FROM app_deployments d JOIN app_commits c ON d.app_id=c.app_id AND d.commit_hash=c.hash WHERE d.id=a.active_deployment AND d.app_id=a.id))",[],|r|r.get(0)).map_err(err)?;
    if inconsistent {
        return Err("Inconsistent app deployment".into());
    }
    secrets(&db, vault)
}
pub(super) fn invalidate(dir: &Path) -> Result<()> {
    let db = Connection::open(dir.join("link.db")).map_err(err)?;
    db.execute_batch(
        "PRAGMA foreign_keys=ON;
    BEGIN IMMEDIATE;
    DELETE FROM pending_decisions;
    DELETE FROM remembered;
    DELETE FROM web_capabilities;
    DELETE FROM web_sessions;
    DELETE FROM web_answers;
    DELETE FROM oauth_handoffs;
    DELETE FROM issuer_clients;
    DELETE FROM workspace_invites;
    UPDATE workspace_devices SET revoked=1,digest=lower(hex(randomblob(32)));
    UPDATE profiles SET token_hash=lower(hex(randomblob(32)));
    UPDATE policy_versions SET revision=revision+1;
    UPDATE schedules SET enabled=0,next_run_at=NULL;
    DELETE FROM service_schedules;
    UPDATE skill_instance SET id=lower(hex(randomblob(24)));",
    )
    .map_err(err)?;
    crate::workflows::invalidate(&db)?;
    crate::events::invalidate(&db)?;
    db.execute_batch("COMMIT; PRAGMA wal_checkpoint(TRUNCATE);")
        .map_err(err)?;
    Ok(())
}
