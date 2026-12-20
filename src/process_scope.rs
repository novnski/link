//! Optional per-provider confinement. Never silently fall back to an
//! unrestricted child when a profile requested isolation.
use serde_json::Value;
use std::path::{Path, PathBuf};
use tokio::process::Command;

fn paths(v: &Value, profile: &Path) -> Result<Vec<PathBuf>, String> {
    if v.is_null() {
        return Ok(vec![]);
    }
    v.as_array()
        .ok_or("invalid_scope_paths")?
        .iter()
        .map(|v| {
            let path = Path::new(v.as_str().ok_or("invalid_scope_path")?);
            if !path.is_absolute() {
                return Err("scope_requires_absolute_path".into());
            }
            let path = path.canonicalize().map_err(|_| "scope_path_unavailable")?;
            if !path.is_dir() || path.starts_with(profile) || profile.starts_with(&path) {
                return Err("scope_overlaps_profile".into());
            }
            Ok(path)
        })
        .collect()
}

pub fn command(exe: &str, scope: &Value, profile: &Path) -> Result<Command, String> {
    if scope.is_null() || scope["mode"] == "off" {
        return Ok(Command::new(exe));
    }
    if !scope.is_object() || !scope["mode"].is_null() && scope["mode"] != "scoped" {
        return Err("invalid_process_scope".into());
    }
    let profile = profile.canonicalize().map_err(|_| "invalid_profile_path")?;
    let executable = Path::new(exe)
        .canonicalize()
        .map_err(|_| "invalid_program")?;
    if executable.starts_with(&profile) {
        return Err("program_inside_profile".into());
    }
    let read = paths(&scope["allowedReadPaths"], &profile)?;
    let write = paths(&scope["allowedWritePaths"], &profile)?;
    let network = match scope.get("allowNetwork") {
        None => true,
        Some(v) => v.as_bool().ok_or("invalid_network_scope")?,
    };
    #[cfg(target_os = "macos")]
    {
        let quote = |p: &Path| {
            serde_json::to_string(p.to_str().ok_or("invalid_scope_path")?)
                .map_err(|_| "invalid_scope_path")
        };
        let mut rules = String::from(
            r#"(version 1)
(allow default)
(deny file-read* file-write*)
(allow file-read* (subpath "/usr") (subpath "/bin") (subpath "/sbin") (subpath "/System") (subpath "/Library") (subpath "/private/etc") (subpath "/opt/homebrew") (subpath "/dev") (literal "/"))
(allow file-write* (literal "/dev/null"))
"#,
        );
        rules.push_str(&format!(
            "(allow file-read* (literal {}))\n",
            quote(&executable)?
        ));
        for dir in &read {
            rules.push_str(&format!("(allow file-read* (subpath {}))\n", quote(dir)?));
        }
        for dir in &write {
            rules.push_str(&format!(
                "(allow file-read* file-write* (subpath {}))\n",
                quote(dir)?
            ));
        }
        rules.push_str(&format!(
            "(deny file-read* file-write* (subpath {}))\n",
            quote(&profile)?
        ));
        if !network {
            rules.push_str("(deny network*)\n")
        }
        let mut cmd = Command::new("/usr/bin/sandbox-exec");
        cmd.arg("-p").arg(rules).arg(executable);
        Ok(cmd)
    }
    #[cfg(target_os = "linux")]
    {
        let mut cmd = Command::new("/usr/bin/bwrap");
        if !Path::new("/usr/bin/bwrap").is_file() {
            return Err("scoped_stdio_requires_bubblewrap".into());
        }
        cmd.args([
            "--die-with-parent",
            "--new-session",
            "--unshare-all",
            "--proc",
            "/proc",
            "--dev",
            "/dev",
            "--tmpfs",
            "/tmp",
        ]);
        if network {
            cmd.arg("--share-net");
        }
        for path in [
            "/usr",
            "/bin",
            "/lib",
            "/lib64",
            "/etc/ssl",
            "/etc/hosts",
            "/etc/resolv.conf",
        ] {
            if Path::new(path).exists() {
                cmd.args(["--ro-bind", path, path]);
            }
        }
        for dir in read {
            cmd.arg("--ro-bind").arg(&dir).arg(&dir);
        }
        for dir in write {
            cmd.arg("--bind").arg(&dir).arg(&dir);
        }
        cmd.arg("--ro-bind")
            .arg(&executable)
            .arg(&executable)
            .arg("--")
            .arg(executable);
        Ok(cmd)
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    Err("process_scope_unavailable".into())
}

pub fn badge(scope: &Value) -> &'static str {
    if scope.is_null() || scope["mode"] == "off" {
        "Unscoped"
    } else if !cfg!(any(target_os = "macos", target_os = "linux")) {
        "Unavailable"
    } else if scope["allowNetwork"] == false {
        "Offline"
    } else {
        "Scoped"
    }
}
