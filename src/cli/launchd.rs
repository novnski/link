//! Per-profile macOS service. The LaunchAgent contains only startup options.
//! Commands never pass a bearer, account or encryption key to launchctl.
use super::daemon::{daemon_status, probe_running_daemon, read_service_record};
use crate::{config::Config, ids::sha256_hex};
use serde_json::{Value, json};
use std::{
    fs, io::Write, os::unix::fs::OpenOptionsExt, path::PathBuf, process::Command, time::Duration,
};

struct Agent {
    label: String,
    domain: String,
    file: PathBuf,
    root: PathBuf,
}
fn escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}
fn io(e: std::io::Error) -> String {
    e.to_string()
}
impl Agent {
    fn new(c: &Config) -> Result<Self, String> {
        let root = c.data_dir.canonicalize().map_err(io)?;
        let id = sha256_hex(root.as_os_str().as_encoded_bytes());
        let label = format!("io.github.novnski.link.{}", &id[..16]);
        let domain = format!("gui/{}", unsafe { libc::geteuid() });
        let file = PathBuf::from(std::env::var_os("HOME").ok_or("Missing HOME")?)
            .join("Library/LaunchAgents")
            .join(format!("{label}.plist"));
        Ok(Self {
            label,
            domain,
            file,
            root,
        })
    }
    fn plist(&self, c: &Config, port: u16) -> Result<String, String> {
        let exe = super::installed_executable().map_err(io)?;
        let bin = escape(exe.to_str().ok_or("Invalid program path")?);
        let root = escape(self.root.to_str().ok_or("Invalid profile path")?);
        let path = escape(&std::env::var("PATH").unwrap_or_else(|_| "/usr/bin:/bin".into()));
        let storage = escape(&c.key_storage);
        Ok(format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "https://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>Label</key><string>{}</string>
<key>ProgramArguments</key><array><string>{bin}</string><string>serve</string><string>--key-storage</string><string>{storage}</string><string>--bind</string><string>127.0.0.1</string><string>--port</string><string>{port}</string><string>--approvals</string><string>model</string></array>
<key>WorkingDirectory</key><string>{root}</string>
<key>EnvironmentVariables</key><dict>
<key>PATH</key><string>{path}</string>
<key>LINK_DATA_DIR</key><string>{root}</string>
<key>LINK_ACTIVITY</key><string>off</string>
<key>DO_NOT_TRACK</key><string>1</string>
<key>OTEL_SDK_DISABLED</key><string>true</string>
<key>MallocSpaceEfficient</key><string>1</string>
</dict>
<key>RunAtLoad</key><true/>
<key>KeepAlive</key><dict><key>SuccessfulExit</key><false/></dict>
<key>Umask</key><integer>63</integer>
</dict></plist>"#,
            self.label
        ))
    }
    fn target(&self) -> String {
        format!("{}/{}", self.domain, self.label)
    }
    fn ctl(&self, args: &[&str]) -> Result<bool, String> {
        Ok(Command::new("/bin/launchctl")
            .env_remove("LINK_GATEWAY_TOKEN")
            .env_remove("LINK_GATEWAY_TOKEN_FILE")
            .args(args)
            .output()
            .map_err(io)?
            .status
            .success())
    }
    fn loaded(&self) -> Result<bool, String> {
        self.ctl(&["print", &self.target()])
    }
    fn verify(&self) -> Result<(), String> {
        use std::os::unix::fs::MetadataExt;
        let meta = self.file.symlink_metadata().map_err(io)?;
        if !meta.is_file() || meta.uid() != unsafe { libc::geteuid() } || meta.mode() & 0o022 != 0 {
            return Err("Unsafe Link service file".into());
        }
        let xml = fs::read_to_string(&self.file).map_err(io)?;
        if !xml.contains(&format!("<key>Label</key><string>{}</string>", self.label))
            || !xml.contains(&format!(
                "<key>LINK_DATA_DIR</key><string>{}</string>",
                escape(self.root.to_str().ok_or("Invalid profile path")?)
            ))
        {
            return Err("Cannot confirm ownership of this service".into());
        }
        Ok(())
    }
    async fn stop(&self, c: &Config) -> Result<Value, String> {
        self.verify()?;
        let previous = read_service_record(c);
        if self.loaded()? && !self.ctl(&["bootout", &self.target()])? && self.loaded()? {
            return Err("Failed to unload the Link user service".into());
        }
        for _ in 0..100 {
            if !self.loaded()?
                && previous
                    .as_ref()
                    .is_none_or(|p| !super::daemon::process_alive(p.pid))
            {
                return Ok(json!({"status":"stopped","manager":"launchd"}));
            }
            if !self.loaded()? && probe_running_daemon(c).await.is_none() {
                return Ok(json!({"status":"stopped","manager":"launchd"}));
            }
            tokio::time::sleep(Duration::from_millis(80)).await;
        }
        Err("Link did not stop in time".into())
    }
    async fn start(&self, c: &Config) -> Result<Value, String> {
        self.verify()?;
        if self.loaded()? {
            if probe_running_daemon(c).await.is_none()
                && !self.ctl(&["kickstart", &self.target()])?
            {
                return Err("Could not start the registered service".into());
            }
        } else {
            let file = self.file.to_str().ok_or("Invalid launch agent path")?;
            for _ in 0..20 {
                if self.ctl(&["bootstrap", &self.domain, file])? || self.loaded()? {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(125)).await;
            }
        }
        for _ in 0..80 {
            if let Some(health) = probe_running_daemon(c).await {
                let mut info = daemon_status(c).await;
                info["manager"] = json!("launchd");
                info["pid"] = health["pid"].clone();
                return Ok(info);
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        Err("Link service did not become ready. Check the configured port and binary.".into())
    }
}

pub fn installed(c: &Config) -> bool {
    Agent::new(c).is_ok_and(|a| a.file.exists())
}

pub async fn install(c: &Config, port: u16) -> Result<Value, String> {
    if port == 0 {
        return Err("Choose a nonzero local port".into());
    }
    if c.encryption_key_hex.is_some() {
        return Err("A launch agent requires a file-backed vault key".into());
    }
    c.ensure_dirs().map_err(io)?;
    let a = Agent::new(c)?;
    if a.file.exists() || a.loaded()? || probe_running_daemon(c).await.is_some() {
        return Err(
            "A service already exists for this profile. Check mlink service status.".into(),
        );
    }
    // Preflight the port before registering a job with KeepAlive.
    drop(
        std::net::TcpListener::bind(("127.0.0.1", port))
            .map_err(|_| "Local service port is busy")?,
    );
    let body = a.plist(c, port)?;
    fs::create_dir_all(a.file.parent().ok_or("Invalid service directory")?).map_err(io)?;
    let mut f = fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(&a.file)
        .map_err(io)?;
    if let Err(e) = f.write_all(body.as_bytes()).and_then(|_| f.sync_all()) {
        let _ = fs::remove_file(&a.file);
        return Err(io(e));
    }
    drop(f);
    let result = a.start(c).await;
    if result.is_err() && a.stop(c).await.is_ok() {
        fs::remove_file(&a.file).map_err(io)?
    }
    result
}
pub async fn manage(c: &Config, action: &super::ServiceAction) -> Result<Value, String> {
    use super::ServiceAction::*;
    let a = Agent::new(c)?;
    match action {
        Install { .. } => Err("Link service already installed".into()),
        Uninstall => {
            let status = a.stop(c).await?;
            fs::remove_file(&a.file).map_err(io)?;
            Ok(status)
        }
        Stop => a.stop(c).await,
        Restart { .. } => {
            a.stop(c).await?;
            a.start(c).await
        }
        Start(_) => a.start(c).await,
        Status => {
            let mut status = daemon_status(c).await;
            status["manager"] = json!("launchd");
            status["label"] = json!(a.label);
            Ok(status)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn login_job_uses_selected_key_storage_without_installing() {
        let temp = tempfile::tempdir().unwrap();
        let mut config = Config::load().with_data_dir(temp.path());
        config.key_storage = "file".into();
        let body = Agent::new(&config).unwrap().plist(&config, 4312).unwrap();
        assert!(body.contains("<string>--key-storage</string><string>file</string>"));
        assert!(body.contains("<key>MallocSpaceEfficient</key><string>1</string>"));
    }
}
