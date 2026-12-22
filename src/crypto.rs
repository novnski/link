use aes_gcm::{
    Aes256Gcm, Nonce,
    aead::{Aead, KeyInit, Payload},
};
use rand::RngCore;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::Path;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum CryptoError {
    #[error("invalid encryption key: expected 64 hex characters (32 bytes)")]
    InvalidKey,
    #[error("encryption failed")]
    EncryptFailed,
    #[error("decryption failed (wrong key or corrupted ciphertext)")]
    DecryptFailed,
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
    #[error("json error: {0}")]
    Json(#[from] serde_json::Error),
}

#[derive(Debug, Serialize, Deserialize)]
struct KeyFile {
    #[serde(rename = "encryptionKey")]
    encryption_key: String,
}

#[derive(Clone)]
pub struct Vault {
    pub(crate) key: [u8; 32],
}

impl Vault {
    pub fn from_hex(hex_key: &str) -> Result<Self, CryptoError> {
        let bytes = hex::decode(hex_key.trim()).map_err(|_| CryptoError::InvalidKey)?;
        if bytes.len() != 32 {
            return Err(CryptoError::InvalidKey);
        }
        let mut key = [0u8; 32];
        key.copy_from_slice(&bytes);
        Ok(Self { key })
    }

    pub fn load_or_create(
        key_file: &Path,
        explicit_hex: Option<&str>,
    ) -> Result<Self, CryptoError> {
        if let Some(h) = explicit_hex {
            return Self::from_hex(h);
        }
        if key_file.exists() {
            let raw = std::fs::read_to_string(key_file)?;
            let parsed: KeyFile = serde_json::from_str(&raw)?;
            return Self::from_hex(&parsed.encryption_key);
        }
        let mut key = [0u8; 32];
        rand::rng().fill_bytes(&mut key);
        let kf = KeyFile {
            encryption_key: hex::encode(key),
        };
        if let Some(parent) = key_file.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let json = serde_json::to_string_pretty(&kf)?;
        #[cfg(unix)]
        {
            use std::io::Write;
            use std::os::unix::fs::OpenOptionsExt;
            let mut f = std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(key_file)?;
            f.write_all(json.as_bytes())?;
        }
        #[cfg(not(unix))]
        {
            std::fs::write(key_file, json)?;
        }
        Ok(Self { key })
    }

    /// Encrypt plaintext JSON bound to an account ID as AAD.
    /// Wire format: 12-byte random nonce || ciphertext+tag
    pub fn encrypt(&self, aad: &str, plaintext: &[u8]) -> Result<Vec<u8>, CryptoError> {
        let cipher = Aes256Gcm::new_from_slice(&self.key).map_err(|_| CryptoError::InvalidKey)?;
        let mut nonce_bytes = [0u8; 12];
        rand::rng().fill_bytes(&mut nonce_bytes);
        let nonce = Nonce::from_slice(&nonce_bytes);
        let ct = cipher
            .encrypt(
                nonce,
                Payload {
                    msg: plaintext,
                    aad: aad.as_bytes(),
                },
            )
            .map_err(|_| CryptoError::EncryptFailed)?;
        let mut out = Vec::with_capacity(12 + ct.len());
        out.extend_from_slice(&nonce_bytes);
        out.extend_from_slice(&ct);
        Ok(out)
    }

    pub fn decrypt(&self, aad: &str, data: &[u8]) -> Result<Vec<u8>, CryptoError> {
        if data.len() < 12 + 16 {
            return Err(CryptoError::DecryptFailed);
        }
        let cipher = Aes256Gcm::new_from_slice(&self.key).map_err(|_| CryptoError::InvalidKey)?;
        let nonce = Nonce::from_slice(&data[..12]);
        cipher
            .decrypt(
                nonce,
                Payload {
                    msg: &data[12..],
                    aad: aad.as_bytes(),
                },
            )
            .map_err(|_| CryptoError::DecryptFailed)
    }
}

/// Entry for a secret handle handed to sandboxed JS app code.
/// App code only sees the opaque handle string; `ctx.fetch` substitutes the real secret
/// ONLY when sending to a host allowed by the provider's `hosts` allowlist.
#[derive(Debug, Clone)]
pub struct SecretHandleEntry {
    pub handle: String,
    pub real_value: String,
    pub provider_name: String,
    pub allowed_hosts: Vec<String>,
    provider_hosts: Vec<String>,
}

#[derive(Debug, Default, Clone)]
pub struct SecretHandleRegistry {
    entries: HashMap<String, SecretHandleEntry>,
    placements: Vec<Placement>,
}

#[derive(Clone, Debug)]
struct Placement {
    name: String,
    query: bool,
    expected: String,
    wire: String,
    ids: Vec<String>,
    expires: std::time::Instant,
}

impl SecretHandleRegistry {
    pub(crate) fn bind(
        &mut self,
        fields: &mut serde_json::Value,
        rules: &serde_json::Value,
    ) -> Result<(), String> {
        use base64::{Engine, engine::general_purpose::STANDARD};
        use serde_json::Value;
        if rules.is_null() {
            return Ok(());
        }
        let rules = rules.as_array().ok_or("Invalid credential placements")?;
        if rules.is_empty() {
            return Ok(());
        }
        fn rekey(v: &mut Value, entries: &mut HashMap<String, SecretHandleEntry>) {
            match v {
                Value::String(s) => {
                    if let Some(mut entry) = entries.remove(s) {
                        *s = s.replacen("__link_secret_", "__link_secret2_", 1);
                        entry.handle = s.clone();
                        entries.insert(s.clone(), entry);
                    }
                }
                Value::Object(o) => o.values_mut().for_each(|v| rekey(v, entries)),
                Value::Array(a) => a.iter_mut().for_each(|v| rekey(v, entries)),
                _ => {}
            }
        }
        rekey(fields, &mut self.entries);
        for rule in rules {
            let query = match rule["kind"].as_str() {
                Some("header") => false,
                Some("query") => true,
                _ => return Err("Invalid placement kind".into()),
            };
            let name = rule["name"]
                .as_str()
                .filter(|s| !s.is_empty())
                .ok_or("Missing placement name")?
                .to_owned();
            let template = rule["template"]
                .as_str()
                .ok_or("Missing placement template")?;
            let (prefix, rest) = template.split_once("{{").ok_or("Missing placement field")?;
            let (variable, suffix) = rest.split_once("}}").ok_or("Invalid placement field")?;
            let encoded = variable
                .strip_prefix("base64(")
                .and_then(|s| s.strip_suffix(')'));
            let mut ids = Vec::new();
            let mut clear = Vec::new();
            for field in encoded.unwrap_or(variable).split(':') {
                let id = fields[field]
                    .as_str()
                    .ok_or("Missing credential placement field")?;
                let entry = self.entries.get(id).ok_or("Invalid placement handle")?;
                ids.push(id.to_owned());
                clear.push(entry.real_value.clone());
            }
            let payload = clear.join(":");
            let wire = if encoded.is_some() {
                STANDARD.encode(payload.as_bytes())
            } else {
                payload
            };
            if encoded.is_some() {
                self.register(wire.clone(), "encoded".into(), vec![]);
            }
            self.placements.push(Placement {
                name,
                query,
                expected: format!("{prefix}{}{suffix}", ids.join(":")),
                wire: format!("{prefix}{wire}{suffix}"),
                ids,
                expires: std::time::Instant::now() + std::time::Duration::from_secs(60),
            });
        }
        Ok(())
    }

    pub(crate) fn at_location(
        &self,
        method: &str,
        host: &str,
        query: bool,
        name: &str,
        value: &str,
    ) -> Result<(String, bool), String> {
        if !value.contains("__link_secret2_") {
            return self.resolve_for_host_checked(method, host, value);
        }
        let binding = self
            .placements
            .iter()
            .find(|p| {
                p.query == query
                    && p.expected == value
                    && if query {
                        p.name == name
                    } else {
                        p.name.eq_ignore_ascii_case(name)
                    }
            })
            .ok_or("NetworkRefused: credential placement does not match")?;
        if method.eq_ignore_ascii_case("TRACE") || std::time::Instant::now() >= binding.expires {
            return Err("NetworkRefused: invalid or expired credential use".into());
        }
        for id in &binding.ids {
            let e = self
                .entries
                .get(id)
                .ok_or("NetworkRefused: unknown credential")?;
            if !host_matches_any(host, &e.allowed_hosts)
                || !e.provider_hosts.is_empty() && !host_matches_any(host, &e.provider_hosts)
            {
                return Err("NetworkRefused: credential host not authorized".into());
            }
        }
        Ok((binding.wire.clone(), true))
    }

    pub(crate) fn resolve_url(
        &self,
        method: &str,
        host: &str,
        raw: &str,
    ) -> Result<(String, bool), String> {
        let mut url = url::Url::parse(raw).map_err(|_| "NetworkRefused: invalid URL")?;
        let pairs = url.query_pairs().into_owned().collect::<Vec<_>>();
        if !raw.contains("__link_secret2_")
            && !pairs
                .iter()
                .any(|(k, v)| k.contains("__link_secret2_") || v.contains("__link_secret2_"))
        {
            return self.resolve_for_host_checked(method, host, raw);
        }
        url.set_query(None);
        if url.as_str().contains("__link_secret2_") || pairs.is_empty() {
            return Err("NetworkRefused: credential not allowed in path".into());
        }
        for (name, value) in pairs {
            if name.contains("__link_secret2_") {
                return Err("NetworkRefused: credential in parameter name".into());
            }
            let (resolved, _) = self.at_location(method, host, true, &name, &value)?;
            url.query_pairs_mut().append_pair(&name, &resolved);
        }
        Ok((url.into(), true))
    }
}

impl SecretHandleRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn register(
        &mut self,
        real_value: String,
        provider_name: String,
        allowed_hosts: Vec<String>,
    ) -> String {
        self.register_scoped(real_value, provider_name, allowed_hosts, Vec::new())
    }

    pub(crate) fn register_scoped(
        &mut self,
        real_value: String,
        provider_name: String,
        allowed_hosts: Vec<String>,
        provider_hosts: Vec<String>,
    ) -> String {
        let mut buf = [0u8; 16];
        rand::rng().fill_bytes(&mut buf);
        let handle = format!("__link_secret_{}__", hex::encode(buf));
        self.entries.insert(
            handle.clone(),
            SecretHandleEntry {
                handle: handle.clone(),
                real_value,
                provider_name,
                allowed_hosts,
                provider_hosts,
            },
        );
        handle
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Resolve all secret handles appearing in `input` for a request targeting `target_host`.
    /// Returns `(resolved_string, used_any_secret)` or `Err(reason)` if a handle is used for a host
    /// not in its provider's allowed hosts, or if HTTP method is TRACE while carrying a handle.
    pub fn resolve_for_host_checked(
        &self,
        method: &str,
        target_host: &str,
        input: &str,
    ) -> Result<(String, bool), String> {
        if input.contains("__link_secret2_") {
            return Err(
                "NetworkRefused: placement-bound credential in an undeclared location".into(),
            );
        }
        if self.entries.is_empty() || !input.contains("__link_secret_") {
            return Ok((input.to_string(), false));
        }
        let mut out = input.to_string();
        let mut used = false;
        for (handle, entry) in &self.entries {
            if out.contains(handle.as_str()) {
                if method.eq_ignore_ascii_case("TRACE") {
                    return Err(format!(
                        "NetworkRefused: TRACE requests may not carry credentials for provider '{}'",
                        entry.provider_name
                    ));
                }
                if !host_matches_any(target_host, &entry.allowed_hosts)
                    || (!entry.provider_hosts.is_empty()
                        && !host_matches_any(target_host, &entry.provider_hosts))
                {
                    return Err(format!(
                        "NetworkRefused: host '{}' is not in allowed hosts for both the account and provider '{}'",
                        target_host, entry.provider_name
                    ));
                }
                out = out.replace(handle.as_str(), &entry.real_value);
                used = true;
            }
        }
        Ok((out, used))
    }

    pub fn resolve_for_host(
        &self,
        method: &str,
        target_host: &str,
        input: &str,
    ) -> Result<String, String> {
        self.resolve_for_host_checked(method, target_host, input)
            .map(|(s, _)| s)
    }

    fn redact(&self, text: &str, handles: bool) -> String {
        use base64::{
            Engine,
            engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD},
        };
        if self.entries.is_empty() {
            return text.into();
        }
        let mut patterns = Vec::new();
        for entry in self.entries.values() {
            let s = &entry.real_value;
            if s.is_empty() {
                continue;
            }
            let json = serde_json::to_string(s).unwrap_or_default();
            let escaped = serde_json::to_string(&json[1..json.len() - 1]).unwrap_or_default();
            let encoded = url::form_urlencoded::byte_serialize(s.as_bytes()).collect::<String>();
            for value in [
                s.clone(),
                json[1..json.len() - 1].to_owned(),
                escaped[1..escaped.len() - 1].to_owned(),
                encoded.clone(),
                encoded.replace('+', "%20"),
                STANDARD.encode(s),
                URL_SAFE_NO_PAD.encode(s),
            ] {
                if !value.is_empty() {
                    patterns.push((
                        value,
                        if handles {
                            entry.handle.as_str()
                        } else {
                            "[REDACTED]"
                        },
                    ));
                }
            }
        }
        patterns.sort_by_key(|(s, _)| std::cmp::Reverse(s.len()));
        let mut out = text.to_owned();
        for (pattern, replacement) in patterns {
            if out.contains(&pattern) {
                out = out.replace(&pattern, replacement)
            }
        }
        out
    }

    pub fn redact_response(&self, text: &str) -> String {
        self.redact(text, true)
    }
    pub fn scrub_output(&self, text: &str) -> String {
        self.redact(text, false)
    }
    pub fn scrub_value(&self, value: &mut serde_json::Value) {
        use serde_json::Value;
        if self.entries.is_empty() {
            return;
        }
        match value {
            Value::String(s) => *s = self.scrub_output(s),
            Value::Object(map) => {
                for (key, mut v) in std::mem::take(map) {
                    self.scrub_value(&mut v);
                    map.insert(self.scrub_output(&key), v);
                }
            }
            Value::Array(a) => a.iter_mut().for_each(|v| self.scrub_value(v)),
            _ => {}
        }
    }

    pub(crate) fn protect_headers(&mut self, headers: &HashMap<String, String>) {
        for secret in headers.values() {
            self.protect_header(secret);
        }
    }
    pub(crate) fn protect_header(&mut self, secret: &str) {
        for value in [secret, secret.split_once(' ').map_or("", |(_, v)| v)] {
            if !value.is_empty() {
                self.register(value.to_owned(), "connector".into(), Vec::new());
            }
        }
    }
}

