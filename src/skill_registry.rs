//! Standalone skills. Store inert bytes independently of application source.
//! A version identifies a publication. The digest identifies its contents.
use crate::{engine::LinkEngine, ids::sha256_hex};
use base64::{Engine, engine::general_purpose::STANDARD};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, HashMap},
    fs,
    io::Read,
    path::Path,
};
use unicode_normalization::UnicodeNormalization;

pub(crate) const FILE_LIMIT: usize = 2 * 1024 * 1024;
pub(crate) const BUNDLE_LIMIT: usize = 10 * 1024 * 1024;
pub(crate) const COUNT_LIMIT: usize = 512;
pub(crate) const HTTP_LIMIT: usize = 16 * 1024 * 1024;
type Result<T> = std::result::Result<T, String>;
fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}

pub(crate) fn init(c: &Connection) -> rusqlite::Result<()> {
    c.execute_batch(
        "
    CREATE TABLE IF NOT EXISTS shared_skills(
      id TEXT PRIMARY KEY, namespace TEXT NOT NULL, owner TEXT NOT NULL, name TEXT NOT NULL,
      current_version INTEGER NOT NULL, UNIQUE(namespace, name));
    CREATE TABLE IF NOT EXISTS shared_skill_versions(
      skill_id TEXT NOT NULL REFERENCES shared_skills(id), version INTEGER NOT NULL,
      revision TEXT NOT NULL, deleted INTEGER NOT NULL, metadata TEXT NOT NULL,
      created TEXT NOT NULL, source TEXT NOT NULL,
      PRIMARY KEY(skill_id, version));
    CREATE TABLE IF NOT EXISTS shared_skill_files(
      skill_id TEXT NOT NULL, version INTEGER NOT NULL, path TEXT NOT NULL,
      digest TEXT NOT NULL, content BLOB NOT NULL,
      PRIMARY KEY(skill_id,version,path),
      FOREIGN KEY(skill_id,version) REFERENCES shared_skill_versions(skill_id,version));
    CREATE VIRTUAL TABLE IF NOT EXISTS shared_skill_search USING fts5(
      skill_id UNINDEXED,name,description,headings);
    ",
    )
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Upload {
    pub path: String,
    pub data: String,
}

#[derive(Serialize, Deserialize)]
#[serde(
    tag = "action",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum Request {
    Import {
        name: String,
        files: Vec<Upload>,
        expected: Option<String>,
    },
    Show {
        name: String,
        version: Option<u64>,
    },
    Search {
        query: String,
    },
    History {
        name: String,
    },
    Rollback {
        name: String,
        version: u64,
        expected: String,
    },
    Delete {
        name: String,
        expected: String,
    },
}

pub(crate) fn name_ok(name: &str) -> bool {
    (1..=64).contains(&name.chars().count())
        && !name.starts_with('-')
        && !name.ends_with('-')
        && !name.contains("--")
        && name.nfc().eq(name.chars())
        && name
            .chars()
            .all(|c| c == '-' || c.is_numeric() || c.is_alphanumeric() && c.is_lowercase())
}

pub(crate) fn checked_path(path: &str) -> Result<()> {
    if path.len() > 1024 || path.split('/').count() > 24 {
        return Err("Skill path too long".into());
    }
    for part in path.split('/') {
        let folded = part.nfkc().collect::<String>().to_lowercase();
        let base = folded.split('.').next().unwrap_or_default().trim_end();
        if part.len() > 255
            || folded.is_empty()
            || folded.ends_with(['.', ' '])
            || folded
                .chars()
                .any(|c| c.is_control() || "\\/:*?\"<>|".contains(c))
            || matches!(
                folded.as_str(),
                ".git"
                    | ".env"
                    | ".svn"
                    | ".hg"
                    | "gateway.token"
                    | "keys.json"
                    | ".npmrc"
                    | "id_rsa"
                    | "id_ed25519"
                    | "credentials.json"
            )
            || folded.ends_with(".key")
            || folded.ends_with(".pem")
            || folded.starts_with(".env.")
            || matches!(base, "aux" | "con" | "prn" | "nul" | "conin$" | "conout$")
            || ["com", "lpt"].iter().any(|p| {
                base.strip_prefix(p)
                    .is_some_and(|n| n.len() == 1 && n.as_bytes()[0].is_ascii_digit())
            })
        {
            return Err("Unsafe or non-portable skill path".into());
        }
    }
    Ok(())
}

pub fn directory(root: &Path, expected: Option<String>) -> Result<Request> {
    fn collect(
        dir: &Path,
        prefix: &str,
        files: &mut Vec<Upload>,
        remaining: &mut usize,
    ) -> Result<()> {
        for entry in fs::read_dir(dir).map_err(err)? {
            let entry = entry.map_err(err)?;
            let filename = entry
                .file_name()
                .into_string()
                .map_err(|_| "Non-UTF-8 filename")?;
            let path = format!("{prefix}{filename}").nfc().collect::<String>();
            checked_path(&path)?;
            let kind = entry.file_type().map_err(err)?;
            if kind.is_dir() {
                collect(&entry.path(), &format!("{path}/"), files, remaining)?;
                continue;
            }
            if !kind.is_file() {
                return Err("Links and special files are not allowed in skills".into());
            }
            if files.len() >= COUNT_LIMIT {
                return Err("Too many skill files".into());
            }
            let mut open = fs::OpenOptions::new();
            open.read(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                open.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
            }
            let file = open.open(entry.path()).map_err(err)?;
            let meta = file.metadata().map_err(err)?;
            if !meta.is_file() {
                return Err("Expected regular file".into());
            }
            #[cfg(unix)]
            {
                use std::os::unix::fs::MetadataExt;
                if meta.nlink() != 1 {
                    return Err("Hard linked skill file".into());
                }
            }
            let mut bytes = vec![];
            file.take((FILE_LIMIT.min(*remaining) + 1) as u64)
                .read_to_end(&mut bytes)
                .map_err(err)?;
            if bytes.len() > FILE_LIMIT || bytes.len() > *remaining {
                return Err("Skill size limit exceeded".into());
            }
            *remaining -= bytes.len();
            files.push(Upload {
                path,
                data: STANDARD.encode(bytes),
            });
        }
        Ok(())
    }
    if !fs::symlink_metadata(root).map_err(err)?.is_dir() {
        return Err("Expected a skill directory, not a link".into());
    }
    let name = root
        .file_name()
        .and_then(|v| v.to_str())
        .ok_or("Expected named skill directory")?
        .nfc()
        .collect();
    let mut files = Vec::new();
    let mut remaining = BUNDLE_LIMIT;
    collect(root, "", &mut files, &mut remaining)?;
    Ok(Request::Import {
        name,
        files,
        expected,
    })
}

fn parse_header(name: &str, data: &[u8]) -> Result<Value> {
    let text = std::str::from_utf8(data).map_err(|_| "SKILL.md must be UTF-8")?;
    let mut lines = text.lines();
    if lines.next() != Some("---") {
        return Err("SKILL.md needs YAML frontmatter".into());
    }
    let mut raw = String::new();
    for line in lines.by_ref() {
        if line == "---" {
            if !lines.any(|l| !l.trim().is_empty()) {
                return Err("Missing skill instructions".into());
            }
            let metadata: Value =
                serde_yaml::from_str(&raw).map_err(|_| "Invalid SKILL.md frontmatter")?;
            if !name_ok(name) || metadata["name"].as_str() != Some(name) {
                return Err("Invalid skill name or directory mismatch".into());
            }
            for (key, limit) in [
                ("description", 1024),
                ("compatibility", 500),
                ("license", 16384),
                ("allowed-tools", 16384),
            ] {
                if (key == "description" || metadata.get(key).is_some())
                    && !metadata[key]
                        .as_str()
                        .is_some_and(|s| !s.trim().is_empty() && s.chars().count() <= limit)
                {
                    return Err(format!("Invalid skill {key}"));
                }
            }
            if metadata.get("metadata").is_some_and(|v| {
                !v.as_object()
                    .is_some_and(|map| map.values().all(Value::is_string))
            }) {
                return Err("Expected string skill metadata".into());
            }
            return Ok(metadata);
        }
        if raw.len() + line.len() > 16384 {
            return Err("Skill header too long".into());
        }
        raw.push_str(line);
        raw.push('\n');
    }
    Err("Unclosed skill header".into())
}

pub(crate) struct Tree {
    pub files: BTreeMap<String, Vec<u8>>,
    pub revision: String,
    pub metadata: Value,
}

pub(crate) fn validate(name: &str, entries: Vec<Upload>) -> Result<Tree> {
    if entries.len() > COUNT_LIMIT {
        return Err("Too many skill files".into());
    }
    let mut files = BTreeMap::new();
    let mut paths = HashMap::new();
    let mut total = 0;
    for e in entries {
        checked_path(&e.path)?;
        let path = e.path.nfc().collect::<String>();
        let mut components = path.split('/').peekable();
        let mut at = String::new();
        while let Some(c) = components.next() {
            at.push_str(c);
            let dir = components.peek().is_some();
            let folded = at.nfkc().collect::<String>().to_uppercase().to_lowercase();
            let key = (at.clone(), dir);
            if paths
                .insert(folded, key.clone())
                .is_some_and(|prior| !dir || prior != key)
            {
                return Err("Duplicate or ambiguous skill path".into());
            }
            at.push('/');
        }
        let bytes = STANDARD
            .decode(e.data)
            .map_err(|_| "Invalid base64 skill data")?;
        if bytes.windows(11).any(|w| w == b"-----BEGIN ")
            && bytes.windows(16).any(|w| w == b"PRIVATE KEY-----")
        {
            return Err("Private keys are not skill content".into());
        }
        total += bytes.len();
        if bytes.len() > FILE_LIMIT || total > BUNDLE_LIMIT {
            return Err("Skill size limit exceeded".into());
        }
        files.insert(path, bytes);
    }
    let metadata = parse_header(name, files.get("SKILL.md").ok_or("Missing SKILL.md")?)?;
    let mut hash = Sha256::new();
    hash.update(b"link/skill/v1\0");
    for (path, bytes) in &files {
        hash.update((path.len() as u32).to_be_bytes());
        hash.update(path.as_bytes());
        hash.update(Sha256::digest(bytes));
    }
    let revision = format!("sha256:{}", hex::encode(hash.finalize()));
    Ok(Tree {
        files,
        revision,
        metadata,
    })
}

pub(crate) fn record(c: &Connection, name: &str, version: Option<u64>) -> Result<Option<Value>> {
    c.query_row("SELECT s.id,s.owner,v.version,v.revision,v.deleted,v.metadata,v.created,v.source FROM shared_skills s
     JOIN shared_skill_versions v ON s.id=v.skill_id AND v.version=coalesce(?2,s.current_version)
     WHERE s.namespace='standalone' AND s.name=?1",params![name,version],|r|{
        let version:i64=r.get(2)?;
        let revision:String=r.get(3)?;
        let metadata:String=r.get(5)?;
        let metadata:Value=serde_json::from_str(&metadata).map_err(|_|rusqlite::Error::InvalidQuery)?;
        Ok(json!({"id":r.get::<_,String>(0)?,"owner":r.get::<_,String>(1)?,
          "name":name,"source":"standalone","version":version,"revision":revision,
          "etag":format!("{version}-{revision}"),"deleted":r.get::<_,bool>(4)?,
          "description":metadata["description"],"frontmatter":metadata,
          "created":r.get::<_,String>(6)?,"provenance":r.get::<_,String>(7)?}))
     }).optional().map_err(err)
}

