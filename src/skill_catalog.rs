//! A catalog view belongs to exactly one effective caller. Compute revisions
//! over visible content only. Never use one global counter for disclosure.
use crate::{engine::LinkEngine, ids::sha256_hex, skill_registry as registry};
use axum::{
    Extension, Json,
    extract::Query,
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
};
use base64::{Engine, engine::general_purpose::STANDARD};
use rusqlite::Connection;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeMap;

type Result<T> = std::result::Result<T, String>;
fn err(_: rusqlite::Error) -> String {
    "Skill catalog unavailable".into()
}
pub(crate) fn init(c: &Connection) -> rusqlite::Result<()> {
    c.execute_batch("CREATE TABLE IF NOT EXISTS skill_instance(singleton INTEGER PRIMARY KEY CHECK(singleton=1),id TEXT NOT NULL);
       INSERT OR IGNORE INTO skill_instance VALUES(1,lower(hex(randomblob(24))));")
}
pub(crate) fn path(p: &str) -> bool {
    matches!(
        p,
        "/v1/skills/manifest"
            | "/v1/skills/content"
            | "/v1/skills/diff"
            | "/v1/skills/history"
            | "/v1/skills/publish"
    )
}

#[derive(Clone)]
pub struct Reader(pub LinkEngine);
#[derive(Debug, Serialize, Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct FileInfo {
    pub path: String,
    pub digest: String,
    pub size: usize,
}
#[derive(Debug, Serialize, Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct Entry {
    pub frontmatter: Value,
    pub key: String,
    pub name: String,
    pub description: String,
    pub revision: String,
    pub etag: String,
    pub files: Vec<FileInfo>,
}
#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct Catalog {
    pub scope: String,
    pub digest: String,
    pub skills: Vec<Entry>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Options {
    cursor: Option<String>,
    limit: Option<usize>,
    after: Option<String>,
    wait_ms: Option<u64>,
}
#[derive(Deserialize)]
pub struct Content {
    key: String,
    revision: String,
    file: Option<String>,
}
#[derive(Deserialize, Default, Serialize)]
#[serde(default)]
pub struct Baseline {
    pub scope: String,
    pub digest: String,
    pub known: BTreeMap<String, String>,
}

pub(crate) fn digest(scope: &str, map: &BTreeMap<String, String>) -> String {
    sha256_hex(json!([scope, map]).to_string().as_bytes())
}
impl Catalog {
    pub fn revisions(&self) -> BTreeMap<String, String> {
        self.skills
            .iter()
            .map(|s| (s.key.clone(), s.revision.clone()))
            .collect()
    }
    pub fn slice(&self, cursor: Option<&str>, limit: usize) -> Result<(&[Entry], Option<String>)> {
        let start = match cursor {
            None => 0,
            Some(c) => {
                let (digest, i) = c.split_once('.').ok_or("Invalid page")?;
                if digest != self.digest {
                    return Err("Catalog changed".into());
                }
                let pos = i.parse::<usize>().map_err(|_| "Invalid page")?;
                if pos >= self.skills.len() {
                    return Err("Invalid page".into());
                }
                pos
            }
        };
        let end = (start + limit.clamp(1, 100)).min(self.skills.len());
        Ok((
            &self.skills[start..end],
            (end != self.skills.len()).then(|| format!("{}.{end}", self.digest)),
        ))
    }
    pub fn delta(&self, old: &Baseline) -> Value {
        if old.scope != self.scope || old.digest != digest(&old.scope, &old.known) {
            return json!({"scope":self.scope,"digest":self.digest,"fullRefresh":true});
        }
        let current = self.revisions();
        let mut added = vec![];
        let mut updated = vec![];
        for (k, v) in &current {
            match old.known.get(k) {
                None => added.push(k),
                Some(prior) if prior != v => updated.push(k),
                _ => {}
            }
        }
        let removed = old
            .known
            .keys()
            .filter(|k| !current.contains_key(*k))
            .collect::<Vec<_>>();
        json!({"scope":self.scope,"digest":self.digest,"fullRefresh":false,"added":added,"updated":updated,"removed":removed,"syncRequired":old.digest!=self.digest})
    }
}

