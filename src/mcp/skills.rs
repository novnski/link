//! Native skills extension (beta, SEP-2640) and the existing Link tool.
//! No implicit disk installation, directory reads or execution.
use crate::{
    engine::LinkEngine,
    ids::sha256_hex,
    skill_catalog::{Catalog, Entry, FileInfo},
};
use base64::{Engine, engine::general_purpose::STANDARD};
use rusqlite::params;
use serde_json::{Value, json};
type Result<T> = std::result::Result<T, String>;
const MISSING: &str = "Skill file not found";

pub(super) fn uri(key: &str, file: &str) -> String {
    let mut out = url::Url::parse("skill://standalone/").expect("constant URL");
    let (family, path) = key.split_once('/').unwrap();
    out.set_host(Some(family))
        .expect("internal skill namespace");
    out.path_segments_mut()
        .unwrap()
        .clear()
        .extend(path.split('/'))
        .extend(file.split('/'));
    out.into()
}
pub(super) fn native(entry: &Entry) -> Value {
    json!({"uri":uri(&entry.key,"SKILL.md"),"frontmatter":entry.frontmatter,
        "resources":entry.files.iter().map(|file|json!({"uri":uri(&entry.key,&file.path),"size":file.size,"digest":file.digest})).collect::<Vec<_>>(),
        "_meta":{"link/revision":entry.revision}})
}
fn text_type(path: &str) -> Option<&'static str> {
    if path.ends_with(".md") {
        Some("text/markdown")
    } else if [
        ".txt", ".json", ".yaml", ".yml", ".js", ".ts", ".py", ".sh", ".csv",
    ]
    .iter()
    .any(|suffix| path.ends_with(suffix))
    {
        Some("text/plain")
    } else {
        None
    }
}
fn select<'a>(catalog: &'a Catalog, target: &str) -> Option<(&'a Entry, &'a FileInfo)> {
    for entry in &catalog.skills {
        if !target.starts_with(&uri(&entry.key, "")) {
            continue;
        }
        if let Some(file) = entry
            .files
            .iter()
            .find(|f| uri(&entry.key, &f.path) == target)
        {
            return Some((entry, file));
        }
    }
    None
}

impl LinkEngine {
    async fn file_value(&self, entry: &Entry, file: &FileInfo) -> Result<Value> {
        self.revalidate()?;
        let bytes: Vec<u8> = if entry.key.starts_with("standalone/") {
            if !self.visible_standalone(&entry.name) {
                return Err(MISSING.into());
            }
            self.db.lock().query_row("SELECT f.content FROM shared_skills s
                JOIN shared_skill_versions v ON v.skill_id=s.id AND s.current_version=v.version
                JOIN shared_skill_files f ON f.skill_id=s.id AND f.version=v.version
                WHERE s.namespace='standalone' AND s.name=? AND v.revision=? AND v.deleted=0 AND f.path=?",
                params![entry.name,entry.revision,file.path],|r|r.get(0)).map_err(|_|MISSING)?
        } else {
            let bundle = self.skill_bundle(&entry.key, &entry.revision).await?;
            let part = bundle["files"]
                .as_array()
                .and_then(|fs| fs.iter().find(|f| f["path"] == file.path))
                .ok_or(MISSING)?;
            STANDARD
                .decode(part["data"].as_str().ok_or(MISSING)?)
                .map_err(|_| MISSING)?
        };
        self.revalidate()?;
        if bytes.len() != file.size || file.digest != format!("sha256:{}", sha256_hex(&bytes)) {
            return Err("Skill changed. Reload the manifest.".into());
        }
        let link = uri(&entry.key, &file.path);
        if let Some(ty) = text_type(&file.path)
            && let Ok(s) = std::str::from_utf8(&bytes)
        {
            Ok(json!({"uri":link,"mimeType":ty,"text":s}))
        } else {
            Ok(
                json!({"uri":link,"mimeType":"application/octet-stream","blob":STANDARD.encode(bytes)}),
            )
        }
    }

    pub(crate) async fn skill_extension(&self, method: &str, args: &Value) -> Result<Value> {
        let catalog = self.skill_catalog().await?;
        let mut out = json!({"resultType":"complete","cacheScope":"private","ttlMs":0});
        if method == "skills/list" {
            let (rows, next) = catalog.slice(
                args["cursor"].as_str(),
                args["limit"].as_u64().unwrap_or(50) as usize,
            )?;
            out["skills"] = json!(rows.iter().map(native).collect::<Vec<_>>());
            if let Some(cursor) = next {
                out["nextCursor"] = json!(cursor)
            }
        } else {
            let target = args["uri"].as_str().ok_or(MISSING)?;
            let (s, file) = select(&catalog, target).ok_or(MISSING)?;
            if args["revision"].as_str().is_some_and(|v| v != s.revision)
                || args["_meta"]["link/revision"]
                    .as_str()
                    .is_some_and(|v| v != s.revision)
            {
                return Err("Stale skill manifest".into());
            }
            match method {
                "skills/get" if file.path == "SKILL.md" => out["skill"] = native(s),
                "resources/read" => out["contents"] = json!([self.file_value(s, file).await?]),
                _ => return Err(MISSING.into()),
            }
        }
        Ok(out)
    }