fn files(c: &Connection, id: &str, version: u64) -> Result<Vec<Upload>> {
    c.prepare("SELECT path,content,digest FROM shared_skill_files WHERE skill_id=? AND version=? ORDER BY path").map_err(err)?
        .query_map(params![id,version],|r|{
            let bytes:Vec<u8>=r.get(1)?;
            if format!("sha256:{}",sha256_hex(&bytes))!=r.get::<_,String>(2)?{return Err(rusqlite::Error::InvalidQuery)}
            Ok(Upload{path:r.get(0)?,data:STANDARD.encode(bytes)})
        }).map_err(err)?.collect::<rusqlite::Result<Vec<_>>>().map_err(err)
}

pub(crate) fn show(c: &Connection, name: &str, version: Option<u64>) -> Result<Value> {
    let mut row = record(c, name, version)?
        .filter(|v| v["deleted"] == false)
        .ok_or("Skill not found")?;
    let raw = files(
        c,
        row["id"].as_str().unwrap(),
        row["version"].as_u64().unwrap(),
    )?;
    let tree = validate(name, raw)?;
    if row["revision"] != tree.revision {
        return Err("Invalid stored skill revision".into());
    }
    row["files"]=Value::Array(tree.files.into_iter().map(|(path,data)|json!({
        "path":path,"data":STANDARD.encode(&data),"digest":format!("sha256:{}",sha256_hex(&data)),"size":data.len()
    })).collect());
    Ok(row)
}