pub(crate) fn router_name(path: &str) -> String {
    if path.is_empty() {
        "tools".into()
    } else {
        format!("tools-{}", path.replace('.', "-"))
    }
}

pub(crate) fn manifest_entries(
    slug: &str,
    manifest: &crate::runtime::AppManifest,
) -> Result<Vec<(Entry, Value)>> {
    let mut items = Vec::new();
    for skill in &manifest.skills {
        items.push(app_entry(
            slug,
            &skill.name,
            &skill.description,
            &skill.content,
            &skill.files,
        )?);
    }
    for router in &manifest.routers {
        if let Some(text) = &router.instructions {
            let name = router_name(&router.path);
            items.push(app_entry(
                slug,
                &name,
                router.description.as_deref().unwrap_or(&name),
                text,
                &Default::default(),
            )?);
        }
    }
    items.sort_by(|a, b| a.0.key.cmp(&b.0.key));
    if items.windows(2).any(|p| p[0].0.key == p[1].0.key) {
        return Err("Ambiguous app skill key".into());
    }
    Ok(items)
}

pub(crate) fn app_entry(
    app: &str,
    name: &str,
    description: &str,
    raw: &str,
    resources: &std::collections::HashMap<String, String>,
) -> Result<(Entry, Value)> {
    let mut bytes = resources
        .iter()
        .map(|(p, b)| registry::Upload {
            path: p.clone(),
            data: STANDARD.encode(b),
        })
        .collect::<Vec<_>>();
    let description = if description.is_empty() {
        name
    } else {
        description
    };
    // App metadata is authoritative. Do not interpret arbitrary markdown as a second header.
    let front = serde_yaml::to_string(&json!({"name":name,"description":description}))
        .map_err(|_| "Invalid app skill")?;
    let body = format!("---\n{front}---\n{raw}\n");
    bytes.push(registry::Upload {
        path: "SKILL.md".to_owned(),
        data: STANDARD.encode(body),
    });
    let tree = registry::validate(name, bytes)?;
    let files = tree
        .files
        .iter()
        .map(|(path, b)| FileInfo {
            path: path.clone(),
            size: b.len(),
            digest: format!("sha256:{}", sha256_hex(b)),
        })
        .collect::<Vec<_>>();
    let bundle=files.iter().map(|f|json!({"path":f.path,"digest":f.digest,"size":f.size,"data":STANDARD.encode(&tree.files[&f.path])})).collect::<Vec<_>>();
    let entry = Entry {
        frontmatter: tree.metadata.clone(),
        key: format!("app/{app}/{name}"),
        name: name.into(),
        description: description.into(),
        etag: tree.revision.clone(),
        revision: tree.revision,
        files,
    };
    Ok((
        entry.clone(),
        json!({"key":entry.key,"name":entry.name,"description":entry.description,"revision":entry.revision,"etag":entry.etag,"files":bundle}),
    ))
}

impl LinkEngine {
    pub(crate) fn visible_standalone(&self, name: &str) -> bool {
        let key = format!("standalone/{name}");
        let profile = self.scope.as_ref().is_none_or(|s| {
            s.allow_skills
                .as_ref()
                .map_or(self.actor.is_some(), |names| {
                    names.iter().any(|k| k == "*" || k == &key)
                })
        });
        profile
            && self
                .actor
                .as_ref()
                .is_none_or(|a| a.policy.allows("skill", &key))
    }
    fn standalone_entries(&self) -> Result<Vec<Entry>> {
        let db = self.db.lock();
        let rows = registry::search(&db, "")?;
        let mut entries = vec![];
        let mut stmt=db.prepare("SELECT path,digest,length(content) FROM shared_skill_files WHERE skill_id=? AND version=? ORDER BY path").map_err(err)?;
        for v in rows {
            let name = v["name"].as_str().ok_or("Missing skill name")?;
            if !self.visible_standalone(name) {
                continue;
            }
            let files = stmt
                .query_map(
                    rusqlite::params![v["id"].as_str(), v["version"].as_u64()],
                    |r| {
                        Ok(FileInfo {
                            path: r.get(0)?,
                            digest: r.get(1)?,
                            size: r.get(2)?,
                        })
                    },
                )
                .map_err(err)?
                .collect::<rusqlite::Result<Vec<_>>>()
                .map_err(err)?;
            entries.push(Entry {
                frontmatter: v["frontmatter"].clone(),
                key: format!("standalone/{name}"),
                name: name.into(),
                description: v["description"].as_str().unwrap_or("").into(),
                revision: v["revision"].as_str().ok_or("Missing revision")?.to_owned(),
                etag: v["etag"].as_str().ok_or("Missing version")?.to_owned(),
                files,
            })
        }
        Ok(entries)
    }

