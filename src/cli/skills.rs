//! Client-side publication and extraction. Keep all untrusted bytes in
//! staging until validation completes. Never merge a pull into existing work.
use super::{SkillAction, clients::private_write};
use crate::skill_registry::{self as registry, Request, Tree, Upload};
use reqwest::Client;
use serde_json::{Value, json};
use std::{collections::BTreeMap, fs, path::Path};
type Result<T> = std::result::Result<T, String>;

pub(crate) fn verify(bundle: &Value) -> Result<Tree> {
    let name = bundle["name"].as_str().ok_or("Missing skill name")?;
    let mut inputs = vec![];
    let raw = bundle["files"].as_array().ok_or("No files in bundle")?;
    for f in raw {
        inputs.push(Upload {
            path: f["path"].as_str().ok_or("Invalid path")?.into(),
            data: f["data"].as_str().ok_or("Invalid file")?.into(),
        });
    }
    let tree = registry::validate(name, inputs)?;
    if tree.revision != bundle["revision"] {
        return Err("Skill digest mismatch".into());
    }
    for f in raw {
        let bytes = tree
            .files
            .get(f["path"].as_str().unwrap())
            .ok_or("Unexpected file")?;
        if f["size"] != bytes.len()
            || f["digest"] != format!("sha256:{}", crate::ids::sha256_hex(bytes))
        {
            return Err("File integrity error".into());
        }
    }
    Ok(tree)
}

pub(crate) fn extract(tree: &Tree, dest: &Path) -> Result<()> {
    if dest.symlink_metadata().is_ok() {
        return Err("Destination already exists".into());
    }
    let parent = dest
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    let stage = parent.join(format!(".link-stage-{}", crate::ids::new_call_id()));
    let mut dir = fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        dir.mode(0o700);
    }
    dir.create(&stage).map_err(|e| e.to_string())?;
    let outcome = (|| {
        for (key, bytes) in &tree.files {
            private_write(&stage.join(key), bytes)?
        }
        if dest.symlink_metadata().is_ok() {
            return Err("Destination changed while pulling".into());
        }
        fs::rename(&stage, dest).map_err(|e| e.to_string())
    })();
    if outcome.is_err() {
        let _ = fs::remove_dir_all(stage);
    }
    outcome
}

pub(crate) async fn response(resp: reqwest::RequestBuilder) -> Result<Value> {
    read_response(resp.send().await.map_err(|_| "Cannot reach gateway")?).await
}

pub(crate) async fn read_response(mut r: reqwest::Response) -> Result<Value> {
    let status = r.status();
    let mut bytes = vec![];
    while let Some(chunk) = r.chunk().await.map_err(|_| "Incomplete skill response")? {
        if bytes.len() + chunk.len() > crate::skill_registry::HTTP_LIMIT {
            return Err("Skill response too large".into());
        }
        bytes.extend_from_slice(&chunk);
    }
    let v: Value =
        serde_json::from_slice(&bytes).map_err(|_| format!("Unexpected response ({status})"))?;
    if !status.is_success() {
        return Err(format!(
            "HTTP {status}: {}",
            v["error"]["message"]
                .as_str()
                .unwrap_or("Skill request failed")
        ));
    }
    Ok(v)
}

pub(crate) async fn inventory(client: &Client, base: &str) -> Result<Vec<Value>> {
    let mut all = vec![];
    let mut cursor = None;
    let mut seen = std::collections::HashSet::new();
    let mut current = None;
    for _ in 0..256 {
        let mut request = client.get(format!("{base}/v1/skills/manifest"));
        if let Some(token) = cursor {
            request = request.query(&[("cursor", token)])
        }
        let page = response(request).await?;
        if current.as_ref().is_some_and(|d| d != &page["digest"]) {
            return Err("Catalog changed during listing".into());
        }
        current = Some(page["digest"].clone());
        all.extend(
            page["skills"]
                .as_array()
                .ok_or("Missing skill list")?
                .iter()
                .cloned(),
        );
        match page.get("next") {
            Some(Value::String(next)) if seen.insert(next.clone()) => cursor = Some(next.clone()),
            Some(Value::Null) => return Ok(all),
            _ => return Err("Invalid skill continuation".into()),
        }
    }
    Err("Catalog too large".into())
}
pub(crate) async fn download(client: &Client, base: &str, key: &str, rev: &str) -> Result<Tree> {
    verify(&bundle(client, base, key, rev).await?)
}

async fn bundle(client: &Client, base: &str, key: &str, rev: &str) -> Result<Value> {
    let data = response(
        client
            .get(format!("{base}/v1/skills/content"))
            .query(&[("key", key), ("revision", rev)]),
    )
    .await?;
    if data["key"] != key
        || data["revision"] != rev
        || data["name"] != key.rsplit('/').next().unwrap_or_default()
    {
        return Err("Unexpected skill revision or name".into());
    }
    Ok(data)
}