pub fn host_matches_any(target: &str, patterns: &[String]) -> bool {
    let target = target.to_ascii_lowercase();
    patterns.iter().any(|p| host_matches(&target, p))
}

pub fn host_matches(target_lower: &str, pattern: &str) -> bool {
    let p = pattern.trim().to_ascii_lowercase();
    if p == "*" {
        return true;
    }
    if let Some(suffix) = p.strip_prefix("*.") {
        // Matches `sub.example.com` (and multi-level `a.b.example.com`), not bare `example.com`
        target_lower.len() > suffix.len() + 1
            && target_lower.ends_with(suffix)
            && target_lower.as_bytes()[target_lower.len() - suffix.len() - 1] == b'.'
    } else {
        target_lower == p
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vault_roundtrip() {
        let dir = tempfile::tempdir().unwrap();
        let vault = Vault::load_or_create(&dir.path().join("keys.json"), None).unwrap();
        let ct = vault
            .encrypt("acc_123", br#"{"token":"secret-val"}"#)
            .unwrap();
        let pt = vault.decrypt("acc_123", &ct).unwrap();
        assert_eq!(pt, br#"{"token":"secret-val"}"#);
        assert!(vault.decrypt("acc_other", &ct).is_err());
    }

    #[test]
    fn secret_handle_enforces_hosts() {
        let mut reg = SecretHandleRegistry::new();
        let h = reg.register(
            "ghp_supersecret123".into(),
            "GitHub".into(),
            vec!["api.github.com".into(), "*.github.com".into()],
        );
        let ok = reg
            .resolve_for_host("GET", "api.github.com", &format!("Bearer {h}"))
            .unwrap();
        assert_eq!(ok, "Bearer ghp_supersecret123");
        let err = reg.resolve_for_host("GET", "evil.com", &format!("Bearer {h}"));
        assert!(err.is_err());
        assert!(err.unwrap_err().contains("NetworkRefused"));
        let trace_err = reg.resolve_for_host("TRACE", "api.github.com", &format!("Bearer {h}"));
        assert!(trace_err.is_err());
        let redacted = reg.redact_response("echo ghp_supersecret123 ok");
        assert!(!redacted.contains("ghp_supersecret123"));
        assert!(redacted.contains(&h));
    }
}