    async fn app_entries(&self, wanted: Option<&str>) -> Result<Vec<(Entry, Value)>> {
        let mut entries = vec![];
        for app in self
            .db
            .list_apps()
            .map_err(|_| "Skill source unavailable")?
        {
            if !matches!(app.kind.as_str(), "builtin" | "script") || !self.app_skills(&app) {
                continue;
            }
            if wanted.is_some_and(|w| !w.starts_with(&format!("app/{}/", app.slug))) {
                continue;
            }
            // Invalid or unavailable legacy deployments must not break other
            // apps, their subscriptions or their pinned skill downloads.
            let Ok(manifest) = self.load_app_manifest(&app).await else {
                continue;
            };
            let Ok(items) = manifest_entries(&app.slug, &manifest) else {
                continue;
            };
            entries.extend(
                items
                    .into_iter()
                    .filter(|(item, _)| self.skill_allowed(&app.slug, &item.name)),
            );
        }
        Ok(entries)
    }

    pub(crate) async fn skill_catalog(&self) -> Result<Catalog> {
        self.revalidate()?;
        let instance: String = self
            .db
            .lock()
            .query_row("SELECT id FROM skill_instance", [], |r| r.get(0))
            .map_err(err)?;
        let scope = sha256_hex(
            json!([instance, self.scope_id(), self.scope])
                .to_string()
                .as_bytes(),
        );
        let mut skills = self.standalone_entries()?;
        skills.extend(
            self.app_entries(None)
                .await?
                .into_iter()
                .map(|(entry, _)| entry),
        );
        skills.sort_by(|a, b| a.key.cmp(&b.key));
        if skills.windows(2).any(|p| p[0].key == p[1].key) {
            return Err("Ambiguous skill key".into());
        }
        self.revalidate()?;
        let mut catalog = Catalog {
            scope,
            digest: String::new(),
            skills,
        };
        catalog.digest = digest(&catalog.scope, &catalog.revisions());
        Ok(catalog)
    }

    pub(crate) async fn skill_bundle(&self, key: &str, revision: &str) -> Result<Value> {
        self.revalidate()?;
        let mut v = if let Some(name) = key.strip_prefix("standalone/") {
            if !self.visible_standalone(name) {
                return Err("Skill not found".into());
            }
            registry::show(&self.db.lock(), name, None)?
        } else {
            self.app_entries(Some(key))
                .await?
                .into_iter()
                .find(|(entry, _)| entry.key == key)
                .map(|(_, v)| v)
                .ok_or("Skill not found")?
        };
        if v["revision"] != revision {
            return Err("Revision changed".into());
        }
        self.revalidate()?;
        v["key"] = json!(key);
        for k in ["owner", "provenance", "created", "id"] {
            v.as_object_mut().ok_or("Invalid bundle")?.remove(k);
        }
        Ok(v)
    }
}

