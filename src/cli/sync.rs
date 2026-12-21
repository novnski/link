//! Local skill installations are opt-in. The private directory beside a
//! discovery root owns its baseline, transfer journal and recoverable copies.
pub(crate) mod watch;
use super::{clients::private_write, remotes::Resolved, skills};
use crate::{
    ids::{sha256_hex, validate_slug},
    skill_catalog::{self, Catalog, Entry},
    skill_registry::{self as registry, Request},
};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
    time::Duration,
};
use unicode_normalization::UnicodeNormalization;
type Result<T> = std::result::Result<T, String>;

#[derive(clap::Args, Debug, Clone)]
pub struct Options {
    /// The discovery directory. Only Link-owned children can be replaced.
    #[arg(long)]
    pub dir: PathBuf,
    /// Select a short name or qualified key. Repeat to include more.
    #[arg(long)]
    pub skill: Vec<String>,
    /// Select standalone or app/SLUG. Repeat to include more.
    #[arg(long)]
    pub source: Vec<String>,
    /// Show changes without staging, installing or recording a policy.
    #[arg(long)]
    pub dry_run: bool,
    /// Report local changes using only the last successful online snapshot.
    #[arg(long, conflicts_with_all=["force","allow_updates","trust","unattended"])]
    pub offline: bool,
    /// Ignore the cached manifest validator. Never discard local edits.
    #[arg(long)]
    pub force: bool,
    /// Approve a particular reviewed sha256:... revision.
    #[arg(long, conflicts_with = "unattended")]
    pub trust: Vec<String>,
    /// Save this selection as the only authorized unattended policy.
    #[arg(long, conflicts_with_all=["unattended","dry_run"])]
    pub allow_updates: bool,
    /// Require an existing policy. New code or capabilities still need review.
    #[arg(long)]
    pub unattended: bool,
}

#[derive(Serialize, Deserialize, PartialEq, Clone, Debug)]
struct Selection {
    sources: BTreeSet<String>,
    skills: BTreeSet<String>,
}
impl Selection {
    fn matches(&self, item: &Entry) -> bool {
        let source = item.key.rsplit_once('/').map(|(s, _)| s).unwrap_or("");
        (self.sources.is_empty() || self.sources.contains(source))
            && (self.skills.is_empty()
                || self.skills.contains(&item.name)
                || self.skills.contains(&item.key))
    }
}

#[derive(Serialize, Deserialize, Clone, PartialEq)]
#[serde(rename_all = "camelCase")]
struct Owner {
    origin: String,
    workspace: String,
    subject: String,
    profile: String,
    device_id: String,
    destination: PathBuf,
}
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct State {
    owner: Owner,
    policy: Option<Selection>,
    last_verified: Option<String>,
    catalog: Option<Catalog>,
    // Indexed by the actual directory name, with the full source key in the entry.
    installed: BTreeMap<String, Entry>,
    directories: BTreeMap<String, String>,
}
#[derive(Serialize, Deserialize)]
struct Pending {
    owner: Owner,
    id: String,
    name: String,
    next: Option<Entry>,
}

fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}
fn directory(p: &Path) -> Result<bool> {
    match p.symlink_metadata() {
        Ok(m) if m.is_dir() && !linked(&m) => Ok(true),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        _ => Err("Expected a real directory, refusing to follow a link or special file".into()),
    }
}
fn linked(m: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if m.file_attributes() & 0x400 != 0 {
            return true;
        }
    }
    m.is_symlink()
}
fn create(p: &Path) -> Result<()> {
    if !directory(p)? {
        let mut b = fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            b.mode(0o700);
        }
        b.create(p).map_err(err)?;
    }
    Ok(())
}
fn private(p: &Path, dir: bool) -> Result<()> {
    let m = p.symlink_metadata().map_err(err)?;
    if linked(&m) || (dir && !m.is_dir()) || (!dir && (!m.is_file() || m.len() > 64 * 1024 * 1024))
    {
        return Err("Unsafe sync state".into());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if m.uid() != unsafe { libc::geteuid() }
            || m.mode() & 0o077 != 0
            || (!dir && m.nlink() != 1)
        {
            return Err("Sync state must be private to this user".into());
        }
    }
    Ok(())
}
// A name alone is not proof of ownership if the user moved a folder.
fn identity(p: &Path) -> Result<String> {
    let m = p.symlink_metadata().map_err(err)?;
    if !m.is_dir() || linked(&m) {
        return Err("Invalid managed directory".into());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        Ok(format!("{}:{}", m.dev(), m.ino()))
    }
    #[cfg(not(unix))]
    {
        Ok(format!("{:?}", m.created().map_err(err)?))
    }
}
fn owned(state: &State, name: &str, path: &Path) -> bool {
    identity(path).is_ok_and(|id| state.directories.get(name) == Some(&id))
}
fn exists(p: &Path) -> Result<bool> {
    match p.symlink_metadata() {
        Ok(_) => Ok(true),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(err(e)),
    }
}
fn read<T: serde::de::DeserializeOwned>(p: &Path) -> Result<Option<T>> {
    if !exists(p)? {
        return Ok(None);
    }
    private(p, false)?;
    serde_json::from_slice(&fs::read(p).map_err(err)?)
        .map(Some)
        .map_err(|_| "Invalid local sync state. Preserve it and select a clean directory.".into())
}
fn persist(p: &Path, data: &impl Serialize) -> Result<()> {
    let bytes = serde_json::to_vec(data).map_err(err)?;
    if bytes.len() > 64 * 1024 * 1024 {
        return Err("Local sync state would be too large".into());
    }
    private_write(p, &bytes)?;
    #[cfg(unix)]
    fs::File::open(p.parent().unwrap())
        .and_then(|d| d.sync_all())
        .map_err(err)?;
    Ok(())
}

