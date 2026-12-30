use crate::config::Config;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::process::Stdio;
use std::time::Duration;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ServiceRecord {
    pub pid: u32,
    pub url: String,
    pub host: String,
    pub port: u16,
    pub version: String,
}

pub fn managed(config: &Config) -> bool {
    #[cfg(target_os = "macos")]
    {
        super::launchd::installed(config)
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = config;
        false
    }
}
/// Serialize ownership even for two concurrent foreground starts on distinct ports.
pub fn profile_lock(config: &Config) -> Result<std::fs::File, String> {
    config.ensure_dirs().map_err(|e| e.to_string())?;
    let file = std::fs::OpenOptions::new()
        .create(true)
        // Windows LockFileEx requires more than append-only access.
        .read(true)
        .append(true)
        .open(config.data_dir.join("service.lock"))
        .map_err(|e| e.to_string())?;
    file.try_lock()
        .map_err(|_| "Link is already serving this data directory".to_owned())?;
    Ok(file)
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

    let exe =
        std::env::current_exe().map_err(|e| format!("Cannot resolve current executable: {e}"))?;
    if std::env::var_os("LINK_GATEWAY_TOKEN").is_some() {
        return Err(
            "Use mlink serve or a protected LINK_GATEWAY_TOKEN_FILE for background startup".into(),
        );
    }
    let mut cmd = std::process::Command::new(&exe);
    cmd.arg("serve")
        .arg("--key-storage")
        .arg(&config.key_storage)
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
        .stdout(Stdio::null())
        .stderr(Stdio::null());

    #[cfg(target_os = "macos")]
    if std::env::var_os("MallocSpaceEfficient").is_none() {
        cmd.env("MallocSpaceEfficient", "1");
    }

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

    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(windows_sys::Win32::System::Threading::CREATE_NO_WINDOW);
    }
    let child = cmd
        .spawn()
        .map_err(|e| format!("Failed to spawn background daemon: {e}"))?;
    let pid = child.id();

    // Wait up to 5 seconds for /health to respond
    let client = reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_millis(500))
        .build()
        .map_err(|e| e.to_string())?;
    let health_url = format!("{}/health", config.base_url());
    for _ in 0..50 {
        if let Ok(resp) = client.get(&health_url).send().await
            && resp.status().is_success()
        {
            let body: Value = resp.json().await.unwrap_or_else(|_| json!({}));
            if body["pid"] != pid {
                return Err("The endpoint belongs to another process".into());
            }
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
        "Service {pid} did not become ready at {health_url}"
    ))
}

pub struct Registration(Config);

fn remove_registration(config: &Config, pid: u32) {
    if read_service_record(config).is_some_and(|rec| rec.pid == pid) {
        let _ = std::fs::remove_file(config.service_file_path());
    }
    if std::fs::read_to_string(config.pid_file_path())
        .ok()
        .and_then(|s| s.trim().parse::<u32>().ok())
        == Some(pid)
    {
        let _ = std::fs::remove_file(config.pid_file_path());
    }
}

impl Drop for Registration {
    fn drop(&mut self) {
        remove_registration(&self.0, std::process::id());
    }
}

pub fn publish(config: &Config) -> Result<Registration, String> {
    let pid = std::process::id();
    let rec = ServiceRecord {
        pid,
        url: config.base_url(),
        host: config.host.clone(),
        port: config.port,
        version: env!("CARGO_PKG_VERSION").into(),
    };
    let temp = config.data_dir.join(format!(".service-{pid}"));
    std::fs::write(&temp, serde_json::to_vec(&rec).map_err(|e| e.to_string())?)
        .map_err(|e| e.to_string())?;
    std::fs::rename(temp, config.service_file_path()).map_err(|e| e.to_string())?;
    let registration = Registration(config.clone());
    std::fs::write(config.pid_file_path(), pid.to_string()).map_err(|e| e.to_string())?;
    Ok(registration)
}

pub async fn stop_daemon(config: &Config) -> Result<Value, String> {
    let pid = read_pid(config);
    let Some(pid) = pid else {
        return Ok(json!({ "status": "stopped", "wasRunning": false }));
    };

    if !process_alive(pid) {
        remove_registration(config, pid);
        return Ok(json!({ "status": "stopped", "pid": pid, "wasRunning": false }));
    }

    // Retain the same process object across verification and termination;
    // a recycled PID must never target the replacement process.
    #[cfg(windows)]
    let process = win::open(pid, true).map_err(|_| "Cannot open Link for shutdown")?;
    if pid <= 1
        || pid == std::process::id()
        || probe_running_daemon(config)
            .await
            .as_ref()
            .and_then(|h| h["pid"].as_u64())
            != Some(pid as u64)
    {
        return Err("Refusing to stop an unverified process".into());
    }
    #[cfg(windows)]
    win::stop(process).await?;
    // Even SIGKILL is asynchronous. Don't unregister or restart while the
    // previous process may still hold the profile lock and listener.
    #[cfg(unix)]
    for (signal, seconds) in [(libc::SIGTERM, 3), (libc::SIGKILL, 2)] {
        if !process_alive(pid) {
            break;
        }
        unsafe {
            libc::kill(pid as i32, signal);
        }
        let deadline = tokio::time::Instant::now() + Duration::from_secs(seconds);
        while process_alive(pid) && tokio::time::Instant::now() < deadline {
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }
    if process_alive(pid) {
        return Err("Link did not stop in time. Check mlink service status.".into());
    }

    remove_registration(config, pid);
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
    probe_record(&read_service_record(config)?).await
}

const FAST_PROBE: Duration = Duration::from_millis(400);
pub(crate) const SLOW: &str = "Local gateway health check timed out.";
pub(crate) const UNREACHABLE: &str = "Cannot reach the local gateway.";

pub(crate) async fn probe_record(rec: &ServiceRecord) -> Option<Value> {
    probe_once(rec, FAST_PROBE).await.ok()
}

// Only client preflight may wait out a loopback stall. Service lifecycle
// polling keeps its short deadline and no user operation enters this retry.
pub(crate) async fn verified_local(config: &Config) -> Result<ServiceRecord, &'static str> {
    let rec = read_service_record(config).ok_or("Missing or invalid local service record.")?;
    if rec.port == 0 || rec.url != format!("http://127.0.0.1:{}", rec.port) {
        return Err("Invalid local gateway address.");
    }
    let deadline = tokio::time::Instant::now() + Duration::from_secs(4);
    match probe_once(&rec, FAST_PROBE).await {
        Err(SLOW | UNREACHABLE) => {
            if read_service_record(config).as_ref() != Some(&rec) {
                return Err("Local service changed during verification.");
            }
            tokio::time::timeout_at(deadline, probe_once(&rec, Duration::from_secs(4)))
                .await
                .map_err(|_| SLOW)??;
        }
        result => {
            result?;
        }
    }
    if read_service_record(config).as_ref() != Some(&rec) {
        return Err("Local service changed during verification.");
    }
    Ok(rec)
}

