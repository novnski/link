//! Explicit local configuration changes only. No discovery-time writes.
use crate::{config::Config, ids::sha256_hex};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
mod placements;
use serde_json::{Value, json};
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};
use tokio::io::AsyncWriteExt;
use toml_edit::{Array, DocumentMut, Item, Table, value};

fn user_home() -> Result<PathBuf, String> {
    let home = PathBuf::from(
        std::env::var_os("HOME")
            .or_else(|| std::env::var_os("USERPROFILE"))
            .ok_or("Missing home directory")?,
    );
    if !home.is_absolute() {
        return Err("Home directory must be absolute".into());
    }
    Ok(home)
}

fn targets() -> Result<Vec<(&'static str, PathBuf, &'static str)>, String> {
    let home = user_home()?;
    let config = if cfg!(target_os = "macos") {
        home.join("Library/Application Support")
    } else if cfg!(windows) {
        std::env::var_os("APPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join("AppData/Roaming"))
    } else {
        home.join(".config")
    };
    let common = "mcpServers";
    Ok(vec![
        (
            "codex",
            std::env::var_os("CODEX_HOME")
                .map(PathBuf::from)
                .unwrap_or_else(|| home.join(".codex"))
                .join("config.toml"),
            "mcp_servers",
        ),
        ("claude-code", home.join(".claude.json"), common),
        (
            "claude-desktop",
            config.join("Claude/claude_desktop_config.json"),
            common,
        ),
        ("cursor", home.join(".cursor/mcp.json"), common),
        ("vscode", config.join("Code/User/mcp.json"), "servers"),
        (
            "windsurf",
            home.join(".codeium/windsurf/mcp_config.json"),
            common,
        ),
        (
            "zed",
            home.join(".config/zed/settings.json"),
            "context_servers",
        ),
        (
            "antigravity",
            home.join(".gemini/config/mcp_config.json"),
            common,
        ),
        ("gemini", home.join(".gemini/settings.json"), common),
        (
            "opencode",
            home.join(".config/opencode/opencode.json"),
            "mcp.servers",
        ),
    ])
}
pub fn private_write(path: &Path, data: &[u8]) -> Result<(), String> {
    let dir = path.parent().ok_or("Missing parent directory")?;
    fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let tmp = dir.join(format!(".link-{}", crate::ids::new_call_id()));
    let mut opt = fs::OpenOptions::new();
    opt.create_new(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opt.mode(0o600);
    }
    let result = (|| -> std::io::Result<()> {
        let mut file = opt.open(&tmp)?;
        file.write_all(data)?;
        file.sync_all()?;
        drop(file);
        fs::rename(&tmp, path)
    })();
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result.map_err(|e| e.to_string())
}
fn patch(raw: &str, section: &str, entry: &Value, remove: bool) -> Result<(bool, String), String> {
    if section == "mcp_servers" {
        let mut doc = raw
            .parse::<DocumentMut>()
            .map_err(|_| "Malformed TOML. No changes made.")?;
        if !doc.contains_key(section) {
            doc[section] = Item::Table(Table::new())
        }
        let servers = doc[section]
            .as_table_mut()
            .ok_or("Expected a TOML server table")?;
        let had = servers.contains_key("link");
        if remove {
            servers.remove("link");
        } else {
            let mut link = Table::new();
            for key in ["command", "url", "bearer_token_env_var"] {
                if let Some(s) = entry[key].as_str() {
                    link[key] = value(s)
                }
            }
            if let Some(list) = entry["args"].as_array() {
                let mut args = Array::new();
                for s in list {
                    args.push(s.as_str().unwrap_or_default());
                }
                link["args"] = value(args);
            }
            servers["link"] = Item::Table(link);
        }
        Ok((had, doc.to_string()))
    } else {
        let mut root: Value = if raw.is_empty() {
            json!({})
        } else {
            serde_json::from_str(raw).map_err(|_| "Malformed JSON. No changes made.")?
        };
        if section == "mcp" && root["mcp"].get("servers").is_some() {
            return Err("OpenCode 2 configuration detected. Use the v2 layout.".into());
        }
        if section == "mcp.servers" && root["mcp"].get("link").is_some() {
            return Err("Legacy OpenCode Link entry found. Review the existing configuration before connecting.".into());
        }
        let mut node = &mut root;
        for key in section.split('.') {
            node = node
                .as_object_mut()
                .ok_or("Expected a JSON object")?
                .entry(key)
                .or_insert(json!({}));
        }
        let servers = node.as_object_mut().ok_or("Expected a server map")?;
        let had = servers.contains_key("link");
        if remove {
            servers.remove("link");
        } else {
            servers.insert("link".into(), entry.clone());
        }
        Ok((
            had,
            serde_json::to_string_pretty(&root).map_err(|e| e.to_string())? + "\n",
        ))
    }
}
async fn verify(entry: &Value, probe_path: Option<&str>) -> Result<(), String> {
    let hello = json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"link-probe","version":"1"}}});
    let response: Value = if let Some(url) = entry["url"].as_str() {
        let token = std::env::var("LINK_SERVER_TOKEN")
            .map_err(|_| "HTTP setup requires LINK_SERVER_TOKEN in the client environment")?;
        reqwest::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(|_| "HTTP client unavailable")?
            .post(url)
            .bearer_auth(token)
            .header("x-link-source", "installer")
            .json(&hello)
            .send()
            .await
            .map_err(|_| "Cannot reach gateway")?
            .json()
            .await
            .map_err(|_| "Invalid handshake")?
    } else {
        let mut cmd =
            tokio::process::Command::new(entry["command"].as_str().ok_or("missing command")?);
        for arg in entry["args"].as_array().ok_or("missing arguments")? {
            cmd.arg(arg.as_str().ok_or("invalid argument")?);
        }
        let mut child = cmd
            .env("LINK_SETUP_PROBE", "1")
            .env_remove("LINK_GATEWAY_TOKEN")
            .env_remove("LINK_GATEWAY_TOKEN_FILE")
            .env_remove("LINK_SERVER")
            .env_remove("EXECUTOR_SERVER")
            .kill_on_drop(true)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|_| "Cannot start Link")?;
        let mut requests = format!("{hello}\n");
        if let Some(path) = probe_path {
            // Inspect a tool through the actual target bridge. Never invoke a
            // business tool just because a provider labels it read-only.
            for req in [
                json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
                json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"describe","arguments":{"paths":[path]}}}),
            ] {
                requests.push_str(&format!("{req}\n"));
            }
        }
        child
            .stdin
            .take()
            .ok_or("Cannot write to Link")?
            .write_all(requests.as_bytes())
            .await
            .map_err(|_| "Cannot send initialize")?;
        let out = child
            .wait_with_output()
            .await
            .map_err(|_| "Handshake failed")?;
        if !out.status.success() {
            return Err("Link bridge exited during initialization".into());
        }
        let responses: Vec<Value> = out
            .stdout
            .split(|b| *b == b'\n')
            .filter(|line| !line.is_empty())
            .map(serde_json::from_slice)
            .collect::<Result<_, _>>()
            .map_err(|_| "Invalid initialize response")?;
        if let Some(path) = probe_path
            && !responses.iter().any(|r| {
                r["id"] == 2
                    && r["result"]["isError"] != true
                    && r["result"]["structuredContent"]["items"][0]["path"] == path
            })
        {
            return Err("The selected agent could not read the tool description".into());
        }
        responses
            .into_iter()
            .find(|r| r["id"] == 1)
            .ok_or("Missing initialize response")?
    };
    if response["result"]["serverInfo"]["name"] != "Link" {
        return Err("Link initialize failed".into());
    }
    Ok(())
}

