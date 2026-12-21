//! Explicit local configuration changes only. No discovery-time writes.
use crate::config::Config;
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

fn targets() -> Result<Vec<(&'static str, PathBuf, &'static str)>, String> {
    let home = PathBuf::from(
        std::env::var_os("HOME")
            .or_else(|| std::env::var_os("USERPROFILE"))
            .ok_or("Missing home directory")?,
    );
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
        ("codex", home.join(".codex/config.toml"), "mcp_servers"),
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
        let servers = root
            .as_object_mut()
            .ok_or("Expected a JSON object")?
            .entry(section)
            .or_insert(json!({}))
            .as_object_mut()
            .ok_or("Expected a server map")?;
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
async fn verify(entry: &Value) -> Result<(), String> {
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
        child
            .stdin
            .take()
            .ok_or("Cannot write to Link")?
            .write_all(format!("{hello}\n").as_bytes())
            .await
            .map_err(|_| "Cannot send initialize")?;
        let out = child
            .wait_with_output()
            .await
            .map_err(|_| "Handshake failed")?;
        serde_json::from_slice(&out.stdout).map_err(|_| "Invalid initialize response")?
    };
    if response["result"]["serverInfo"]["name"] != "Link" {
        return Err("Link initialize failed".into());
    }
    Ok(())
}

pub async fn run(
    config: &Config,
    action: &str,
    chosen: &[String],
    all: bool,
    dry: bool,
    profile: Option<String>,
    transport: &str,
) -> Result<Value, String> {
    let exe = super::installed_executable().map_err(|e| e.to_string())?;
    let mut args = vec![
        "--data-dir".to_string(),
        config.data_dir.to_string_lossy().into_owned(),
        "mcp".into(),
    ];
    if let Some(name) = profile.as_ref() {
        if !crate::ids::validate_slug(name) {
            return Err("Invalid profile".into());
        }
        args.extend(["--profile".into(), name.clone()]);
    }
    let mut result = Vec::new();
    let targets = targets()?;
    if chosen
        .iter()
        .any(|c| !targets.iter().any(|(n, _, _)| n == c))
    {
        return Err("Unknown client. Use mlink clients.".into());
    }
    for (id, path, section) in targets {
        let detected = path.is_file()
            || path.parent().is_some_and(|p| {
                p.is_dir() && p != Path::new(&std::env::var_os("HOME").unwrap_or_default())
            })
            || id == "claude-code" && path.with_file_name(".claude").is_dir();
        if action != "clients" && !(all && detected || chosen.iter().any(|c| c == id)) {
            continue;
        }
        if fs::symlink_metadata(&path).is_ok_and(|m| !m.is_file()) {
            return Err("Refusing non-regular client configuration".into());
        }
        let exists = path.is_file();
        let raw = if exists {
            fs::read_to_string(&path).map_err(|_| "Cannot read client configuration")?
        } else {
            String::new()
        };
        let mut entry = json!({"command":exe,"args":args});
        if id == "vscode" {
            entry["type"] = json!("stdio")
        }
        if transport == "http" {
            if id != "codex" {
                return Err(
                    "Use stdio for this client. HTTP configuration is supported for Codex.".into(),
                );
            }
            let port = super::daemon::read_service_record(config).map_or(config.port, |r| r.port);
            entry = json!({"url":format!("http://127.0.0.1:{port}/mcp{}",profile.as_ref().map(|s|format!("/{s}")).unwrap_or_default()),"bearer_token_env_var":"LINK_SERVER_TOKEN"});
        }
        let remove = action == "disconnect";
        let (had, next) = match patch(&raw, section, &entry, remove) {
            Ok(v) => v,
            Err(_) if action == "clients" => {
                result.push(json!({"client":id,"path":path,"detected":detected,"invalid":true}));
                continue;
            }
            Err(e) => return Err(e),
        };
        let mut report = json!({"client":id,"path":path,"detected":detected,"connected":had});
        if action != "clients" {
            let changed = if remove { had } else { raw != next };
            report["changed"] = json!(changed);
            report["dryRun"] = json!(dry);
            report["change"] = json!({"path":format!("{section}.link"),"operation":if remove{"remove"}else{"set"},"value":if remove{Value::Null}else{entry.clone()}});
            if !dry {
                if !remove {
                    tokio::time::timeout(Duration::from_secs(10), verify(&entry))
                        .await
                        .map_err(|_| "Initialize timed out")??;
                }
                if changed {
                    if exists {
                        let backup = path.with_file_name(format!(
                            "{}.link-{}.bak",
                            path.file_name().unwrap().to_string_lossy(),
                            chrono::Utc::now().timestamp_micros()
                        ));
                        private_write(&backup, raw.as_bytes())?;
                        report["backup"] = json!(backup);
                    }
                    private_write(&path, next.as_bytes())?;
                }
                if !remove {
                    let probe = tokio::time::timeout(Duration::from_secs(10), verify(&entry)).await;
                    if !matches!(probe, Ok(Ok(()))) {
                        if changed {
                            if exists {
                                private_write(&path, raw.as_bytes())?
                            } else {
                                fs::remove_file(&path).map_err(|e| e.to_string())?
                            }
                        }
                        return Err("Handshake failed. Restored prior configuration.".into());
                    }
                    report["verified"] = json!(true);
                }
                report["connected"] = json!(!remove);
            }
        }
        result.push(report);
    }
    if action != "clients" && !all && chosen.is_empty() {
        return Err("Specify --client NAME or --all".into());
    }
    Ok(json!({"clients":result}))
}