async fn probe_once(rec: &ServiceRecord, timeout: Duration) -> Result<Value, &'static str> {
    if !process_alive(rec.pid) {
        return Err("Local gateway process is no longer running.");
    }
    let client = reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(timeout)
        .build()
        .map_err(|_| "Cannot create local health client.")?;
    let transport = |e: reqwest::Error| if e.is_timeout() { SLOW } else { UNREACHABLE };
    let resp = client
        .get(format!("{}/health", rec.url))
        .send()
        .await
        .map_err(transport)?;
    if !resp.status().is_success() {
        return Err("Local gateway health check returned an HTTP error.");
    }
    let bytes = resp.bytes().await.map_err(transport)?;
    let health: Value =
        serde_json::from_slice(&bytes).map_err(|_| "Invalid local gateway health response.")?;
    if health["name"] != "link"
        || health.get("pid").and_then(|v| v.as_u64()) != Some(rec.pid as u64)
    {
        return Err("Local gateway identity mismatch.");
    }
    if health["status"] != "ready" {
        return Err("Local gateway is not ready.");
    }
    Ok(health)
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

pub(super) fn process_alive(pid: u32) -> bool {
    if pid <= 1 || (cfg!(unix) && pid > i32::MAX as u32) {
        return false;
    }
    #[cfg(unix)]
    {
        if unsafe { libc::kill(pid as i32, 0) } != 0 {
            return false;
        }
        // A zombie still passes kill(0), but has released its listener and lock.
        // If process metadata is unavailable, keep the conservative signal result.
        #[cfg(target_os = "linux")]
        if let Ok(stat) = std::fs::read(format!("/proc/{pid}/stat"))
            // comm can itself contain spaces, parentheses and non-UTF-8 bytes.
            && let Some(fields) = stat.rsplit(|&b| b == b')').next()
            && fields.starts_with(b" Z ")
        {
            return false;
        }
        #[cfg(target_os = "macos")]
        {
            let mut info: libc::proc_bsdinfo = unsafe { std::mem::zeroed() };
            let size = std::mem::size_of_val(&info) as libc::c_int;
            let read = unsafe {
                libc::proc_pidinfo(
                    pid as i32,
                    libc::PROC_PIDTBSDINFO,
                    1, // Include zombies in the lookup.
                    (&raw mut info).cast(),
                    size,
                )
            };
            if read == size && info.pbi_status == libc::SZOMB {
                return false;
            }
        }
        true
    }
    #[cfg(windows)]
    {
        match win::open(pid, false) {
            Ok(process) => win::running(&process),
            // Access denied isn't proof of exit. Keep the registration and
            // require a successful health probe before trusting it.
            Err(e) => e.kind() == std::io::ErrorKind::PermissionDenied,
        }
    }
    #[cfg(not(any(unix, windows)))]
    false
}

#[cfg(windows)]
mod win {
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
    use windows_sys::Win32::{
        Foundation::WAIT_TIMEOUT,
        System::Threading::{
            OpenProcess, PROCESS_SYNCHRONIZE, PROCESS_TERMINATE, TerminateProcess,
            WaitForSingleObject,
        },
    };
    pub(super) fn open(pid: u32, terminate: bool) -> std::io::Result<OwnedHandle> {
        let rights = PROCESS_SYNCHRONIZE | if terminate { PROCESS_TERMINATE } else { 0 };
        // SAFETY: a successful OpenProcess returns an owned handle, closed by Drop.
        let raw = unsafe { OpenProcess(rights, 0, pid) };
        if raw.is_null() {
            return Err(std::io::Error::last_os_error());
        }
        Ok(unsafe { OwnedHandle::from_raw_handle(raw) })
    }
    pub(super) fn running(handle: &OwnedHandle) -> bool {
        // SAFETY: the borrowed handle has SYNCHRONIZE access and stays open.
        unsafe { WaitForSingleObject(handle.as_raw_handle(), 0) == WAIT_TIMEOUT }
    }
    pub(super) async fn stop(handle: OwnedHandle) -> Result<(), String> {
        // SAFETY: this handle was opened before verifying Link's health and PID.
        if unsafe { TerminateProcess(handle.as_raw_handle(), 0) } == 0 && running(&handle) {
            return Err("Could not stop the verified Link process".into());
        }
        for _ in 0..50 {
            if !running(&handle) {
                return Ok(());
            }
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        }
        Err("Link did not stop in time".into())
    }
}
