use super::*;
use crate::{
    cli::{clients::private_write, skills::response},
    config::Config,
};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use std::{
    fs,
    io::Read,
    path::{Path, PathBuf},
    process::Command as Process,
};

#[derive(Debug, clap::Args)]
pub struct Command {
    #[arg(value_parser=["export","draft","versions","preview","publish","list","plan","install","pin","unpin","update","rollback","withdraw"])]
    action: String,
    name: Option<String>,
    #[arg(long)]
    from: Option<PathBuf>,
    #[arg(long)]
    out: Option<PathBuf>,
    #[arg(long)]
    owner: Option<String>,
    #[arg(long)]
    group: Vec<String>,
    /// Dependency pins in the form name=revision.
    #[arg(long)]
    require: Vec<String>,
    #[arg(long)]
    file: Option<PathBuf>,
    #[arg(long)]
    expected: Option<String>,
    #[arg(long)]
    revision: Option<String>,
    /// Confirm the exact reviewed package digest.
    #[arg(long)]
    accept: Option<String>,
    /// Read new account fields from stdin (-) or a private file.
    #[arg(long)]
    accounts_file: Option<PathBuf>,
}
#[derive(Debug, clap::Args)]
pub struct GitImport {
    /// A local repository. Fetch through your normal Git workflow first.
    #[arg(long)]
    repo: PathBuf,
    /// Exact full commit object ID. Never a branch, tag or short ID.
    #[arg(long)]
    commit: String,
    #[arg(long)]
    subdir: String,
    #[arg(long, default_value = "*")]
    expected: String,
}