async fn publish(client: &Client, base: &str, req: Request, tag: &str) -> Result<Value> {
    let builder = client.post(format!("{base}/v1/skills/publish")).json(&req);
    response(if tag == "*" {
        builder.header("if-none-match", "*")
    } else {
        builder.header("if-match", format!("\"{tag}\""))
    })
    .await
}

pub async fn remote(
    client: &Client,
    base: &str,
    action: SkillAction,
    paired: bool,
) -> Result<Value> {
    match action {
        SkillAction::Import { .. } if paired => Err(
            "Use skills push <path> with --create or --if-match <etag> on a paired gateway".into(),
        ),
        SkillAction::Search { query } if paired => {
            let query = query.to_lowercase();
            let skills: Vec<_> = inventory(client, base)
                .await?
                .into_iter()
                .filter(|row| {
                    let text = format!(
                        "{} {}",
                        row["key"].as_str().unwrap_or_default(),
                        row["description"].as_str().unwrap_or_default()
                    )
                    .to_lowercase();
                    query.split_whitespace().all(|word| text.contains(word))
                })
                .collect();
            Ok(json!({"skills":skills}))
        }
        SkillAction::Show { name, version } if paired => {
            if version.is_some() {
                return Err("Omit --version to read the current skill on a paired gateway".into());
            }
            let key = if name.contains('/') {
                name
            } else {
                format!("standalone/{name}")
            };
            let rows = inventory(client, base).await?;
            let revision = rows
                .iter()
                .find(|row| row["key"] == key)
                .and_then(|row| row["revision"].as_str())
                .ok_or("Skill not found")?;
            let data = bundle(client, base, &key, revision).await?;
            verify(&data)?;
            Ok(data)
        }
        SkillAction::Push {
            path,
            if_match,
            create,
        } => {
            let etag = if create {
                "*".to_owned()
            } else {
                if_match.ok_or("Choose --create or --if-match")?
            };
            publish(client, base, registry::directory(&path, None)?, &etag).await
        }
        SkillAction::Pull {
            name,
            out,
            revision,
        } => {
            let key = if name.contains('/') {
                name.clone()
            } else {
                format!("standalone/{name}")
            };
            let rev = match revision {
                Some(rev) => rev,
                None => inventory(client, base)
                    .await?
                    .iter()
                    .find(|v| v["key"] == key)
                    .and_then(|v| v["revision"].as_str())
                    .ok_or("Skill not found")?
                    .into(),
            };
            let tree = download(client, base, &key, &rev).await?;
            extract(&tree, &out)?;
            Ok(json!({"key":key,"revision":rev,"files":tree.files.len()}))
        }
        SkillAction::Status { path } | SkillAction::Diff { path } => {
            let Request::Import { name, files, .. } = registry::directory(&path, None)? else {
                unreachable!()
            };
            let local = registry::validate(&name, files)?;
            let current = inventory(client, base)
                .await?
                .into_iter()
                .find(|v| v["key"] == format!("standalone/{name}"));
            let Some(current) = current else {
                return Ok(json!({"name":name,"state":"local-only","revision":local.revision}));
            };
            let mut paths: BTreeMap<String, bool> =
                local.files.keys().map(|s| (s.clone(), true)).collect();
            for file in current["files"]
                .as_array()
                .ok_or("Missing remote file manifest")?
            {
                let p = file["path"].as_str().ok_or("Missing remote path")?;
                let differs = local.files.get(p).is_none_or(|b| {
                    file["digest"] != format!("sha256:{}", crate::ids::sha256_hex(b))
                });
                paths.insert(p.into(), differs);
            }
            let changed = paths
                .into_iter()
                .filter_map(|(k, d)| d.then_some(k))
                .collect::<Vec<_>>();
            Ok(
                json!({"name":name,"state":if changed.is_empty(){"current"}else{"different"},"files":changed,"revision":local.revision,"remote":current["revision"],"etag":current["etag"]}),
            )
        }
        SkillAction::History { name } => {
            response(
                client
                    .get(format!("{base}/v1/skills/history"))
                    .query(&[("name", name)]),
            )
            .await
        }
        cmd @ SkillAction::Rollback { .. } | cmd @ SkillAction::Delete { .. } => {
            let req = cmd.request()?;
            let tag = match &req {
                Request::Rollback { expected, .. } | Request::Delete { expected, .. } => {
                    expected.clone()
                }
                _ => unreachable!(),
            };
            publish(client, base, req, &tag).await
        }
        a => {
            response(
                client
                    .post(format!("{base}/v1/skills/registry"))
                    .json(&a.request()?),
            )
            .await
        }
    }
}
