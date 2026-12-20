use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ApprovalMode {
    /// Auto-approve tool approvals (still pauses on explicit `ctx.elicit` input requests).
    Automatic,
    /// Return `approval-required` / `input-required` to the MCP caller, resumed via `resume`.
    #[default]
    Model,
}

impl std::str::FromStr for ApprovalMode {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.to_ascii_lowercase().as_str() {
            "automatic" | "auto" => Ok(Self::Automatic),
            "model" => Ok(Self::Model),
            other => Err(format!(
                "invalid approval mode '{other}' (expected 'automatic' or 'model')"
            )),
        }
    }
}

#[derive(Debug, Clone)]
pub struct Config {
    pub data_dir: PathBuf,
    pub private_hosts: Vec<String>,
    pub host: String,
    pub port: u16,
    pub approval_mode: ApprovalMode,
    pub max_tool_calls: usize,
    pub max_result_bytes: usize,
    pub timeout_ms: u64,
    pub js_memory_limit_bytes: usize,
    pub encryption_key_hex: Option<String>,
}

impl Config {
    pub fn load() -> Self {
        let data_dir = env_first(&["LINK_DATA_DIR", "EXECUTOR_DATA_DIR"])
            .map(PathBuf::from)
            .unwrap_or_else(default_data_dir);

        let host =
            env_first(&["LINK_BIND", "LINK_HOST_BIND"]).unwrap_or_else(|| "127.0.0.1".to_string());

        let port = env_first(&["LINK_PORT", "EXECUTOR_PORT"])
            .and_then(|v| v.parse::<u16>().ok())
            .unwrap_or(4312);

        let approval_mode = env_first(&["LINK_APPROVALS", "LINK_APPROVAL_MODE"])
            .and_then(|v| v.parse::<ApprovalMode>().ok())
            .unwrap_or(ApprovalMode::Model);

        let max_tool_calls = env_first(&["LINK_MCP_MAX_TOOL_CALLS", "EXECUTOR_MCP_MAX_TOOL_CALLS"])
            .and_then(|v| v.parse::<usize>().ok())
            .unwrap_or(100);

        let timeout_ms = env_first(&["LINK_MCP_TIMEOUT_MS", "EXECUTOR_MCP_TIMEOUT_MS"])
            .and_then(|v| v.parse::<u64>().ok())
            .unwrap_or(300_000);

        let js_memory_limit_bytes = env_first(&["LINK_JS_MEMORY_MB"])
            .and_then(|v| v.parse::<usize>().ok())
            .map(|mb| mb.clamp(2, 64) * 1024 * 1024)
            .unwrap_or(8 * 1024 * 1024);

        let encryption_key_hex = env_first(&["LINK_ENCRYPTION_KEY", "EXECUTOR_ENCRYPTION_KEY"]);

        Self {
            data_dir,
            private_hosts: env_first(&["LINK_ALLOW_PRIVATE_HOSTS"])
                .unwrap_or_default()
                .split(',')
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .collect(),
            host,
            port,
            approval_mode,
            max_tool_calls,
            max_result_bytes: env_first(&["LINK_MCP_MAX_RESULT_BYTES"])
                .and_then(|s| s.parse().ok())
                .unwrap_or(65536),
            timeout_ms,
            js_memory_limit_bytes,
            encryption_key_hex,
        }
    }

    pub fn db_path(&self) -> PathBuf {
        self.data_dir.join("link.db")
    }

    pub fn app_db_dir(&self) -> PathBuf {
        self.data_dir.join("app_dbs")
    }

    pub fn key_file_path(&self) -> PathBuf {
        self.data_dir.join("keys.json")
    }

    pub fn pid_file_path(&self) -> PathBuf {
        self.data_dir.join("link.pid")
    }

    pub fn service_file_path(&self) -> PathBuf {
        self.data_dir.join("service.json")
    }

    pub fn ensure_dirs(&self) -> std::io::Result<()> {
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            std::fs::DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(&self.data_dir)?;
        }
        #[cfg(not(unix))]
        std::fs::create_dir_all(&self.data_dir)?;
        std::fs::create_dir_all(self.app_db_dir())?;
        Ok(())
    }

    pub fn base_url(&self) -> String {
        let host = if self.host == "0.0.0.0" || self.host == "::" {
            "127.0.0.1"
        } else {
            &self.host
        };
        format!("http://{}:{}", host, self.port)
    }

    pub fn with_data_dir(mut self, dir: impl AsRef<Path>) -> Self {
        self.data_dir = dir.as_ref().to_path_buf();
        self
    }
}

pub fn default_data_dir() -> PathBuf {
    if let Ok(home) = std::env::var("HOME") {
        PathBuf::from(home).join(".link")
    } else if let Ok(profile) = std::env::var("USERPROFILE") {
        PathBuf::from(profile).join(".link")
    } else {
        PathBuf::from(".link")
    }
}

pub fn env_first(keys: &[&str]) -> Option<String> {
    for k in keys {
        if let Ok(v) = std::env::var(k) {
            let trimmed = v.trim();
            if !trimmed.is_empty() {
                return Some(trimmed.to_string());
            }
        }
    }
    None
}