async fn post(c: &Config, v: Value) -> Result<Value> {
    let r = c
        .remote
        .as_ref()
        .ok_or("Select a paired publishing or member device with --remote")?;
    response(r.client.post(format!("{}/v1/packages", r.url)).json(&v)).await
}
fn read_json(file: &Path, protected: bool) -> Result<Value> {
    let mut raw = Vec::new();
    if file == Path::new("-") {
        std::io::stdin()
            .take(1_048_577)
            .read_to_end(&mut raw)
            .map_err(err)?;
    } else {
        let meta = file.symlink_metadata().map_err(err)?;
        if !meta.is_file() || meta.len() > 1_048_576 {
            return Err("Expected a bounded regular file".into());
        }
        if protected {
            raw = crate::cli::installation::secret(file)?.into_bytes()
        } else {
            raw = fs::read(file).map_err(err)?
        }
    }
    if raw.len() > 1_048_576 {
        return Err("Input too large".into());
    }
    serde_json::from_slice(&raw).map_err(|_| "Expected a JSON document".into())
}
pub async fn run(c: &Config, p: Command) -> Result<Value> {
    if p.action == "draft" {
        let out = p.out.ok_or("Choose a new output file with --out")?;
        if out.symlink_metadata().is_ok() {
            return Err("The destination must be new".into());
        }
        let doc = read_json(
            &p.file
                .ok_or("Specify a private operation and fixture file")?,
            true,
        )?;
        let request = json!({"action":"draft","name":p.name,"groups":p.group,"operation":doc["operation"],"fixture":doc["fixture"]});
        let mut response = post(c, request)
            .await
            .map_err(|reason| format!("Draft failed. {reason}"))?;
        let bundle = response["bundle"].take();
        verify(&bundle)?;
        private_write(&out, &serde_json::to_vec_pretty(&bundle).map_err(err)?)?;
        return Ok(
            json!({"state":response["state"],"calls":response["calls"],"revision":bundle["revision"],"app":bundle["app"],"manifest":bundle["manifest"]}),
        );
    }
    if p.action == "export" {
        let dir = p.from.ok_or("Choose a source directory with --from")?;
        let out = p.out.ok_or("Choose a new file with --out")?;
        if out.symlink_metadata().is_ok() {
            return Err("The destination must be new".into());
        }
        let registry::Request::Import { mut files, .. } = registry::directory(&dir, None)? else {
            unreachable!()
        };
        files.sort_by(|a, b| a.path.cmp(&b.path));
        let sources = files
            .into_iter()
            .map(|f| {
                Ok(SourceFile {
                    path: f.path,
                    content: String::from_utf8(STANDARD.decode(f.data).map_err(err)?)
                        .map_err(err)?,
                })
            })
            .collect::<Result<Vec<_>>>()?;
        let mut deps = BTreeMap::new();
        for spec in p.require {
            let (name, d) = spec.split_once('=').ok_or("Expected name=revision")?;
            if deps.insert(name.to_owned(), d.to_owned()).is_some() {
                return Err("Duplicate dependency".into());
            }
        }
        let (bundle, _) = build(
            &p.name.ok_or("Choose a package name")?,
            &p.owner.ok_or("Choose the publishing subject")?,
            &p.group,
            &deps,
            &sources,
        )?;
        private_write(&out, &serde_json::to_vec_pretty(&bundle).map_err(err)?)?;
        return Ok(
            json!({"revision":bundle["revision"],"manifest":bundle["manifest"],"app":bundle["app"]}),
        );
    }
    let mut body = json!({"action":p.action,"name":p.name,"expected":p.expected,"revision":p.revision,"accept":p.accept});
    if let Some(file) = p.file {
        if !matches!(p.action.as_str(), "publish" | "preview") {
            return Err("Only preview and publish accept package files".into());
        }
        let package = read_json(&file, false)?;
        verify(&package)?;
        body["bundle"] = package;
    }
    if let Some(file) = p.accounts_file {
        if !matches!(p.action.as_str(), "install" | "update")
            || p.revision.is_none()
            || p.revision != p.accept
        {
            return Err(
                "Account input requires explicit acceptance of an installation revision".into(),
            );
        }
        body["accounts"] = read_json(&file, true)?;
    }
    post(c, body).await
}
fn git(repo: &Path, args: &[&str], limit: usize) -> Result<Vec<u8>> {
    let mut child = Process::new("git")
        .current_dir(repo)
        .env_clear()
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_NO_LAZY_FETCH", "1")
        .env("GIT_ALLOW_PROTOCOL", "")
        .env("GIT_TERMINAL_PROMPT", "0")
        .args([
            "--no-pager",
            "--literal-pathspecs",
            "--no-replace-objects",
            "-c",
            "core.fsmonitor=false",
            "-c",
            "core.hooksPath=/dev/null",
        ])
        .args(args)
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .map_err(|_| "Unable to start Git")?;
    let mut raw = vec![];
    child
        .stdout
        .take()
        .ok_or("Missing Git output")?
        .take(limit as u64 + 1)
        .read_to_end(&mut raw)
        .map_err(err)?;
    if raw.len() > limit {
        let _ = child.kill();
        let _ = child.wait();
        return Err("Git object too large".into());
    }
    if !child.wait().map_err(err)?.success() {
        return Err("Expected a complete local Git commit and a readable tree".into());
    }
    Ok(raw)
}
fn pinned(s: &str) -> bool {
    matches!(s.len(), 40 | 64) && s.bytes().all(|b| b.is_ascii_hexdigit())
}
pub async fn import_git(c: &Config, p: GitImport) -> Result<Value> {
    registry::checked_path(&p.subdir)?;
    if !pinned(&p.commit) || git(&p.repo, &["cat-file", "-t", &p.commit], 32)? != b"commit\n" {
        return Err("A full pinned commit is required".into());
    }
    let data = git(
        &p.repo,
        &["ls-tree", "-rz", "--full-tree", &p.commit, "--", &p.subdir],
        512 * 1024,
    )?;
    let name = p.subdir.rsplit('/').next().ok_or("Choose a subdirectory")?;
    if !registry::name_ok(name) {
        return Err("Select a named skill directory".into());
    }
    let mut remaining = registry::BUNDLE_LIMIT;
    let mut all = vec![];
    for record in data.split(|b| *b == 0).filter(|r| !r.is_empty()) {
        let (info, full) = std::str::from_utf8(record)
            .map_err(err)?
            .split_once('\t')
            .ok_or("Invalid Git tree")?;
        let path = full
            .strip_prefix(&format!("{}/", p.subdir))
            .ok_or("Unexpected tree entry")?;
        registry::checked_path(path)?;
        let pieces = info.split_whitespace().collect::<Vec<_>>();
        if pieces.len() != 3
            || !matches!(pieces[0], "100644" | "100755")
            || pieces[1] != "blob"
            || !pinned(pieces[2])
            || all.len() >= registry::COUNT_LIMIT
        {
            return Err("Only ordinary Git file blobs are accepted".into());
        }
        let bytes = git(
            &p.repo,
            &["cat-file", "blob", pieces[2]],
            remaining.min(registry::FILE_LIMIT),
        )?;
        remaining -= bytes.len();
        all.push(json!({"path":path,"data":STANDARD.encode(bytes)}))
    }
    post(c,json!({"action":"git-skill","name":name,"commit":p.commit,"subdir":p.subdir,"files":all,"expected":p.expected})).await
}
impl LinkEngine {
    pub(super) fn git_proposal(&self, p: &Value) -> Result<Value> {
        if !self.operator_for("publish") {
            return Err("Publisher permission required".into());
        }
        let commit = field(p, "commit")?;
        let subdir = field(p, "subdir")?;
        registry::checked_path(subdir)?;
        if !pinned(commit) || subdir.rsplit('/').next() != p["name"].as_str() {
            return Err("Invalid Git provenance".into());
        }
        let items = serde_json::from_value(p["files"].clone()).map_err(err)?;
        let tree = registry::validate(field(p, "name")?, items)?;
        let input =
            json!({"name":p["name"],"action":"import","files":p["files"],"expected":p["expected"]});
        let mut result = self.skill_proposal_with_origin(
            input,
            Some(json!({"kind":"git","commit":commit,"subdir":subdir,"revision":tree.revision})),
        )?;
        result["revision"] = json!(tree.revision);
        Ok(result)
    }
}
