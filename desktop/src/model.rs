//! The display only needs public labels and scalar state. Keep the wire
//! projection small and fetch one schema when its disclosure is opened.
use chrono::{DateTime, Local};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Rule {
    Approve,
    Ask,
    Block,
}
impl Rule {
    pub const CHOICES: [Option<Self>; 4] = [
        Some(Self::Approve),
        Some(Self::Ask),
        Some(Self::Block),
        None,
    ];
    pub fn title(self) -> &'static str {
        match self {
            Self::Approve => "Always run",
            Self::Ask => "Require approval",
            Self::Block => "Block",
        }
    }
    pub fn name(self) -> &'static str {
        match self {
            Self::Approve => "approve",
            Self::Ask => "ask",
            Self::Block => "block",
        }
    }
}
#[derive(Deserialize)]
pub struct Tool {
    pub path: String,
    pub kind: String,
    #[serde(rename = "override")]
    pub custom: Option<Rule>,
    pub policy: Rule,
    pub inherited: Option<Rule>,
}
impl Tool {
    pub fn label(&self) -> &str {
        self.path.rsplit('.').next().unwrap_or(&self.path)
    }
}
#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Auth {
    pub state: String,
    pub can_refresh: bool,
    pub can_refresh_silently: bool,
    pub pending_until: Option<String>,
    pub last_refreshed_at: Option<String>,
    pub last_verified_at: Option<String>,
    pub expires_at: Option<String>,
    pub last_failure: Option<String>,
}
impl Auth {
    pub fn pending(&self) -> bool {
        self.pending_until.is_some()
    }
    pub fn waiting(&self) -> bool {
        self.state == "waiting_for_browser"
    }
    pub fn warning(&self) -> bool {
        matches!(
            self.state.as_str(),
            "expired" | "sign_in_required" | "failed"
        )
    }
    pub fn action(&self) -> &'static str {
        if self.waiting() {
            "Cancel"
        } else if self.pending() {
            "Renewing…"
        } else if self.can_refresh_silently {
            "Refresh token"
        } else {
            "Sign in"
        }
    }
    pub fn receipt(&self) -> (&'static str, Option<&str>) {
        if self.last_refreshed_at.is_none() && self.last_verified_at.is_some() {
            ("Last verified", self.last_verified_at.as_deref())
        } else {
            ("Last refreshed", self.last_refreshed_at.as_deref())
        }
    }
}
pub fn local_time(raw: Option<&str>) -> Option<String> {
    DateTime::parse_from_rfc3339(raw?)
        .ok()
        .map(|t| t.with_timezone(&Local).format("%b %-d, %H:%M").to_string())
}
#[derive(Deserialize)]
pub struct Server {
    pub address: String,
    pub label: String,
    pub transport: String,
    #[serde(default)]
    pub auth: Auth,
    #[serde(rename = "override")]
    pub custom: Option<Rule>,
    pub tools: Vec<Tool>,
}
impl Server {
    pub fn transport(&self) -> &str {
        match self.transport.as_str() {
            "remote" | "http" => "HTTP",
            "stdio" => "STDIO",
            s => s,
        }
    }
}
#[derive(Default, Deserialize)]
pub struct Catalog {
    #[serde(default)]
    pub version: String,
    pub revision: String,
    pub servers: Vec<Server>,
    #[serde(default)]
    pub endpoint: String,
    #[serde(default)]
    pub context: Option<String>,
}
#[derive(Deserialize, Default)]
#[serde(default)]
pub struct Description {
    pub description: String,
    pub signature: String,
}