struct Root {
    dir: PathBuf,
    private: PathBuf,
    _lock: Option<fs::File>,
}
impl Root {
    fn open(path: &Path, write: bool) -> Result<Self> {
        let path = std::path::absolute(path).map_err(err)?;
        let name = path
            .file_name()
            .and_then(|v| v.to_str())
            .ok_or("Choose a named skill directory")?;
        if name.starts_with(".link-sync-") {
            return Err("Reserved directory name".into());
        }
        let parent = path.parent().ok_or("Expected a parent")?;
        if write && !parent.exists() {
            fs::create_dir_all(parent).map_err(err)?;
        }
        let parent = if parent.exists() {
            parent.canonicalize().map_err(err)?
        } else {
            parent.to_owned()
        };
        let dir = parent.join(name);
        directory(&dir)?;
        let id = sha256_hex(dir.to_str().ok_or("Non-UTF-8 destination")?.as_bytes());
        let private_dir = parent.join(format!(".link-sync-{}", &id[..20]));
        let mut lock = None;
        if write || directory(&private_dir)? {
            if write {
                create(&private_dir)?;
            }
            private(&private_dir, true)?;
            let p = private_dir.join("sync.lock");
            if exists(&p)? {
                private(&p, false)?;
            }
            let mut builder = fs::OpenOptions::new();
            builder.read(true).write(true).create(write);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                builder.mode(0o600).custom_flags(libc::O_NOFOLLOW);
            }
            let f = builder.open(&p).map_err(err)?;
            f.try_lock()
                .map_err(|_| "Destination busy, retry when sync finishes")?;
            lock = Some(f);
        }
        Ok(Self {
            dir,
            private: private_dir,
            _lock: lock,
        })
    }
    fn state(&self) -> PathBuf {
        self.private.join("state.json")
    }
    fn pending(&self) -> PathBuf {
        self.private.join("pending.json")
    }
    fn backup(&self, id: &str) -> PathBuf {
        self.private.join(format!("saved-{id}"))
    }
    fn ready(&self, id: &str) -> PathBuf {
        self.private.join(format!("staged-{id}"))
    }
    fn recover(&self, state: &mut State, write: bool) -> Result<bool> {
        let Some(p) = read::<Pending>(&self.pending())? else {
            return Ok(false);
        };
        if !write {
            return Err("An interrupted swap needs a normal sync before preview".into());
        }
        if p.owner != state.owner
            || p.id.len() != 32
            || !p.id.bytes().all(|b| b.is_ascii_hexdigit())
            || !registry::name_ok(&p.name)
        {
            return Err("Invalid recovery record".into());
        }
        registry::checked_path(&p.name)?;
        let active = self.dir.join(&p.name);
        let saved = self.backup(&p.id);
        let ready = self.ready(&p.id);
        let present = directory(&active)?;
        if let Some(item) = p.next {
            validate(&item)?;
            if item.name != p.name {
                return Err("Invalid recovery target".into());
            }
            if present && !exists(&ready)? {
                if !changes(&active, &item)?.clean() {
                    return Err("Activated files changed during recovery. Preserve your edits before retrying.".into());
                }
                state.directories.insert(p.name.clone(), identity(&active)?);
                state.installed.insert(p.name, item);
            } else if !present && directory(&saved)? {
                fs::rename(saved, &active).map_err(err)?;
            } else if present && directory(&saved)? {
                return Err(
                    "Conflicting files appeared during swap. Check the saved copy before retrying."
                        .into(),
                );
            }
        } else if !present && directory(&saved)? {
            state.directories.remove(&p.name);
            state.installed.remove(&p.name);
        }
        persist(&self.state(), state)?;
        fs::remove_file(self.pending()).map_err(err)?;
        Ok(true)
    }
    // Write the recovery intent before touching the active tree. On all supported
    // platforms the moves are directory renames on the destination filesystem.
    fn swap(
        &self,
        state: &mut State,
        name: &str,
        new: Option<(&Entry, &registry::Tree)>,
    ) -> Result<Option<PathBuf>> {
        create(&self.dir)?;
        let active = self.dir.join(name);
        let id = hex::encode(rand::random::<[u8; 16]>());
        let ready = self.ready(&id);
        let saved = self.backup(&id);
        if let Some((entry, tree)) = new {
            skills::extract(tree, &ready)?;
            if !changes(&ready, entry)?.clean() {
                return Err("Staged files failed verification".into());
            }
        }
        let old = state.installed.get(name);
        if let Some(previous) = old {
            if !owned(state, name, &active)
                || (new.is_some() && !changes(&active, previous)?.clean())
            {
                return Err(
                    "Destination changed during transfer. Local data was preserved.".into(),
                );
            }
        } else if exists(&active)? {
            return Err("An unmanaged destination appeared during transfer".into());
        }
        let journal = Pending {
            owner: state.owner.clone(),
            id,
            name: name.into(),
            next: new.map(|(entry, _)| entry.clone()),
        };
        persist(&self.pending(), &journal)?;
        if let Some(previous) = old {
            fs::rename(&active, &saved).map_err(err)?;
            if new.is_some() && !changes(&saved, previous)?.clean() {
                return Err(
                    "Local change during activation. Retry to recover the saved tree.".into(),
                );
            }
        }
        if let Some((entry, _)) = new {
            if exists(&active)? {
                return Err("Conflicting destination during activation".into());
            }
            fs::rename(&ready, &active).map_err(err)?;
            state.directories.insert(name.into(), identity(&active)?);
            state.installed.insert(name.into(), entry.clone());
        } else {
            state.directories.remove(name);
            state.installed.remove(name);
        }
        persist(&self.state(), state)?;
        fs::remove_file(self.pending()).map_err(err)?;
        if new.is_some() {
            // Only clean, superseded trees can be discarded. Quarantine is retained.
            if directory(&saved)? {
                fs::remove_dir_all(&saved).map_err(err)?;
            }
            Ok(None)
        } else {
            Ok(Some(saved))
        }
    }
}