    pub(crate) async fn skill_resources(&self) -> Result<Vec<Value>> {
        let catalog = self.skill_catalog().await?;
        let mut resources = vec![];
        for s in catalog.skills {
            for f in &s.files {
                resources.push(json!({"uri":uri(&s.key,&f.path),"name":format!("{}/{}",s.key,f.path),
                    "mimeType":text_type(&f.path).unwrap_or("application/octet-stream"),"size":f.size,
                    "_meta":{"link/revision":s.revision}}));
            }
        }
        Ok(resources)
    }

    pub async fn mcp_skills(&self, args: Value) -> Result<Value> {
        if let Some(action) = args["action"].as_str() {
            let view = self.skill_catalog().await?;
            return match action {
                "status" => {
                    Ok(json!({"scope":view.scope,"digest":view.digest,"known":view.revisions()}))
                }
                "diff" => {
                    let known = serde_json::from_value::<crate::skill_catalog::Baseline>(
                        args["baseline"].clone(),
                    )
                    .unwrap_or_default();
                    Ok(view.delta(&known))
                }
                _ => Err("Unknown skill action".into()),
            };
        }
        let key = args["key"].as_str();
        let name = args["name"].as_str();
        let source = args["source"].as_str();
        if key.is_none() && source.is_none() && (args["app"].is_string() || name == Some("execute"))
        {
            return self.app_skill_data(args).await;
        }
        let mut catalog = self.skill_catalog().await?;
        if let Some(app) = args["app"].as_str() {
            let slug = if app == "executor" { "link" } else { app };
            let prefix = format!("app/{slug}/");
            catalog.skills.retain(|s| s.key.starts_with(&prefix));
            catalog.digest = sha256_hex(json!([catalog.digest, slug]).to_string().as_bytes());
        }
        if let Some(q) = args["query"].as_str() {
            let needle = q.to_lowercase();
            catalog.skills.retain(|s| {
                s.key.to_lowercase().contains(&needle)
                    || s.description.to_lowercase().contains(&needle)
            });
            catalog.digest = sha256_hex(json!([catalog.digest, q]).to_string().as_bytes());
        }
        if let Some(s) = source {
            catalog
                .skills
                .retain(|v| v.key.starts_with(&format!("{s}/")));
            catalog.digest = sha256_hex(json!([catalog.digest, s]).to_string().as_bytes());
        }
        if name.is_some() || key.is_some() {
            let mut matching = catalog
                .skills
                .iter()
                .filter(|s| key.is_none_or(|k| s.key == k) && name.is_none_or(|n| s.name == n));
            let skill = matching.next().ok_or(MISSING)?;
            if matching.next().is_some() {
                return Err("Ambiguous skill name. Pass key from the list, e.g. standalone/guide or app/example/guide.".into());
            }
            if args["revision"]
                .as_str()
                .is_some_and(|v| v != skill.revision)
            {
                return Err("Stale skill revision. List skills again.".into());
            }
            let path = args["file"].as_str().unwrap_or("SKILL.md");
            let file = skill.files.iter().find(|v| v.path == path).ok_or(MISSING)?;
            let data = self.file_value(skill, file).await?;
            let mut result = json!({"key":skill.key,"name":skill.name,"file":path,"revision":skill.revision,
                "digest":file.digest,"mimeType":data["mimeType"],"files":skill.files.iter().map(|p|&p.path).collect::<Vec<_>>()});
            if data.get("text").is_some() {
                result["content"] = data["text"].clone()
            } else {
                result["blob"] = data["blob"].clone()
            }
            return Ok(result);
        }
        let (entries, next) = catalog.slice(
            args["cursor"].as_str(),
            args["limit"].as_u64().unwrap_or(100) as usize,
        )?;
        let mut rows = Vec::new();
        for s in entries {
            let mut row = json!({"key":s.key,"name":s.name,"description":s.description,"revision":s.revision,"version":s.etag,"source":"standalone"});
            if let Some(app) = s.key.strip_prefix("app/").and_then(|k| k.split('/').next()) {
                let a = self
                    .db
                    .get_app(app)
                    .ok()
                    .flatten()
                    .ok_or("App unavailable")?;
                row["app"] = json!({"slug":a.slug,"id":a.id,"name":a.name});
                row["source"] = json!("app");
                row["version"] = json!(a.active_deployment.unwrap_or_else(|| "dpl_builtin".into()));
            }
            rows.push(row);
        }
        Ok(
            json!({"skills":rows,"unavailableApps":[],"catalogDigest":catalog.digest,"nextCursor":next}),
        )
    }
}
