use crate::config::Config;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::process::Stdio;
use std::time::Duration;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ServiceRecord {
    pub pid: u32,
    pub url: String,
    pub host: String,
    pub port: u16,
    pub version: String,
}

pub async fn start_daemon(config: &Config) -> Result<Value, String> {
    config.ensure_dirs().map_err(|e| e.to_string())?;

    if let Some(status) = probe_running_daemon(config).await {
        return Ok(json!({
            "status": "running",
            "alreadyRunning": true,
            "service": status,
        }));
    }

    let exe = std::env::current_exe().map_err(|e| format!("Cannot resolve current executable: {e}"))?;
    let log_file = config.data_dir.join("daemon.log");
    let out_file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&log_file)
        .map_err(|e| format!("Failed to open daemon log: {e}"))?;
    let err_file = out_file.try_clone().map_err(|e| e.to_string())?;

    let mut cmd = std::process::Command::new(&exe);
    cmd.arg("serve")
        .arg("--bind")
        .arg(&config.host)
        .arg("--port")
        .arg(config.port.to_string())
        .arg("--data-dir")
        .arg(&config.data_dir)
        .arg("--approvals")
        .arg(match config.approval_mode {
            crate::config::ApprovalMode::Automatic => "automatic",
            crate::config::ApprovalMode::Model => "model",
        })
        .stdin(Stdio::null())
        .stdout(Stdio::from(out_file))
        .stderr(Stdio::from(err_file));

    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        unsafe {
            cmd.pre_exec(|| {
                libc::setsid();
                Ok(())
            });
        }
    }

    let child = cmd
        .spawn()
        .map_err(|e| format!("Failed to spawn background daemon: {e}"))?;
    let pid = child.id();

    let rec = ServiceRecord {
        pid,
        url: config.base_url(),
        host: config.host.clone(),
        port: config.port,
        version: env!("CARGO_PKG_VERSION").to_string(),
    };
    let _ = std::fs::write(
        config.service_file_path(),
        serde_json::to_string_pretty(&rec).unwrap_or_default(),
    );
    let _ = std::fs::write(config.pid_file_path(), pid.to_string());

    // Wait up to 5 seconds for /health to respond
    let client = reqwest::Client::builder()
        .timeout(Duration::from_millis(500))
        .build()
        .map_err(|e| e.to_string())?;
    let health_url = format!("{}/health", config.base_url());
    for _ in 0..50 {
        if let Ok(resp) = client.get(&health_url).send().await
            && resp.status().is_success()
        {
            let body: Value = resp.json().await.unwrap_or_else(|_| json!({}));
            return Ok(json!({
                "status": "started",
                "pid": pid,
                "url": config.base_url(),
                "mcpUrl": format!("{}/mcp", config.base_url()),
                "health": body,
            }));
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }

    Err(format!(
        "Daemon spawned (pid {pid}) but did not become healthy at {health_url}. Check {}",
        log_file.display()
    ))
}

pub async fn stop_daemon(config: &Config) -> Result<Value, String> {
    let pid = read_pid(config);
    let Some(pid) = pid else {
        return Ok(json!({ "status": "stopped", "wasRunning": false }));
    };

    if !process_alive(pid) {
        let _ = std::fs::remove_file(config.pid_file_path());
        let _ = std::fs::remove_file(config.service_file_path());
        return Ok(json!({ "status": "stopped", "pid": pid, "wasRunning": false }));
    }

    #[cfg(unix)]
    unsafe {
        libc::kill(pid as i32, libc::SIGTERM);
    }

    // Wait up to 3s for exit
    for _ in 0..30 {
        if !process_alive(pid) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }

    #[cfg(unix)]
    if process_alive(pid) {
        unsafe {
            libc::kill(pid as i32, libc::SIGKILL);
        }
    }

    let _ = std::fs::remove_file(config.pid_file_path());
    let _ = std::fs::remove_file(config.service_file_path());
    Ok(json!({ "status": "stopped", "pid": pid, "wasRunning": true }))
}

pub async fn daemon_status(config: &Config) -> Value {
    if let Some(health) = probe_running_daemon(config).await {
        let url = read_service_url(config).unwrap_or_else(|| config.base_url());
        json!({
            "status": "running",
            "url": url,
            "mcpUrl": format!("{url}/mcp"),
            "health": health,
        })
    } else {
        json!({
            "status": "stopped",
            "dataDir": config.data_dir,
        })
    }
}

/// Probe ONLY the daemon registered for THIS data directory (`service.json`), verifying PID identity
/// so different `--data-dir` instances never accidentally talk to the wrong daemon on port 4312!
pub async fn probe_running_daemon(config: &Config) -> Option<Value> {
    let rec = read_service_record(config)?;
    if !process_alive(rec.pid) {
        return None;
    }
    let client = reqwest::Client::builder()
        .timeout(Duration::from_millis(400))
        .build()
        .ok()?;
    let resp = client.get(format!("{}/health", rec.url)).send().await.ok()?;
    if !resp.status().is_success() {
        return None;
    }
    let health = resp.json::<Value>().await.ok()?;
    if health.get("pid").and_then(|v| v.as_u64()) != Some(rec.pid as u64) {
        return None;
    }
    Some(health)
}

pub fn read_service_record(config: &Config) -> Option<ServiceRecord> {
    let raw = std::fs::read_to_string(config.service_file_path()).ok()?;
    serde_json::from_str(&raw).ok()
}

pub fn read_service_url(config: &Config) -> Option<String> {
    let rec = read_service_record(config)?;
    if process_alive(rec.pid) {
        Some(rec.url)
    } else {
        None
    }
}

fn read_pid(config: &Config) -> Option<u32> {
    if let Ok(raw) = std::fs::read_to_string(config.pid_file_path())
        && let Ok(p) = raw.trim().parse::<u32>()
    {
        return Some(p);
    }
    read_service_record(config).map(|rec| rec.pid)
}

fn process_alive(pid: u32) -> bool {
    #[cfg(unix)]
    unsafe {
        libc::kill(pid as i32, 0) == 0
    }
    #[cfg(not(unix))]
    {
        let _ = pid;
        false
    }
}