fn publish(
    c: &Connection,
    name: &str,
    expected: Option<&str>,
    tree: Option<Tree>,
    source: &str,
) -> Result<Value> {
    let current = record(c, name, None)?;
    if let Some(v) = &current {
        if let Some(etag) = expected
            && v["etag"] != etag
        {
            return Err("Conflict: current skill differs".into());
        }
        if let Some(t) = &tree
            && v["revision"] == t.revision
            && v["deleted"] == false
        {
            return Ok(v.clone());
        }
        if expected.is_none() {
            return Err("Conflict: supply --if-match with the current etag".into());
        }
        if tree.is_none() && v["deleted"] == true {
            return Err("Skill already deleted".into());
        }
    } else if tree.is_none() || expected.is_some_and(|v| v != "*") {
        return Err("Skill not found".into());
    }
    let id = current
        .as_ref()
        .map(|v| v["id"].as_str().unwrap().to_owned())
        .unwrap_or_else(|| format!("skill_{}", hex::encode(rand::random::<[u8; 16]>())));
    let version = current
        .as_ref()
        .map_or(1, |v| v["version"].as_i64().unwrap() + 1);
    let at = chrono::Utc::now().to_rfc3339();
    c.execute("INSERT INTO shared_skills (id,namespace,owner,name,current_version) VALUES (?1,'standalone','local',?2,?3)
        ON CONFLICT(id) DO UPDATE SET current_version=excluded.current_version",params![id,name,version]).map_err(err)?;
    let (revision, metadata) = tree.as_ref().map_or(("deleted", json!({})), |t| {
        (t.revision.as_str(), t.metadata.clone())
    });
    c.execute("INSERT INTO shared_skill_versions (skill_id,version,revision,deleted,metadata,created,source)
        VALUES (?,?,?,?,?,?,?)",params![id,version,revision,tree.is_none(),metadata.to_string(),at,source]).map_err(err)?;
    c.execute("DELETE FROM shared_skill_search WHERE skill_id=?", [&id])
        .map_err(err)?;
    if let Some(t) = tree {
        let headings = std::str::from_utf8(&t.files["SKILL.md"])
            .map_err(err)?
            .lines()
            .filter(|l| l.starts_with('#'))
            .collect::<Vec<_>>()
            .join("\n");
        let mut insert=c.prepare("INSERT INTO shared_skill_files(skill_id,version,path,digest,content) VALUES(?,?,?,?,?)").map_err(err)?;
        for (path, data) in t.files {
            insert
                .execute(params![
                    id,
                    version,
                    path,
                    format!("sha256:{}", sha256_hex(&data)),
                    data
                ])
                .map_err(err)?;
        }
        c.execute(
            "INSERT INTO shared_skill_search(skill_id,name,description,headings) VALUES(?,?,?,?)",
            params![id, name, metadata["description"].as_str(), headings],
        )
        .map_err(err)?;
    }
    record(c, name, None)?.ok_or("Missing new version".into())
}

pub(crate) fn search(c: &Connection, query: &str) -> Result<Vec<Value>> {
    let words = query
        .split(|v: char| !v.is_alphanumeric())
        .filter(|s| !s.is_empty())
        .take(16)
        .map(|s| format!("\"{s}\"*"))
        .collect::<Vec<_>>()
        .join(" AND ");
    let sql = if words.is_empty() {
        "SELECT name FROM shared_skill_search WHERE ?1='' ORDER BY name"
    } else {
        "SELECT name FROM shared_skill_search WHERE shared_skill_search MATCH ?1 ORDER BY rank,name"
    };
    let mut stmt = c.prepare(sql).map_err(err)?;
    let names = stmt
        .query_map([words], |r| r.get::<_, String>(0))
        .map_err(err)?;
    names
        .map(|r| {
            record(c, &r.map_err(err)?, None)?.ok_or_else(|| "Missing indexed skill".to_string())
        })
        .collect()
}

impl LinkEngine {
    /// The skill and its audience become visible in a single commit. Recheck
    /// the requester and effective grant surface under the same write lock.
    pub(crate) fn publish_team_copy(&self, d: &Value, team: &str) -> Result<Value> {
        if self.actor.is_some() || self.scope.is_some() || d["subject"] == "local" {
            return Err("An independent workspace owner must review this copy.".into());
        }
        let Request::Import {
            name,
            files,
            expected,
        } = serde_json::from_value(d["input"].clone()).map_err(|_| "Invalid copy")?
        else {
            return Err("Invalid copy".into());
        };
        if expected.as_deref() != Some("*") || files.len() != 1 || files[0].path != "SKILL.md" {
            return Err("Share only the reviewed instructions.".into());
        }
        let tree = validate(&name, files)?;
        let binding = d["requester"].as_str().ok_or("Missing author")?;
        let (key, _) = binding.split_once(':').ok_or("Missing author")?;
        let mut db = self.db.lock();
        let tx = db
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .map_err(err)?;
        let requester = crate::workspace::actor(&tx, key)?;
        if requester.policy.binding != binding
            || requester.subject != d["subject"]
            || !requester.groups.iter().any(|g| g == team)
            || !requester.policy.allows("admin", "publish")
        {
            return Err("Author access changed.".into());
        }
        let target = format!("standalone/{name}");
        if tx
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM workspace_rules WHERE effect='allow'
             AND ((kind='skill' AND target=?) OR (kind='source' AND target='standalone')))",
                [&target],
                |r| r.get::<_, bool>(0),
            )
            .map_err(err)?
        {
            return Err("Conflict: audience changed.".into());
        }
        let result = publish(&tx, &name, Some("*"), Some(tree), "team-copy")?;
        // An existing deny must survive; insertion failure rolls back the publication.
        tx.execute(
            "INSERT INTO workspace_rules(principal,kind,target,effect) VALUES(?,'skill',?,'allow')",
            params![format!("group:{team}"), target],
        )
        .map_err(|_| "Conflict: team grant already set")?;
        tx.execute("UPDATE policy_versions SET revision=revision+1 WHERE device IN (
            SELECT id FROM workspace_devices WHERE subject IN (SELECT subject FROM workspace_membership WHERE team=?))",[team]).map_err(err)?;
        crate::audit::change(&tx, Some(&requester), "skills", "team-copy")?;
        crate::audit::change(&tx, None, "policy", "grant-skill")?;
        tx.commit().map_err(err)?;
        self.gateway.auth.changed();
        Ok(result)
    }

    pub fn registry(&self, request: Request) -> Result<Value> {
        self.registry_source(request, "directory")
    }
    pub(crate) fn registry_source(&self, request: Request, source: &str) -> Result<Value> {
        if self.scope.is_some() {
            return Err("Forbidden: owner action".into());
        }
        let mut c = self.db.lock();
        let tx = c.transaction().map_err(err)?;
        let change = match &request {
            Request::Import { .. } => Some("publish"),
            Request::Delete { .. } => Some("delete"),
            Request::Rollback { .. } => Some("rollback"),
            _ => None,
        };
        let result = match request {
            Request::Import {
                name,
                files,
                expected,
            } => {
                let tree = validate(&name, files)?;
                publish(&tx, &name, expected.as_deref(), Some(tree), source)?
            }
            Request::Rollback {
                name,
                version,
                expected,
            } => {
                let r = record(&tx, &name, Some(version))?
                    .filter(|v| v["deleted"] == false)
                    .ok_or("Skill version not found")?;
                let tree = validate(&name, files(&tx, r["id"].as_str().unwrap(), version)?)?;
                if r["revision"] != tree.revision {
                    return Err("Skill integrity error".into());
                }
                publish(
                    &tx,
                    &name,
                    Some(&expected),
                    Some(tree),
                    &format!("rollback:{version}"),
                )?
            }
            Request::Delete { name, expected } => {
                publish(&tx, &name, Some(&expected), None, "delete")?
            }
            Request::Show { name, version } => show(&tx, &name, version)?,
            Request::Search { query } => json!({"skills":search(&tx,&query)?}),
            Request::History { name } => {
                let mut stmt=tx.prepare("SELECT current_version FROM shared_skills WHERE namespace='standalone' AND name=?").map_err(err)?;
                let last: u64 = stmt
                    .query_row([&name], |r| r.get(0))
                    .optional()
                    .map_err(err)?
                    .ok_or("Skill not found")?;
                let mut versions = vec![];
                for v in (1..=last).rev() {
                    versions.push(record(&tx, &name, Some(v))?.ok_or("Incomplete version history")?)
                }
                json!({"versions":versions})
            }
        };
        if let Some(action) = change {
            crate::audit::change(&tx, self.actor.as_ref(), "skills", action)?;
        }
        tx.commit().map_err(err)?;
        if change.is_some() {
            self.gateway.auth.changed()
        }
        Ok(result)
    }
}