fn validate(item: &Entry) -> Result<()> {
    let valid = match item.key.split('/').collect::<Vec<_>>().as_slice() {
        ["standalone", name] => *name == item.name,
        ["app", app, name] => validate_slug(app) && *name == item.name,
        _ => false,
    };
    if !valid
        || !registry::name_ok(&item.name)
        || item.frontmatter["name"] != item.name
        || item.files.len() > registry::COUNT_LIMIT
    {
        return Err("Invalid skill or source in catalog".into());
    }
    registry::checked_path(&item.name)?;
    let mut seen = BTreeSet::new();
    let mut size = 0;
    for file in &item.files {
        registry::checked_path(&file.path)?;
        if !seen.insert(&file.path) || file.size > registry::FILE_LIMIT || !hash(&file.digest) {
            return Err("Invalid skill file metadata".into());
        }
        size += file.size;
    }
    if size > registry::BUNDLE_LIMIT
        || !seen.iter().any(|p| p.as_str() == "SKILL.md")
        || !hash(&item.revision)
    {
        return Err("Invalid skill revision".into());
    }
    Ok(())
}
fn hash(s: &str) -> bool {
    s.strip_prefix("sha256:")
        .is_some_and(|digest| digest.len() == 64 && digest.bytes().all(|b| b.is_ascii_hexdigit()))
}
async fn list(r: &Resolved, cached: Option<&Catalog>) -> Result<(Catalog, bool)> {
    let mut cursor = None;
    let mut catalog: Option<Catalog> = None;
    let mut seen = BTreeSet::new();
    let mut bytes = 0;
    for _ in 0..256 {
        let mut req = r
            .client
            .get(format!("{}/v1/skills/manifest", r.url))
            .timeout(Duration::from_secs(20));
        if let Some(c) = cursor {
            req = req.query(&[("cursor", c)])
        } else if let Some(old) = cached {
            req = req.header("if-none-match", format!("\"{}\"", old.digest));
        }
        let res = req.send().await.map_err(
            |_| "Gateway unavailable. Use --offline to inspect the previous installation",
        )?;
        if res.status() == reqwest::StatusCode::NOT_MODIFIED && catalog.is_none() {
            let old = cached.ok_or("No cached skill catalog")?;
            if !res
                .headers()
                .get("etag")
                .is_some_and(|s| s == format!("\"{}\"", old.digest).as_str())
            {
                return Err("Wrong skill catalog validator".into());
            }
            return Ok((old.clone(), true));
        }
        let mut page = skills::read_response(res).await?;
        bytes += page.to_string().len();
        if bytes > 24 * 1024 * 1024 {
            return Err("Skill catalog too large".into());
        }
        cursor = match page["next"].take() {
            Value::Null => None,
            Value::String(s) if !s.is_empty() && seen.insert(s.clone()) => Some(s),
            _ => return Err("Invalid catalog continuation".into()),
        };
        let data: Catalog = serde_json::from_value(page).map_err(|_| "Invalid skill catalog")?;
        if let Some(full) = catalog.as_mut() {
            if full.digest != data.digest || full.scope != data.scope {
                return Err("Catalog changed while paging".into());
            }
            full.skills.extend(data.skills);
        } else {
            catalog = Some(data)
        }
        if cursor.is_none() {
            let full = catalog.unwrap();
            let revisions = full.revisions();
            if revisions.len() != full.skills.len()
                || skill_catalog::digest(&full.scope, &revisions) != full.digest
            {
                return Err("Incomplete or inconsistent skill catalog".into());
            }
            for item in &full.skills {
                validate(item)?
            }
            return Ok((full, false));
        }
    }
    Err("Too many skill pages".into())
}