#[derive(clap::Args, Debug, Default)]
pub struct Setup {
    /// Only Link-created, per-agent profiles are editable from the TUI.
    #[arg(skip)]
    managed_profile_id: Option<String>,
    #[arg(skip)]
    probe_path: Option<String>,
    /// Select clients interactively and review the plan before applying it
    #[arg(long)]
    pub(super) guided: bool,
    /// OpenCode 2 uses mcp.servers. Choose v1 for the classic layout.
    #[arg(long,value_parser=["v1","v2"])]
    opencode_format: Option<String>,
    /// Keep skills on the server. This is the default until a directory is chosen.
    #[arg(long, conflicts_with = "sync_skills")]
    on_demand: bool,
    /// Confirm installation at this destination after reviewing --dry-run
    #[arg(long)]
    sync_skills: Option<PathBuf>,
    /// Select a qualified skill. Repeat to include more.
    #[arg(long, requires = "sync_skills")]
    skill: Vec<String>,
    /// Use managed links or portable copies for clients with a different skill root
    #[arg(long,requires="sync_skills",value_parser=["auto","link","copy"])]
    placement: Option<String>,
    /// Authorize subsequent non-executable updates through the bridge
    #[arg(long, requires = "sync_skills")]
    watch_skills: bool,
}
fn ask(label: &str) -> Result<String, String> {
    eprint!("{label} ");
    std::io::stderr().flush().map_err(err)?;
    let mut answer = String::new();
    std::io::stdin().read_line(&mut answer).map_err(err)?;
    Ok(answer.trim().to_owned())
}
pub(super) fn guide(
    c: &Config,
    chosen: &mut Vec<String>,
    all: bool,
    setup: &mut Setup,
) -> Result<(), String> {
    if !setup.guided {
        return Ok(());
    }
    if let Some(r) = &c.remote {
        eprintln!("Pairing {} at {} with profile {}", r.name, r.url, r.profile)
    }
    if !all && chosen.is_empty() {
        let choices = targets()?
            .into_iter()
            .map(|(name, _, _)| name)
            .collect::<Vec<_>>();
        eprintln!("Available clients are {}", choices.join(", "));
        *chosen = ask("Which clients should Link configure? Separate names with commas.")?
            .split(',')
            .map(str::trim)
            .filter(|n| !n.is_empty())
            .map(str::to_owned)
            .collect();
    }
    if c.remote.is_some() && !setup.on_demand && setup.sync_skills.is_none() {
        let preferred = user_home()?.join(".agents/skills");
        eprintln!(
            "For local discovery the recommended directory is {}",
            preferred.display()
        );
        let directory = ask(
            "Enter a directory to install approved skills, or press Enter for on-demand reads.",
        )?;
        if !directory.is_empty() {
            setup.sync_skills = Some(if directory == "~/.agents/skills" {
                preferred
            } else {
                PathBuf::from(directory)
            })
        }
    }
    Ok(())
}
pub struct Plan<'a> {
    pub action: &'a str,
    pub chosen: &'a [String],
    pub all: bool,
    pub dry: bool,
    pub profile: Option<String>,
    pub transport: &'a str,
    pub setup: &'a Setup,
}
#[derive(Serialize, Deserialize, Default, Clone)]
struct Ownership {
    clients: BTreeMap<String, Owned>,
    roots: BTreeMap<PathBuf, BTreeSet<String>>,
}
#[derive(Serialize, Deserialize, Clone)]
struct Owned {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    managed_profile_id: Option<String>,
    #[serde(default)]
    classic: bool,
    path: PathBuf,
    entry: Value,
    remote: Option<String>,
    original: Option<(PathBuf, String)>,
    written: String,
    root: Option<PathBuf>,
    placements: Vec<placements::Placement>,
}
struct Change {
    name: String,
    path: PathBuf,
    raw: Option<String>,
    next: Option<String>,
    entry: Value,
    owned: Option<Owned>,
    report: Value,
}
fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}
fn read_file(path: &Path) -> Result<Option<String>, String> {
    match path.symlink_metadata() {
        Ok(m) if m.is_file() && m.len() <= 16 * 1024 * 1024 => fs::read_to_string(path)
            .map(Some)
            .map_err(|_| "Cannot read client configuration".into()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        _ => Err("Refusing invalid or non-regular client configuration".into()),
    }
}
fn contents(raw: &str, section: &str) -> Result<Option<Value>, String> {
    if raw.is_empty() {
        return Ok(None);
    }
    if section == "mcp_servers" {
        let doc = raw
            .parse::<DocumentMut>()
            .map_err(|_| "Malformed TOML. No changes made.")?;
        let Some(server) = doc.get(section).and_then(|s| s.get("link")) else {
            return Ok(None);
        };
        let Some(table) = server.as_table_like() else {
            return Ok(Some(Value::Null));
        };
        let mut v = json!({});
        for (k, item) in table.iter() {
            v[k] = if let Some(s) = item.as_str() {
                json!(s)
            } else if let Some(array) = item.as_array() {
                json!(array.iter().map(|v| v.as_str()).collect::<Vec<_>>())
            } else {
                Value::Null
            };
        }
        return Ok(Some(v));
    }
    let doc: Value = serde_json::from_str(raw).map_err(|_| "Malformed JSON. No changes made.")?;
    let Some(node) = section.split('.').try_fold(&doc, |n, k| n.get(k)) else {
        return Ok(None);
    };
    Ok(node.get("link").cloned())
}

fn entry_for(id: &str, standard: &Value) -> Value {
    if id == "opencode" {
        let mut command = vec![standard["command"].clone()];
        command.extend(standard["args"].as_array().unwrap().iter().cloned());
        return json!({"type":"local","command":command});
    }
    let mut entry = standard.clone();
    if id == "vscode" && entry["command"].is_string() {
        entry["type"] = json!("stdio")
    }
    entry
}
fn entry_profile(entry: &Value) -> Option<&str> {
    // OpenCode stores the executable and arguments together. Local HTTP
    // entries instead carry the profile in the generated /mcp/<slug> URL.
    if let Some(args) = entry["args"]
        .as_array()
        .or_else(|| entry["command"].as_array())
    {
        return args.windows(2).find(|pair| pair[0] == "--profile")?[1].as_str();
    }
    let (_, slug) = entry["url"].as_str()?.split_once("/mcp/")?;
    crate::ids::validate_slug(slug).then_some(slug)
}
fn entry(c: &Config, p: &Plan, dir: Option<&Path>) -> Result<Value, String> {
    if let Some(profile) = &p.profile
        && !crate::ids::validate_slug(profile)
    {
        return Err("Invalid profile".into());
    }
    if p.transport == "http" {
        if c.remote.is_some() {
            return Err(
                "Remote pairing uses stdio. No credentials are exported to client config.".into(),
            );
        }
        let port = super::daemon::read_service_record(c).map_or(c.port, |r| r.port);
        return Ok(
            json!({"url":format!("http://127.0.0.1:{port}/mcp{}",p.profile.as_ref().map(|s|format!("/{s}")).unwrap_or_default()),"bearer_token_env_var":"LINK_SERVER_TOKEN"}),
        );
    }
    let exe = super::installed_executable().map_err(err)?;
    let data = std::path::absolute(&c.data_dir).map_err(err)?;
    let mut args = vec![
        "--data-dir".to_string(),
        data.to_string_lossy().into_owned(),
    ];
    if c.key_storage != "auto" {
        args.extend(["--key-storage".into(), c.key_storage.clone()])
    }
    let name = c.remote.as_ref().map_or("local", |r| r.name.as_str());
    args.extend(["--remote".into(), name.into(), "mcp".into()]);
    if let Some(r) = &c.remote
        && p.profile.as_ref().is_some_and(|n| n != &r.profile)
    {
        return Err("Profile does not match the paired remote".into());
    }
    if let Some(s) = c.remote.as_ref().map(|r| &r.profile).or(p.profile.as_ref()) {
        args.extend(["--profile".into(), s.clone()])
    }
    if p.setup.watch_skills
        && let Some(dir) = dir
    {
        args.extend(["--sync-skills".into(), dir.to_string_lossy().into_owned()])
    }
    Ok(json!({"command":exe,"args":args}))
}

fn previous(owned: &Owned) -> Result<Option<String>, String> {
    match &owned.original {
        None => Ok(None),
        Some((p, digest)) => {
            let data = read_file(p)?.ok_or("Missing client backup")?;
            if sha256_hex(data.as_bytes()) != *digest {
                return Err("Client backup changed".into());
            }
            Ok(Some(data))
        }
    }
}
fn store(path: &Path, raw: Option<&str>) -> Result<(), String> {
    if let Some(text) = raw {
        private_write(path, text.as_bytes())
    } else {
        fs::remove_file(path).map_err(err)
    }
}
async fn probe(entry: &Value, setup: &Setup) -> Result<(), String> {
    tokio::time::timeout(
        Duration::from_secs(14),
        verify(entry, setup.probe_path.as_deref()),
    )
    .await
    .map_err(|_| "Initialization timed out")?
}

pub async fn run(config: &Config, plan: Plan<'_>) -> Result<Value, String> {
    let home = user_home()?;
    let selection = targets()?;
    let list = plan.action == "clients";
    let remove = plan.action == "disconnect";
    let write = !list && !plan.dry;
    if !list && !plan.all && plan.chosen.is_empty() {
        return Err("Specify --client NAME or --all".into());
    }
    if plan
        .chosen
        .iter()
        .any(|client| !selection.iter().any(|(n, _, _)| n == client))
    {
        return Err("Unknown client. Use mlink clients.".into());
    }
    let root = plan
        .setup
        .sync_skills
        .as_deref()
        .map(std::path::absolute)
        .transpose()
        .map_err(err)?;
    if root.is_some() && config.remote.is_none() {
        return Err("Skill installation requires a named --remote".into());
    }
    let standard = entry(config, &plan, root.as_deref())?;
    let client_dir = config.data_dir.join("client");
    let _lock = if write {
        Some(super::daemon::profile_lock(
            &config.clone().with_data_dir(&client_dir),
        )?)
    } else {
        None
    };
    let state_path = client_dir.join("managed.json");
    let mut state = read_file(&state_path)?
        .map(|s| serde_json::from_str::<Ownership>(&s))
        .transpose()
        .map_err(|_| "Invalid client ownership state")?
        .unwrap_or_default();
    let original = state.clone();
    let remote = config.remote.as_ref().map(|v| v.name.clone());
    let workspace = std::env::current_dir()
        .map_err(err)?
        .join(".agents/mcp_config.json");
    let legacy = home.join(".gemini/antigravity/mcp_config.json");
    let mut rows = vec![];
    let mut changes = vec![];
    for (id, path, section) in selection {
        let classic = id == "opencode"
            && if remove || list {
                state.clients.get(id).is_some_and(|o| o.classic)
            } else {
                plan.setup.opencode_format.as_deref() == Some("v1")
            };
        let section = if classic { "mcp" } else { section };
        let detected = path.is_file()
            || path.parent().is_some_and(|p| p.is_dir() && p != home)
            || id == "claude-code" && home.join(".claude").is_dir()
            || id == "antigravity" && (legacy.exists() || workspace.exists());
        if !list
            && !(plan.all && (detected || state.clients.contains_key(id))
                || plan.chosen.iter().any(|n| n == id))
        {
            continue;
        }
        if plan.transport == "http" && id != "codex" {
            return Err("HTTP setup supports local Codex only. Choose stdio.".into());
        }
        let mut report = json!({"client":id,"path":path,"detected":detected,"skillRoot":placements::destination(id,&home),"transport":plan.transport,"target":remote.as_deref().unwrap_or("local"),"managed":state.clients.contains_key(id)});
        if id == "antigravity" {
            if legacy.exists() {
                report["legacy"] = json!(legacy)
            }
            if workspace.exists() {
                report["workspace"] = json!(workspace);
                if !list
                    && !remove
                    && contents(&read_file(&workspace)?.unwrap_or_default(), section)?.is_some()
                {
                    return Err(
                        "Workspace already defines link. Resolve its precedence before connecting."
                            .into(),
                    );
                }
            }
        }
        let raw = match read_file(&path) {
            Ok(v) => v,
            Err(_) if list => {
                report["invalid"] = json!(true);
                rows.push(report);
                continue;
            }
            Err(e) => return Err(e),
        };
        let text = raw.as_deref().unwrap_or("");
        let desired = entry_for(id, &standard);
        let (had, patched) = match patch(text, section, &desired, remove) {
            Ok(v) => v,
            Err(_) if list => {
                report["invalid"] = json!(true);
                rows.push(report);
                continue;
            }
            Err(e) => return Err(e),
        };
        report["connected"] = json!(had);
        if list {
            if let Some(o) = state.clients.get(id) {
                report["target"] = json!(o.remote.as_deref().unwrap_or("local"));
                report["current"] = json!(
                    had && o.path == path && contents(text, section)?.as_ref() == Some(&o.entry)
                );
                report["managedProfileId"] = json!(o.managed_profile_id);
                report["profile"] = json!(entry_profile(&o.entry));
            }
            rows.push(report);
            continue;
        }
        let mut owned = state.clients.get(id).cloned();
        if let Some(o) = &owned {
            if o.path != path
                || (remote.is_some() && remote != o.remote)
                || (!remove && remote != o.remote && had)
            {
                return Err(format!(
                    "The existing {id} setup belongs to another target. Disconnect it first."
                ));
            }
            if had && contents(text, section)?.as_ref() != Some(&o.entry) {
                return Err(format!(
                    "{id} Link entry was edited outside Link. Preserving it."
                ));
            }
            if !remove && o.root.is_some() && o.root != root {
                return Err("Disconnect before changing a managed skill directory".into());
            }
        } else if had && !remove {
            return Err(format!("{id} already has an unmanaged link entry"));
        }
        if !had && !remove {
            owned = None
        }
        let next = if remove {
            match &owned {
                Some(o) if had && sha256_hex(text.as_bytes()) == o.written => previous(o)?,
                Some(_) if had => Some(patched),
                _ => raw.clone(),
            }
        } else if had && owned.as_ref().is_some_and(|s| s.entry == desired) {
            raw.clone()
        } else {
            Some(patched)
        };
        if !remove && contents(next.as_deref().unwrap_or(""), section)?.as_ref() != Some(&desired) {
            return Err("Cannot validate planned entry".into());
        }
        report["changed"] = json!(next != raw);
        report["dryRun"] = json!(plan.dry);
        report["change"] = json!({"path":format!("{section}.link"),"operation":if next==raw{"keep"}else if remove{"remove"}else{"set"},"value":if remove{Value::Null}else{desired.clone()}});
        changes.push(Change {
            name: id.into(),
            path,
            raw,
            next,
            entry: desired,
            owned,
            report,
        });
    }
    if list {
        return Ok(
            json!({"clients":rows,"recommendedSkillRoot":home.join(".agents/skills"),"skillsDefault":"on-demand","next":"Preview with connect --remote NAME --client CLIENT --sync-skills DIR --dry-run"}),
        );
    }
    if changes.is_empty() {
        return Err("No selected clients were detected".into());
    }
    let mut placement =
        placements::Plan::preview(config, &plan, &changes, &home, root.clone(), &state).await?;
    if !write {
        return Ok(
            json!({"clients":changes.into_iter().map(|c|c.report).collect::<Vec<_>>(),"skills":placement.summary()}),
        );
    }
    if plan.setup.guided {
        let details = json!({"clients":changes.iter().map(|c|&c.report).collect::<Vec<_>>(),"skills":placement.summary()});
        eprintln!("{}", serde_json::to_string_pretty(&details).map_err(err)?);
        if ask("Type yes to apply this plan.")? != "yes" {
            return Ok(json!({"cancelled":true,"applied":false}));
        }
    }
    let mut probe_entry = standard.clone();
    if let Some(args) = probe_entry["args"].as_array_mut()
        && let Some(i) = args.iter().position(|v| v == "--sync-skills")
    {
        args.truncate(i);
    }
    if !remove {
        probe(&probe_entry, plan.setup).await?;
    }
    let mut written: Vec<usize> = vec![];
    let transaction: Result<(), String> = async {
        for (i, change) in changes.iter_mut().enumerate() {
            if read_file(&change.path)? != change.raw {
                return Err("Client configuration changed. Retry the plan.".into());
            }
            let mut original_backup = change.owned.as_ref().and_then(|o| o.original.clone());
            if change.raw != change.next {
                if let Some(old) = change.raw.as_deref() {
                    let path = client_dir.join("backups").join(crate::ids::new_call_id());
                    private_write(&path, old.as_bytes())?;
                    change.report["backup"] = json!(path);
                    if change.owned.is_none() {
                        original_backup = Some((path, sha256_hex(old.as_bytes())))
                    }
                }
                store(&change.path, change.next.as_deref())?;
                written.push(i);
                if read_file(&change.path)? != change.next {
                    return Err("Client write verification failed".into());
                }
            }
            if remove {
                state.clients.remove(&change.name);
            } else {
                let mut item = change.owned.clone().unwrap_or_else(|| Owned {
                    managed_profile_id: None,
                    classic: change.name == "opencode"
                        && plan.setup.opencode_format.as_deref() == Some("v1"),
                    path: change.path.clone(),
                    entry: change.entry.clone(),
                    remote: remote.clone(),
                    original: original_backup,
                    written: String::new(),
                    root: root.clone(),
                    placements: vec![],
                });
                if let Some(prior) = &change.owned
                    && change
                        .raw
                        .as_ref()
                        .is_some_and(|s| sha256_hex(s.as_bytes()) != prior.written)
                {
                    // A sibling edit must survive the next disconnect too.
                    let backup = client_dir.join("backups").join(crate::ids::new_call_id());
                    let section = if item.classic {
                        "mcp"
                    } else {
                        placements::section(&change.name)
                    };
                    let (_, preserved) =
                        patch(change.raw.as_ref().unwrap(), section, &Value::Null, true)?;
                    private_write(&backup, preserved.as_bytes())?;
                    item.original = Some((backup, sha256_hex(preserved.as_bytes())));
                }
                item.written = sha256_hex(change.next.as_deref().unwrap().as_bytes());
                if item.entry != change.entry || plan.setup.managed_profile_id.is_some() {
                    item.managed_profile_id = plan.setup.managed_profile_id.clone();
                }
                item.entry = change.entry.clone();
                item.root = root.clone();
                state.clients.insert(change.name.clone(), item);
                change.report["verified"] = json!(true);
            }
            change.report["connected"] =
                json!(!remove || change.owned.is_none() && change.report["connected"] == true);
        }
        if remove {
            placements::remove(&original, &mut state)?;
        } else {
            placement.apply(config, &mut state).await?;
            probe(&probe_entry, plan.setup).await?;
        }
        private_write(&state_path, &serde_json::to_vec(&state).map_err(err)?)?;
        Ok(())
    }
    .await;
    if let Err(reason) = transaction {
        let mut restored = placement.rollback().is_ok();
        for i in written.into_iter().rev() {
            let c = &changes[i];
            if read_file(&c.path).is_ok_and(|current| current == c.next) {
                restored &= store(&c.path, c.raw.as_deref()).is_ok()
            } else {
                restored = false
            }
        }
        return Err(if restored {
            format!("{reason}. Restored client configurations.")
        } else {
            "Setup interrupted. Existing edits were preserved. Check private client backups.".into()
        });
    }
    Ok(
        json!({"clients":changes.into_iter().map(|c|c.report).collect::<Vec<_>>(),"skills":placement.summary()}),
    )
}

pub(crate) async fn terminal_plan(
    config: &Config,
    action: &str,
    agent: Option<&str>,
    profile: Option<&Value>,
    path: Option<&str>,
    dry: bool,
) -> Result<Value, String> {
    let chosen = agent.into_iter().map(String::from).collect::<Vec<_>>();
    let setup = Setup {
        managed_profile_id: profile.and_then(|p| p["id"].as_str()).map(String::from),
        probe_path: path.map(String::from),
        ..Default::default()
    };
    run(
        config,
        Plan {
            action,
            chosen: &chosen,
            all: false,
            dry,
            profile: profile.and_then(|p| p["slug"].as_str()).map(String::from),
            transport: "stdio",
            setup: &setup,
        },
    )
    .await
}
