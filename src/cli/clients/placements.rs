//! Multiple clients can share one discovery root. Only project a skill when
//! the client needs an additional location. Never replace an unowned path.
use super::*;
use crate::{
    cli::{skills, sync},
    skill_registry::{self, Request, Tree},
};
type Result<T> = std::result::Result<T, String>;

pub(super) fn section(id: &str) -> &'static str {
    match id {
        "codex" => "mcp_servers",
        "zed" => "context_servers",
        "vscode" => "servers",
        "opencode" => "mcp.servers",
        _ => "mcpServers",
    }
}
pub(super) fn destination(id: &str, home: &Path) -> Option<PathBuf> {
    match id {
        "claude-desktop" => None,
        "claude-code" => Some(home.join(".claude/skills")),
        "windsurf" => Some(home.join(".codeium/windsurf/skills")),
        _ => Some(home.join(".agents/skills")),
    }
}
#[derive(Clone, Serialize, Deserialize)]
pub(super) struct Placement {
    path: PathBuf,
    source: PathBuf,
    revision: String,
    copy: bool,
}
fn tree(p: &Path) -> Result<Tree> {
    let Request::Import { name, files, .. } = skill_registry::directory(p, None)? else {
        unreachable!()
    };
    skill_registry::validate(&name, files)
}
fn present(p: &Path) -> Result<bool> {
    match p.symlink_metadata() {
        Ok(_) => Ok(true),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(err(e)),
    }
}
fn symlink(source: &Path, path: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(source, path)
    }
    #[cfg(windows)]
    {
        std::os::windows::fs::symlink_dir(source, path)
    }
}
impl Placement {
    fn matches(&self) -> bool {
        if self.copy {
            tree(&self.path).is_ok_and(|t| t.revision == self.revision)
        } else {
            fs::read_link(&self.path).is_ok_and(|v| v == self.source)
        }
    }
    fn install(&mut self, style: &str) -> Result<()> {
        if present(&self.path)? {
            return Err("A skill destination appeared while connecting".into());
        }
        let dir = self.path.parent().ok_or("Missing parent")?;
        if dir.symlink_metadata().is_ok_and(|m| !m.is_dir()) {
            return Err("Refusing to install through a linked skill directory".into());
        }
        fs::create_dir_all(dir).map_err(err)?;
        let content = tree(&self.source)?;
        if content.revision != self.revision {
            return Err("Skill changed since preview".into());
        }
        if style != "copy" {
            match symlink(&self.source, &self.path) {
                Ok(()) => return Ok(()),
                Err(e) if style == "link" => return Err(err(e)),
                Err(_) => {}
            }
        }
        skills::extract(&content, &self.path)?;
        self.copy = true;
        Ok(())
    }
    fn remove(&self) -> Result<()> {
        if self.matches() {
            if self.copy {
                fs::remove_dir_all(&self.path).map_err(err)?
            } else {
                #[cfg(windows)]
                fs::remove_dir(&self.path).map_err(err)?;
                #[cfg(not(windows))]
                fs::remove_file(&self.path).map_err(err)?;
            }
        }
        Ok(())
    }
}

