//! Off-line display recognition only. Our bundled mark IDs are not provider
//! identifiers, authority boundaries, endpoint allowlists, or credentials.
use serde_json::{Value, json};
use std::sync::LazyLock;
use url::Url;
static INDEX: LazyLock<Value> = LazyLock::new(|| {
    serde_json::from_str(include_str!("art/index.json")).expect("bundled mark index")
});

pub(crate) fn names() -> &'static Value {
    &INDEX["names"]
}
pub fn allowed(name: &str) -> bool {
    matches!(name, "auto" | "generic") || names().get(name).is_some()
}
pub(crate) fn client(name: &str) -> &'static str {
    let key = name
        .chars()
        .filter(|c| !matches!(c, ' ' | '-' | '_'))
        .collect::<String>()
        .to_ascii_lowercase();
    match key.as_str() {
        "codex" | "codexcli" | "openaicodex" | "codexclirs" | "codexdesktop" => "codex",
        "claudecode" | "claudecli" => "claudecode",
        "claude" | "claudedesktop" | "claudeai" => "claude",
        "visualstudiocode" | "vscode" | "vscodeinsiders" => "vscode",
        "cursor" | "cursoride" => "cursor",
        "zed" => "zed",
        "antigravity" | "googleantigravity" => "antigravity",
        "windsurf" => "windsurf",
        "gemini" | "geminicli" => "geminicli",
        "opencode" | "opencodeai" => "opencode",
        _ => "generic",
    }
}
pub(crate) fn endpoint(raw: &str) -> Value {
    let none = || json!({"brand":"generic"});
    let raw = raw.trim();
    let Ok(url) = Url::parse(raw).or_else(|_| Url::parse(&format!("https://{raw}"))) else {
        return none();
    };
    if url.scheme() != "https"
        || !url.username().is_empty()
        || url.password().is_some()
        || url.port().is_some()
    {
        return none();
    }
    let Some(host) = url.domain() else {
        return none();
    };
    let normalized = host.strip_suffix('.').unwrap_or(host);
    let exact = normalized.strip_prefix("www.").unwrap_or(normalized);
    let parts = url
        .path()
        .trim_start_matches('/')
        .split('/')
        .take(2)
        .collect::<Vec<_>>();
    let path = format!("{exact}/{}", parts.join("/").to_ascii_lowercase());
    let short = format!("{exact}/{}", parts[0].to_ascii_lowercase());
    for key in [path.as_str(), short.as_str(), exact] {
        if let Some(brand) = INDEX["hosts"][key].as_str() {
            return json!({"brand":brand,"host":exact});
        }
    }
    // Never surface a workspace prefix, custom hostname, path or query.
    if exact
        .strip_suffix(".slack.com")
        .is_some_and(|v| !v.is_empty() && !v.contains('.'))
    {
        return json!({"brand":"slack","host":"slack.com"});
    }
    none()
}