pub(crate) async fn manifest(
    Extension(Reader(e)): Extension<Reader>,
    Query(q): Query<Options>,
    headers: HeaderMap,
) -> Response {
    let until = tokio::time::Instant::now()
        + std::time::Duration::from_millis(q.wait_ms.unwrap_or(0).min(20000));
    let mut rx = e.gateway.auth.revision.subscribe();
    loop {
        if let Some(scope) = &e.scope
            && e.actor.is_none()
        {
            let token = headers
                .get("authorization")
                .and_then(|h| h.as_bytes().strip_prefix(b"Bearer "))
                .unwrap_or_default();
            if !e
                .profile(&scope.slug, Some(token))
                .is_ok_and(|current| json!(current) == json!(scope))
            {
                return StatusCode::UNAUTHORIZED.into_response();
            }
        }
        let Ok(catalog) = e.skill_catalog().await else {
            return StatusCode::CONFLICT.into_response();
        };
        let Ok((rows, next)) = catalog.slice(q.cursor.as_deref(), q.limit.unwrap_or(100)) else {
            return (StatusCode::CONFLICT, Json(json!({"fullRefresh":true}))).into_response();
        };
        if q.after.as_ref() == Some(&catalog.digest) && tokio::time::Instant::now() < until {
            let wait = until.min(tokio::time::Instant::now() + std::time::Duration::from_secs(1));
            tokio::select! {
                _ = tokio::time::timeout_at(wait, rx.changed()) => {},
                _ = e.gateway.shutdown() => return StatusCode::SERVICE_UNAVAILABLE.into_response(),
            }
            continue;
        }
        let tag = format!("\"{}\"", catalog.digest);
        let unchanged = q.cursor.is_none()
            && headers
                .get("if-none-match")
                .is_some_and(|s| s == tag.as_str());
        let mut response = if unchanged {
            StatusCode::NOT_MODIFIED.into_response()
        } else {
            Json(json!({"scope":catalog.scope,"digest":catalog.digest,"skills":rows,"next":next,"complete":next.is_none()&&q.cursor.is_none()})).into_response()
        };
        response.headers_mut().insert("etag", tag.parse().unwrap());
        return response;
    }
}

pub(crate) async fn diff(
    Extension(Reader(e)): Extension<Reader>,
    Json(b): Json<Baseline>,
) -> Response {
    match e.skill_catalog().await {
        Ok(c) => Json(c.delta(&b)).into_response(),
        Err(_) => StatusCode::CONFLICT.into_response(),
    }
}
pub(crate) async fn content(
    Extension(Reader(e)): Extension<Reader>,
    Query(q): Query<Content>,
) -> Response {
    let value = match e.skill_bundle(&q.key, &q.revision).await {
        Ok(v) => v,
        Err(s) if s == "Revision changed" => return StatusCode::CONFLICT.into_response(),
        Err(_) => return StatusCode::NOT_FOUND.into_response(),
    };
    if let Some(path) = q.file {
        let Some(file) = value["files"]
            .as_array()
            .and_then(|fs| fs.iter().find(|v| v["path"] == path))
        else {
            return StatusCode::NOT_FOUND.into_response();
        };
        let Ok(data) = STANDARD.decode(file["data"].as_str().unwrap_or_default()) else {
            return StatusCode::INTERNAL_SERVER_ERROR.into_response();
        };
        return (
            [
                ("content-type", "application/octet-stream"),
                ("content-disposition", "attachment"),
            ],
            data,
        )
            .into_response();
    }
    Json(value).into_response()
}

/// A client opts in per request. Never send the manifest with an unrelated
/// result. History is useful only when its digest authenticates the same view.
pub(crate) const HINT: &str = "io.github.novnski.link/skills";
pub(crate) async fn hint(e: &LinkEngine, prior: &Value, reply: &mut Value) {
    let Some(old) = prior["digest"]
        .as_str()
        .filter(|v| !v.is_empty() && v.len() <= 256)
    else {
        return;
    };
    if !reply["result"].is_object() {
        return;
    }
    let Ok(view) = e.skill_catalog().await else {
        return;
    };
    if view.digest == old {
        return;
    }
    let mut change = json!({"status":"stale","digest":view.digest,"fullRefresh":true});
    if prior["known"].as_object().is_some_and(|h| h.len() <= 2048)
        && let Ok(baseline) = serde_json::from_value::<Baseline>(prior.clone())
    {
        let delta = view.delta(&baseline);
        if delta.to_string().len() < 8192 {
            change = delta;
            change["status"] = json!("stale");
        }
    }
    reply["result"]["_meta"][HINT] = change;
}