#[derive(Default, Serialize)]
struct Local {
    modified: Vec<String>,
    missing: Vec<String>,
    untracked: Vec<String>,
}
impl Local {
    fn clean(&self) -> bool {
        self.modified.is_empty() && self.missing.is_empty() && self.untracked.is_empty()
    }
}
fn changes(path: &Path, old: &Entry) -> Result<Local> {
    let mut local = Local::default();
    let mut actual = BTreeMap::new();
    if directory(path)? {
        let Request::Import { files, .. } = registry::directory(path, None)? else {
            unreachable!()
        };
        for file in files {
            let bytes = STANDARD.decode(file.data).map_err(err)?;
            if actual
                .insert(file.path, format!("sha256:{}", sha256_hex(&bytes)))
                .is_some()
            {
                return Err("Ambiguous local skill files".into());
            }
        }
    }
    for f in &old.files {
        match actual.remove(&f.path) {
            None => local.missing.push(f.path.clone()),
            Some(digest) if digest != f.digest => local.modified.push(f.path.clone()),
            _ => {}
        }
    }
    local.untracked = actual.into_keys().collect();
    Ok(local)
}
fn describe(item: &Entry, old: Option<&Entry>, output: &mut Value) -> bool {
    let mut previous: BTreeMap<_, _> = old
        .into_iter()
        .flat_map(|x| x.files.iter())
        .map(|f| (&f.path, &f.digest))
        .collect();
    let mut executable = vec![];
    let mut dependencies = vec![];
    let mut files = vec![];
    for f in &item.files {
        if previous.remove(&f.path) == Some(&f.digest) {
            continue;
        }
        files.push(&f.path);
        let lower = f.path.to_lowercase();
        let base = lower.rsplit('/').next().unwrap_or_default();
        if matches!(
            base,
            "package.json"
                | "package-lock.json"
                | "cargo.toml"
                | "pipfile"
                | "pyproject.toml"
                | "gemfile"
                | "go.mod"
                | "dockerfile"
                | "environment.yml"
        ) || base.starts_with("requirements")
            || base.ends_with(".lock")
        {
            dependencies.push(&f.path);
        }
        if lower.starts_with("scripts/") || !(lower.ends_with(".md") || lower.ends_with(".txt")) {
            executable.push(&f.path);
        }
    }
    let tools = &item.frontmatter["allowed-tools"];
    let permissions = ["allowed-tools", "metadata", "compatibility"]
        .iter()
        .any(|&key| &item.frontmatter[key] != old.map_or(&Value::Null, |x| &x.frontmatter[key]));
    output["instructionsChanged"] = json!(files.iter().any(|s| s.as_str() == "SKILL.md"));
    output["changedFiles"] = json!(files);
    output["removedFiles"] = json!(previous.keys().collect::<Vec<_>>());
    output["requestedTools"] = tools.clone();
    output["capabilitiesChanged"] = json!(permissions);
    output["executable"] = json!(executable);
    output["dependencies"] = json!(dependencies);
    !executable.is_empty() || !dependencies.is_empty() || permissions
}

fn verify(item: &Entry, tree: &registry::Tree) -> Result<()> {
    if tree.metadata != item.frontmatter
        || tree.revision != item.revision
        || tree.files.len() != item.files.len()
        || item.files.iter().any(|f| {
            tree.files.get(&f.path).is_none_or(|b| {
                b.len() != f.size || format!("sha256:{}", sha256_hex(b)) != f.digest
            })
        })
    {
        return Err("Content differs from the reviewed manifest".into());
    }
    Ok(())
}

async fn identify(
    r: &Resolved,
    root: &Root,
    prior: Option<&Owner>,
    offline: bool,
) -> Result<(Owner, bool)> {
    if let Some(old) = prior
        && (old.origin != r.url
            || old.workspace != r.workspace
            || old.profile != r.profile
            || old.device_id != r.device_id
            || old.destination != root.dir)
    {
        return Err(
            "This directory belongs to another device or gateway. Choose a new destination.".into(),
        );
    }
    if offline {
        return Ok((
            prior
                .ok_or("No previous verification for this device")?
                .clone(),
            false,
        ));
    }
    let res = r
        .client
        .get(format!("{}/v1/me", r.url))
        .timeout(Duration::from_secs(12))
        .send()
        .await
        .map_err(|_| "Cannot verify remote. Use --offline for the last local status")?;
    if res.status() == reqwest::StatusCode::UNAUTHORIZED
        && let Some(old) = prior
    {
        return Ok((old.clone(), true));
    }
    let me = skills::read_response(res).await?;
    let owner = Owner {
        origin: r.url.clone(),
        workspace: r.workspace.clone(),
        subject: me["subject"].as_str().ok_or("Missing caller")?.into(),
        profile: r.profile.clone(),
        device_id: r.device_id.clone(),
        destination: root.dir.clone(),
    };
    if me["deviceId"] != owner.device_id
        || me["workspace"] != owner.workspace
        || me["profile"] != owner.profile
        || prior.is_some_and(|o| *o != owner)
    {
        return Err("Unexpected sync identity".into());
    }
    Ok((owner, false))
}

