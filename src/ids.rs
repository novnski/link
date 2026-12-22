use rand::RngCore;
use sha2::{Digest, Sha256};

fn random_hex(bytes: usize) -> String {
    let mut buf = vec![0u8; bytes];
    rand::rng().fill_bytes(&mut buf);
    hex::encode(buf)
}

pub fn new_app_id() -> String {
    format!("app_{}", random_hex(10))
}

pub fn new_deployment_id() -> String {
    format!("dpl_{}", random_hex(10))
}

pub fn new_account_id() -> String {
    format!("acc_{}", random_hex(10))
}

pub fn new_approval_id() -> String {
    format!("apr_{}", random_hex(12))
}

pub fn new_elicitation_id() -> String {
    format!("elc_{}", random_hex(12))
}

pub fn new_call_id() -> String {
    format!("cal_{}", random_hex(10))
}

pub fn new_schedule_id() -> String {
    format!("sch_{}", random_hex(8))
}

pub fn new_webhook_id() -> String {
    format!("whk_{}", random_hex(8))
}

pub fn new_commit_hash(files: &[(String, String)], parent: Option<&str>, message: &str) -> String {
    let mut hasher = Sha256::new();
    if let Some(p) = parent {
        hasher.update(b"parent:");
        hasher.update(p.as_bytes());
        hasher.update(b"\n");
    }
    hasher.update(b"msg:");
    hasher.update(message.as_bytes());
    hasher.update(b"\n");
    let mut sorted: Vec<&(String, String)> = files.iter().collect();
    sorted.sort_by(|a, b| a.0.cmp(&b.0));
    for (path, content) in sorted {
        hasher.update(b"file:");
        hasher.update(path.as_bytes());
        hasher.update(b"\0");
        hasher.update(content.as_bytes());
        hasher.update(b"\0");
    }
    // 40-char git-compatible hex commit hash
    hex::encode(hasher.finalize())[..40].to_string()
}

pub fn sha256_hex(input: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(input);
    hex::encode(hasher.finalize())
}

/// Deterministic provider ID derived from the normalized provider definition
/// (excluding `hosts` and setup help, matching Executor's provider reuse semantics).
pub fn provider_id_from_normalized(normalized_json: &str) -> String {
    let digest = sha256_hex(normalized_json.as_bytes());
    format!("prv_{}", &digest[..24])
}

/// Slugify an app name into a valid Executor/Link namespace slug: `^[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?$`
pub fn slugify(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut prev_dash = true;
    for ch in input.chars() {
        let lower = ch.to_ascii_lowercase();
        if lower.is_ascii_alphanumeric() {
            out.push(lower);
            prev_dash = false;
        } else if !prev_dash {
            out.push('-');
            prev_dash = true;
        }
    }
    while out.ends_with('-') {
        out.pop();
    }
    if out.len() > 63 {
        out.truncate(63);
        while out.ends_with('-') {
            out.pop();
        }
    }
    if out.is_empty() {
        "app".to_string()
    } else {
        out
    }
}

/// Remove the API namespace exactly once: `tools` is also a valid app slug.
pub(crate) fn tool_target(path: &str) -> &str {
    path.strip_prefix("tools.").unwrap_or(path)
}

pub fn validate_slug(slug: &str) -> bool {
    if slug.is_empty() || slug.len() > 63 {
        return false;
    }
    let bytes = slug.as_bytes();
    if !bytes[0].is_ascii_lowercase() && !bytes[0].is_ascii_digit() {
        return false;
    }
    if !bytes[bytes.len() - 1].is_ascii_lowercase() && !bytes[bytes.len() - 1].is_ascii_digit() {
        return false;
    }
    bytes
        .iter()
        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || *b == b'-')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slugify_works() {
        assert_eq!(slugify("My GitHub App!"), "my-github-app");
        assert_eq!(slugify("  ___  "), "app");
        assert!(validate_slug("my-github-app"));
        assert!(!validate_slug("-bad"));
        assert!(!validate_slug("Bad"));
    }
}