// Stage the complete replacement on the destination filesystem and retain
// the prior copy until the configuration and ownership transaction commits.
fn replace_copy(prior: &Placement, next: &Placement) -> Result<tempfile::TempDir> {
    let parent = next.path.parent().ok_or("Missing parent")?;
    if !parent.symlink_metadata().is_ok_and(|m| m.is_dir()) {
        return Err("Expected an unlinked skill root".into());
    }
    let staging = tempfile::Builder::new()
        .prefix(".link-replace-")
        .tempdir_in(parent)
        .map_err(err)?;
    let ready = staging.path().join("prior");
    let content = tree(&next.source)?;
    if content.revision != next.revision {
        return Err("Skill changed since preview".into());
    }
    skills::extract(&content, &ready)?;
    if !prior.matches() {
        return Err("Skill changed since preview".into());
    }
    exchange(&next.path, &ready)?;
    Ok(staging)
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
fn exchange(a: &Path, b: &Path) -> Result<()> {
    use std::os::unix::ffi::OsStrExt;
    let a = std::ffi::CString::new(a.as_os_str().as_bytes()).map_err(err)?;
    let b = std::ffi::CString::new(b.as_os_str().as_bytes()).map_err(err)?;
    // SAFETY: both NUL-terminated strings live through the atomic exchange.
    #[cfg(target_os = "macos")]
    let rc = unsafe { libc::renamex_np(a.as_ptr(), b.as_ptr(), libc::RENAME_SWAP) };
    #[cfg(target_os = "linux")]
    let rc = unsafe {
        libc::syscall(
            libc::SYS_renameat2,
            libc::AT_FDCWD,
            a.as_ptr(),
            libc::AT_FDCWD,
            b.as_ptr(),
            libc::RENAME_EXCHANGE,
        )
    };
    if rc == 0 {
        Ok(())
    } else {
        Err(err(std::io::Error::last_os_error()))
    }
}
#[cfg(not(any(target_os = "macos", target_os = "linux")))]
fn exchange(a: &Path, b: &Path) -> Result<()> {
    // Windows cannot exchange populated directories in one rename. Never
    // expose a partial tree; restore the original if publication fails.
    let tmp = a.with_file_name(format!(".link-swap-{}", crate::ids::new_call_id()));
    fs::rename(a, &tmp).map_err(err)?;
    if let Err(e) = fs::rename(b, a) {
        fs::rename(&tmp, a).map_err(err)?;
        return Err(err(e));
    }
    fs::rename(tmp, b).map_err(err)
}

#[derive(Default)]
pub(super) struct Plan {
    options: Option<sync::Options>,
    style: String,
    preview: Value,
    targets: Vec<(String, Placement)>,
    installed: Vec<Placement>,
    existing: BTreeMap<PathBuf, Placement>,
    replaced: Vec<(Placement, tempfile::TempDir)>,
    claim: BTreeSet<String>,
    started: bool,
}
impl Plan {
    pub fn summary(&self) -> Value {
        let Some(o) = &self.options else {
            return json!({"mode":"on-demand"});
        };
        json!({"mode":"sync","root":o.dir,"watch":o.allow_updates,"placement":self.style,
            "changes":self.preview["changes"],"additionalPaths":self.targets.iter().map(|(_,x)|&x.path).collect::<BTreeSet<_>>()})
    }
    pub async fn preview(
        c: &Config,
        plan: &super::Plan<'_>,
        batch: &[Change],
        home: &Path,
        root: Option<PathBuf>,
        ownership: &Ownership,
    ) -> Result<Self> {
        let Some(dir) = root else {
            return Ok(Self::default());
        };
        let r = c.remote.as_ref().ok_or("Select a paired remote")?;
        let options = sync::Options {
            dir: dir.clone(),
            skill: plan.setup.skill.clone(),
            source: vec![],
            dry_run: true,
            offline: false,
            force: false,
            trust: vec![],
            allow_updates: plan.setup.watch_skills,
            unattended: false,
        };
        let preview = sync::run(r, options.clone()).await?;
        if preview["revoked"] == true {
            return Err("Inactive device".into());
        }
        let mut targets = vec![];
        let mut existing = BTreeMap::new();
        let mut claim = BTreeSet::new();
        for row in preview["changes"].as_array().ok_or("Missing sync plan")? {
            let name = row["name"].as_str().ok_or("Missing skill name")?;
            let key = row["key"].as_str().ok_or("Missing skill key")?;
            if !options.skill.is_empty() && !options.skill.iter().any(|s| s == key || s == name) {
                continue;
            }
            match row["action"].as_str() {
                Some("install") => {
                    claim.insert(key.into());
                }
                Some("current" | "update") => {}
                Some("review") => continue,
                _ => return Err("Resolve skill conflicts with skills sync --dry-run first".into()),
            }
            let revision = row["revision"].as_str().ok_or("Missing revision")?;
            for change in batch {
                let Some(dest) = destination(&change.name, home) else {
                    continue;
                };
                if change.name == "antigravity" {
                    for preferred in [
                        home.join(".gemini/config/skills"),
                        std::env::current_dir().map_err(err)?.join(".agents/skills"),
                    ] {
                        if preferred != dir && present(&preferred.join(name))? {
                            return Err(
                                "Antigravity already has a higher priority skill with this name"
                                    .into(),
                            );
                        }
                    }
                }
                if dir == dest {
                    continue;
                }
                let target = dest.join(name);
                let source = dir.join(name);
                if present(&target)? {
                    let prior = ownership
                        .clients
                        .values()
                        .flat_map(|o| &o.placements)
                        .find(|x| x.path == target && x.source == source && x.matches());
                    if let Some(prior) = prior {
                        existing.insert(target.clone(), prior.clone());
                    } else if fs::read_link(&target).is_ok_and(|s| s == source) {
                        // A matching user-created link is not ours to remove.
                        continue;
                    } else {
                        return Err(format!(
                            "Existing unmanaged skill in {}. Choose on-demand mode or resolve the collision.",
                            change.name
                        ));
                    }
                }
                targets.push((
                    change.name.clone(),
                    Placement {
                        path: target,
                        source,
                        copy: false,
                        revision: revision.into(),
                    },
                ))
            }
        }
        Ok(Self {
            options: Some(options),
            style: plan.setup.placement.clone().unwrap_or("auto".into()),
            preview,
            targets,
            existing,
            claim,
            ..Default::default()
        })
    }
    pub async fn apply(&mut self, c: &Config, ownership: &mut Ownership) -> Result<()> {
        let Some(mut options) = self.options.clone() else {
            return Ok(());
        };
        options.dry_run = false;
        self.started = true;
        let applied =
            sync::run(c.remote.as_ref().ok_or("Select a remote")?, options.clone()).await?;
        if applied["revoked"] == true {
            return Err("Inactive device".into());
        }
        let mut resolved = BTreeMap::<PathBuf, Placement>::new();
        for (id, mut p) in self.targets.clone() {
            if let Some(already) = resolved.get(&p.path) {
                p = already.clone();
            } else {
                if let Some(old) = self.existing.get(&p.path) {
                    if !old.matches() || tree(&p.source)?.revision != p.revision {
                        return Err("Skill changed since preview".into());
                    }
                    p.copy = old.copy;
                    if old.copy && old.revision != p.revision {
                        let backup = replace_copy(old, &p)?;
                        self.replaced.push((p.clone(), backup));
                    }
                } else {
                    p.install(&self.style)?;
                    self.installed.push(p.clone());
                }
                // Every owner sees the same revision, including clients that
                // were not selected for this particular reconnect.
                for client in ownership.clients.values_mut() {
                    for prior in &mut client.placements {
                        if prior.path == p.path && prior.source == p.source {
                            *prior = p.clone();
                        }
                    }
                }
                resolved.insert(p.path.clone(), p.clone());
            }
            let client = ownership.clients.get_mut(&id).ok_or("Unknown client")?;
            client.placements.retain(|old| old.path != p.path);
            client.placements.push(p);
        }
        ownership
            .roots
            .entry(options.dir)
            .or_default()
            .extend(self.claim.iter().cloned());
        self.preview = applied;
        Ok(())
    }
    pub fn rollback(&self) -> Result<()> {
        for (p, backup) in self.replaced.iter().rev() {
            if !p.matches() {
                return Err("Modified skill preserved".into());
            }
            let prior = backup.path().join("prior");
            exchange(&p.path, &prior)?;
        }
        for p in self.installed.iter().rev() {
            p.remove()?
        }
        if self.started
            && let Some(options) = &self.options
        {
            sync::detach(&options.dir, &self.claim)?;
        }
        Ok(())
    }
}
pub(super) fn remove(old: &Ownership, state: &mut Ownership) -> Result<()> {
    for (id, client) in &old.clients {
        if state.clients.contains_key(id) {
            continue;
        }
        for p in &client.placements {
            if !state
                .clients
                .values()
                .any(|x| x.placements.iter().any(|c| c.path == p.path))
            {
                p.remove()?
            }
        }
    }
    for (dir, keys) in &old.roots {
        if !state.clients.values().any(|x| x.root.as_ref() == Some(dir)) {
            sync::detach(dir, keys)?;
            state.roots.remove(dir);
        }
    }
    Ok(())
}