pub(super) async fn run(r: &Resolved, o: Options) -> Result<Value> {
    let write = !o.dry_run && !o.offline;
    let selection = Selection {
        skills: o.skill.iter().cloned().collect(),
        sources: o.source.iter().cloned().collect(),
    };
    if o.trust.iter().any(|s| !hash(s)) {
        return Err("Trust requires a full sha256:... revision".into());
    }
    let root = Root::open(&o.dir, write)?;
    let previous: Option<State> = read(&root.state())?;
    if o.unattended && previous.as_ref().and_then(|s| s.policy.as_ref()) != Some(&selection) {
        return Err(
            "No matching update policy. Preview and approve this selection with --allow-updates"
                .into(),
        );
    }
    let (owner, revoked) =
        identify(r, &root, previous.as_ref().map(|s| &s.owner), o.offline).await?;
    let mut state = previous.unwrap_or_else(|| State {
        owner,
        policy: None,
        last_verified: None,
        catalog: None,
        installed: BTreeMap::new(),
        directories: BTreeMap::new(),
    });
    for (name, item) in &state.installed {
        validate(item)?;
        if name != &item.name {
            return Err("Inconsistent skill ownership".into());
        }
    }
    let recovered = root.recover(&mut state, write)?;
    let (view, unchanged) = if revoked {
        (
            Catalog {
                scope: String::new(),
                digest: String::new(),
                skills: vec![],
            },
            false,
        )
    } else if o.offline {
        (
            state.catalog.clone().ok_or("No verified online catalog")?,
            false,
        )
    } else {
        list(
            r,
            if o.force {
                None
            } else {
                state.catalog.as_ref()
            },
        )
        .await?
    };
    let mut names = BTreeMap::new();
    let mut visible = BTreeSet::new();
    for entry in &view.skills {
        validate(entry)?;
        visible.insert(&entry.key);
        if selection.matches(entry) {
            *names
                .entry(entry.name.nfkc().collect::<String>().to_lowercase())
                .or_insert(0usize) += 1;
        }
    }
    let mut reports = vec![];
    let mut downloads = 0;
    let mut downloaded_bytes = 0usize;
    // Persist the owner before an initial swap so a restart can recover the journal.
    if write && !exists(&root.state())? {
        persist(&root.state(), &state)?;
    }
    for (name, old) in state.installed.clone() {
        if visible.contains(&old.key) {
            continue;
        }
        let path = root.dir.join(&name);
        let mut record = json!({"key":old.key,"name":name,"base":old.revision,"action":"quarantine","reason":"no longer visible","recovery":"Copy edits to a separate working directory outside discovery."});
        match directory(&path) {
            Ok(true) if !owned(&state, &name, &path) => record["action"] = json!("unmanaged"),
            Ok(true) if write => {
                let saved = root.swap(&mut state, &name, None)?;
                record["quarantine"] = json!(saved);
            }
            Ok(false) => {
                record["action"] = json!("removed");
                if write {
                    state.directories.remove(&name);
                    state.installed.remove(&name);
                }
            }
            Err(_) => record["action"] = json!("unmanaged"),
            _ => {}
        }
        reports.push(record);
    }
    for item in &view.skills {
        let path = root.dir.join(&item.name);
        let old = state.installed.get(&item.name);
        if !selection.matches(item) && old.is_none_or(|v| v.key != item.key) {
            continue;
        }
        let mut row = json!({"name":item.name,"key":item.key,"revision":item.revision,"base":old.map(|s|&s.revision),"source":item.key.rsplit_once('/').unwrap().0});
        let risk = describe(item, old, &mut row);
        let mut dirty = false;
        let collision = names
            .get(&item.name.nfkc().collect::<String>().to_lowercase())
            .is_some_and(|n| *n > 1);
        let action = if collision || old.is_some_and(|s| s.key != item.key) {
            row["resolution"] = json!(
                "Select one qualified --skill key and a different --dir for the other source."
            );
            "collision"
        } else if (exists(&path)? && (old.is_none() || !owned(&state, &item.name, &path)))
            || directory(&path).is_err()
        {
            row["resolution"] =
                json!("Keep the existing path. Choose a new directory or move it yourself.");
            "unmanaged"
        } else {
            if let Some(prior) = old {
                match changes(&path, prior) {
                    Ok(local) => {
                        dirty = !local.clean();
                        row["modified"] = json!(local.modified);
                        row["missing"] = json!(local.missing);
                        row["untracked"] = json!(local.untracked);
                    }
                    Err(_) => {
                        dirty = true;
                        row["unsafeLocal"] = json!(true);
                    }
                }
            }
            let current = old.is_some_and(|s| s.revision == item.revision);
            if dirty {
                row["resolution"] = json!(
                    "Save local work first. Compare with skills pull --revision into a new --out directory. Restore the original baseline to resume."
                );
                if current { "modified" } else { "conflict" }
            } else if current {
                "current"
            } else if !selection.matches(item) {
                "not-selected"
            } else if risk && !o.trust.contains(&item.revision) {
                row["resolution"] = json!(
                    "Inspect this revision with skills pull, then pass --trust and the exact digest."
                );
                "review"
            } else {
                let action = if old.is_none() { "install" } else { "update" };
                if write {
                    let tree =
                        skills::download(&r.client, &r.url, &item.key, &item.revision).await?;
                    downloads += 1;
                    verify(item, &tree)?;
                    downloaded_bytes += tree.files.values().map(Vec::len).sum::<usize>();
                    // A file with a text suffix can still carry an interpreter directive.
                    if tree
                        .files
                        .iter()
                        .any(|(path, b)| path != "SKILL.md" && b.starts_with(b"#!"))
                        && !o.trust.contains(&item.revision)
                    {
                        row["action"] = json!("review");
                        row["reason"] = json!("Interpreter directive in content");
                        reports.push(row);
                        continue;
                    }
                    // Recheck permission and the exact catalog after network I/O.
                    // A revoked, superseded or reordered notification cannot activate files.
                    if o.unattended {
                        let res = r
                            .client
                            .get(format!("{}/v1/skills/manifest", r.url))
                            .header("if-none-match", format!("\"{}\"", view.digest))
                            .timeout(Duration::from_secs(12))
                            .send()
                            .await
                            .map_err(|_| "Cannot verify the latest permissions")?;
                        if res.status() != reqwest::StatusCode::NOT_MODIFIED
                            || !res
                                .headers()
                                .get("etag")
                                .is_some_and(|s| s == format!("\"{}\"", view.digest).as_str())
                        {
                            return Err(
                                "Catalog or access changed during transfer. Reconcile again."
                                    .into(),
                            );
                        }
                    }
                    root.swap(&mut state, &item.name, Some((item, &tree)))?;
                }
                action
            }
        };
        row["action"] = json!(action);
        reports.push(row);
    }
    if write {
        if revoked {
            state.catalog = None;
            state.policy = None;
        } else {
            if o.allow_updates {
                state.policy = Some(selection);
            }
            state.last_verified = Some(chrono::Utc::now().to_rfc3339());
            state.catalog = Some(view);
        }
        persist(&root.state(), &state)?;
    }
    Ok(
        json!({"owner":state.owner,"lastVerified":state.last_verified,"offline":o.offline,"revoked":revoked,"notModified":unchanged,"downloads":downloads,"bytes":downloaded_bytes,"catalog":state.catalog.as_ref().map(|c|&c.digest),"recovered":recovered,"changes":reports,"dryRun":o.dry_run,"policy":state.policy}),
    )
}

/// A setup plan can retire only its own, still-clean installations. The
/// recovery directory stays private and local modifications stay in place.
pub(super) fn detach(dir: &Path, keys: &BTreeSet<String>) -> Result<()> {
    let root = Root::open(dir, false)?;
    let Some(mut state) = read::<State>(&root.state())? else {
        return Ok(());
    };
    root.recover(&mut state, true)?;
    for (name, item) in state.installed.clone() {
        validate(&item)?;
        if item.name != name || !keys.contains(&item.key) {
            continue;
        }
        let path = root.dir.join(&name);
        if owned(&state, &name, &path) && changes(&path, &item).is_ok_and(|c| c.clean()) {
            root.swap(&mut state, &name, None)?;
        }
    }
    if state.installed.is_empty() {
        state.policy = None;
    }
    persist(&root.state(), &state)
}
