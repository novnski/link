//! Credential source and file checks shared by the daemon and desktop.
use std::{fs, path::Path};

pub fn read(root: &Path) -> Result<Option<String>, String> {
    let direct = std::env::var_os("LINK_GATEWAY_TOKEN");
    let mount = std::env::var_os("LINK_GATEWAY_TOKEN_FILE");
    if direct.is_some() && mount.is_some() {
        return Err("Choose one gateway token source".into());
    }
    if let Some(value) = direct {
        return valid_token(value.into_string().map_err(|_| "Invalid gateway token")?).map(Some);
    }
    let mounted = mount.is_some();
    let file = mount
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| root.join("gateway.token"));
    if !mounted
        && root
            .join("gateway.external")
            .try_exists()
            .map_err(|e| e.to_string())?
    {
        return Err("Missing injected server credential".into());
    }
    match fs::symlink_metadata(&file) {
        Ok(meta) => {
            if !meta.is_file() {
                return Err("Invalid gateway token file".into());
            }
            #[cfg(unix)]
            {
                use std::os::unix::fs::MetadataExt;
                if meta.mode() & 0o077 != 0 || meta.uid() != unsafe { libc::geteuid() } {
                    return Err("Gateway token must be private to the current user (0600)".into());
                }
            }
            if meta.len() > 4098 {
                return Err("Invalid gateway token file".into());
            }
            let token = fs::read_to_string(file).map_err(|_| "Cannot read gateway credential")?;
            valid_token(token.trim_end_matches(['\r', '\n']).to_owned()).map(Some)
        }
        Err(e) if !mounted && e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.to_string()),
    }
}

fn valid_token(token: String) -> Result<String, String> {
    if !(32..=4096).contains(&token.len()) || !token.bytes().all(|b| b.is_ascii_graphic()) {
        return Err("Invalid gateway token".into());
    }
    Ok(token)
}
