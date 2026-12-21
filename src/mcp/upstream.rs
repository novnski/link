//! Read-only translation of explicitly authorized MCP content. A manifest is
//! a lookup table, never permission to fetch an arbitrary URI or execute text.
use crate::{
    connectors::{McpConnectorConfig, mcp_proxy::resource_rpc},
    db::AppRecord,
    engine::LinkEngine,
    gateway::Connection,
    ids::{sha256_hex, validate_slug},
    skill_registry as registry,
};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    time::Duration,
};
type Result<T> = std::result::Result<T, String>;
pub(crate) const CAPABILITIES: &str = "link/internal-provider-capabilities";
const ORIGIN: &str = "io.github.novnski.link/upstream";
const HIDDEN: &str = "Content not found or visibility changed";
const MAX: usize = 4 * 1024 * 1024;
const EXT: &str = "io.modelcontextprotocol/skills";
fn digest(v: &Value) -> String {
    sha256_hex(v.to_string().as_bytes())
}
fn id(s: &str) -> String {
    sha256_hex(s.as_bytes())[..32].into()
}
fn str_field<'a>(v: &'a Value, k: &str) -> Result<&'a str> {
    v[k].as_str()
        .filter(|s| !s.is_empty() && s.len() <= 4096 && !s.chars().any(char::is_control))
        .ok_or_else(|| HIDDEN.into())
}
pub(crate) fn source_name(target: &str) -> bool {
    target.strip_prefix("upstream/").is_some_and(|s| {
        let n = s.split('.').count();
        (n == 1 || n == 3) && s.split('.').all(validate_slug)
    })
}
#[derive(Clone)]
struct Source {
    app: AppRecord,
    saved: Option<Connection>,
    name: String,
    binding: String,
}
impl Source {
    fn build(e: &LinkEngine, app: &AppRecord, c: Option<&Connection>) -> Option<Self> {
        let name = c.map_or_else(
            || app.slug.clone(),
            |v| v.address.trim_start_matches("tools.").to_owned(),
        );
        let key = format!("upstream/{name}");
        let member = c.and_then(|_| name.split_once('.').map(|(_, s)| format!("{s}.content")));
        if !source_name(&key) || !e.profile_includes(app, member.as_deref()) {
            return None;
        }
        if let Some(profile) = &e.scope {
            let ok = profile
                .allow_skills
                .as_ref()
                .map_or(e.actor.is_some(), |list| {
                    list.iter().any(|s| s == "*" || s == &key)
                });
            if !ok {
                return None;
            }
        }
        if let Some(actor) = &e.actor
            && (!actor.policy.allows("source", &key)
                || !(actor.policy.allows("app", &app.slug)
                    || actor.policy.allows("connection", &name)))
        {
            return None;
        }
        let binding = digest(&json!([
            app.id,
            app.active_deployment,
            c.map(|x| x.generation),
            name,
            e.scope_id(),
            e.scope
        ]));
        Some(Self {
            app: app.clone(),
            saved: c.cloned(),
            name,
            binding: binding[..32].into(),
        })
    }
    fn origin(&self, version: &str) -> Value {
        json!({"source":self.name,"version":version,"trust":"untrusted"})
    }
    fn root(&self) -> String {
        format!("link-upstream://{}/{}/", self.name, self.binding)
    }
    fn active(&self, e: &LinkEngine) -> Result<()> {
        e.revalidate()?;
        let app =
            e.db.get_app(&self.app.id)
                .map_err(|_| HIDDEN)?
                .ok_or(HIDDEN)?;
        let next = if let Some(c) = &self.saved {
            Some(
                e.selected(&json!({"address":c.address}))
                    .map_err(|_| HIDDEN)?,
            )
        } else {
            None
        };
        if Self::build(e, &app, next.as_ref()).is_none_or(|v| v.binding != self.binding) {
            return Err(HIDDEN.into());
        }
        Ok(())
    }
    async fn rpc(&self, e: &LinkEngine, method: &str, params: Value) -> Result<Value> {
        self.active(e)?;
        let value = if let Some(saved) = &self.saved {
            e.saved_rpc(saved, method, params).await
        } else {
            let cfg: McpConnectorConfig = e.connector_config(&self.app)?;
            let http = e.mcp_http(&cfg).await?;
            let mut registry = crate::crypto::SecretHandleRegistry::new();
            let headers = match &cfg {
                McpConnectorConfig::Http { url, .. } => {
                    e.connector_auth_headers(&self.app.id, url, &mut registry)?
                }
                _ => Default::default(),
            };
            resource_rpc(&http, &cfg, &e.config.data_dir, &headers, method, params).await
        }
        .map_err(|_| HIDDEN)?;
        self.active(e)?;
        if value.to_string().len() > MAX {
            return Err("Content exceeds limit".into());
        }
        Ok(value)
    }
    async fn page(&self, e: &LinkEngine, method: &str, field: &str) -> Result<Vec<Value>> {
        let mut cursors = BTreeSet::new();
        let mut params = json!({});
        let mut records = vec![];
        let mut size = 0;
        for _ in 0..32 {
            let page = self.rpc(e, method, params).await?;
            size += page.to_string().len();
            let items = page[field].as_array().ok_or(HIDDEN)?;
            if size > MAX || records.len() + items.len() > 4096 {
                return Err("Upstream catalog too large".into());
            }
            records.extend(items.iter().cloned());
            if page["nextCursor"].is_null() {
                return Ok(records);
            }
            let next = str_field(&page, "nextCursor")?;
            if !cursors.insert(next.to_owned()) {
                return Err("Repeated upstream cursor".into());
            }
            params = json!({"cursor":next});
        }
        Err("Too many pages".into())
    }
    async fn discover(&self, e: &LinkEngine, which: Kind) -> Result<Vec<Item>> {
        let caps = self.rpc(e, CAPABILITIES, json!({})).await?;
        let mut data = vec![];
        let mut names = BTreeSet::new();
        for kind in [
            Kind::Prompts,
            Kind::Resources,
            Kind::Templates,
            Kind::Skills,
        ] {
            if which != Kind::All && which != kind {
                continue;
            }
            if !match kind {
                Kind::Prompts => caps["prompts"].is_object(),
                Kind::Resources | Kind::Templates => caps["resources"].is_object(),
                Kind::Skills => caps["extensions"][EXT].is_object(),
                Kind::All => false,
            } {
                continue;
            }
            let (method, field) = kind.method();
            for raw in self.page(e, method, field).await? {
                if super::extensions::app_only(&raw)
                    || raw["uri"].as_str().is_some_and(|v| v.starts_with("ui://"))
                {
                    continue;
                }
                let item = Item::new(self, kind, raw)?;
                if !names.insert((kind, item.public.clone())) {
                    return Err("Ambiguous upstream reference".into());
                }
                data.push(item);
            }
        }
        Ok(data)
    }
}
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Kind {
    Prompts,
    Resources,
    Templates,
    Skills,
    All,
}
impl Kind {
    fn method(self) -> (&'static str, &'static str) {
        match self {
            Self::Prompts => ("prompts/list", "prompts"),
            Self::Resources => ("resources/list", "resources"),
            Self::Templates => ("resources/templates/list", "resourceTemplates"),
            Self::Skills => ("skills/list", "skills"),
            Self::All => unreachable!(),
        }
    }
}

#[derive(Clone)]
struct Item {
    source: Source,
    kind: Kind,
    public: String,
    original: String,
    raw: Value,
    entry: Value,
    version: String,
}
fn template(s: &str) -> Result<(&str, &str, &str)> {
    let (start, r) = s.split_once('{').ok_or(HIDDEN)?;
    let (name, end) = r.split_once('}').ok_or(HIDDEN)?;
    if start.contains('}')
        || end.contains(['{', '}'])
        || name.is_empty()
        || !name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
    {
        return Err(HIDDEN.into());
    }
    Ok((start, name, end))
}
fn skill_path<'a>(uri: &'a str, root: &str) -> Result<&'a str> {
    let path = uri.strip_prefix(root).ok_or(HIDDEN)?;
    registry::checked_path(path)?;
    if path.contains(['%', '?', '#']) {
        return Err(HIDDEN.into());
    }
    Ok(path)
}
impl Item {
    fn new(source: &Source, kind: Kind, raw: Value) -> Result<Self> {
        let field = match kind {
            Kind::Prompts => "name",
            Kind::Templates => "uriTemplate",
            _ => "uri",
        };
        let original = str_field(&raw, field)?.to_owned();
        let version = digest(&raw);
        let mut entry = json!({"_meta":{(ORIGIN):source.origin(&version),"link/revision":version}});
        for k in [
            "description",
            "title",
            "name",
            "mimeType",
            "size",
            "arguments",
            "annotations",
        ] {
            if let Some(v) = raw.get(k) {
                entry[k] = v.clone()
            }
        }
        let public = match kind {
            Kind::Prompts => {
                if original.len() > 128
                    || !original
                        .bytes()
                        .all(|v| v.is_ascii_alphanumeric() || b"._-".contains(&v))
                {
                    return Err(HIDDEN.into());
                }
                format!("{}__{}__{}", source.name, source.binding, original)
            }
            Kind::Resources => format!("{}r/{}", source.root(), id(&original)),
            Kind::Templates => {
                let (_, var, _) = template(&original)?;
                format!("{}t/{}/{{{}}}", source.root(), id(&original), var)
            }
            Kind::Skills => {
                let root = original
                    .strip_suffix("SKILL.md")
                    .filter(|r| r.ends_with('/'))
                    .ok_or(HIDDEN)?;
                let files = raw["resources"].as_array().ok_or(HIDDEN)?;
                if !registry::name_ok(str_field(&raw["frontmatter"], "name")?)
                    || files.len() > registry::COUNT_LIMIT
                {
                    return Err(HIDDEN.into());
                }
                let base = format!(
                    "skill://upstream/{}/{}/{}/",
                    source.name,
                    source.binding,
                    id(root)
                );
                let mut seen = BTreeSet::new();
                let mut resources = vec![];
                let mut total = 0;
                for file in files {
                    let path = skill_path(str_field(file, "uri")?, root)?;
                    let size = file["size"]
                        .as_u64()
                        .filter(|n| *n <= registry::FILE_LIMIT as u64)
                        .ok_or(HIDDEN)?;
                    total += size;
                    if !seen.insert(path.to_lowercase())
                        || total > registry::BUNDLE_LIMIT as u64
                        || !str_field(file, "digest")?
                            .strip_prefix("sha256:")
                            .is_some_and(|s| {
                                s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit())
                            })
                    {
                        return Err(HIDDEN.into());
                    }
                    resources.push(
                        json!({"uri":format!("{base}{path}"),"size":size,"digest":file["digest"]}),
                    );
                }
                if !files.iter().any(|f| f["uri"] == original) {
                    return Err(HIDDEN.into());
                }
                entry["resources"] = json!(resources);
                entry["frontmatter"] = raw["frontmatter"].clone();
                format!("{base}SKILL.md")
            }
            Kind::All => unreachable!(),
        };
        entry[field] = json!(public);
        if matches!(kind, Kind::Resources | Kind::Templates) {
            entry["name"] = json!(format!("{}/{}", source.name, str_field(&raw, "name")?))
        }
        Ok(Self {
            source: source.clone(),
            kind,
            public,
            original,
            raw,
            entry,
            version,
        })
    }
    fn resolve(&self, public: &str) -> Option<(String, Option<&Value>)> {
        match self.kind {
            Kind::Skills => {
                let i = self.entry["resources"]
                    .as_array()?
                    .iter()
                    .position(|p| p["uri"] == public)?;
                let item = &self.raw["resources"][i];
                Some((item["uri"].as_str()?.into(), Some(item)))
            }
            Kind::Templates => {
                let (prefix, _, _) = template(&self.public).ok()?;
                let val = public.strip_prefix(prefix)?;
                if val.is_empty()
                    || val.len() > 256
                    || val == "."
                    || val == ".."
                    || !val
                        .bytes()
                        .all(|c| c.is_ascii_alphanumeric() || b"-_.".contains(&c))
                {
                    return None;
                }
                let (a, _, b) = template(&self.original).ok()?;
                Some((format!("{a}{val}{b}"), None))
            }
            _ if self.public == public => Some((self.original.clone(), None)),
            _ => None,
        }
    }
    async fn read(&self, e: &LinkEngine, uri: &str) -> Result<Value> {
        let (name, meta) = self.resolve(uri).ok_or(HIDDEN)?;
        let mut reply = self
            .source
            .rpc(e, "resources/read", json!({"uri":name}))
            .await?;
        let list = reply["contents"]
            .as_array_mut()
            .filter(|v| v.len() == 1)
            .ok_or(HIDDEN)?;
        let row = &mut list[0];
        if row["uri"] != name || super::extensions::app_only(row) {
            return Err(HIDDEN.into());
        }
        let bytes = bytes(row)?;
        let digest = format!("sha256:{}", sha256_hex(&bytes));
        if let Some(info) = meta
            && (info["size"] != bytes.len() || info["digest"] != digest)
        {
            return Err("Attachment verification failed".into());
        }
        if let Some(expected) = self.raw["digest"].as_str()
            && meta.is_none()
            && expected != digest
        {
            return Err(HIDDEN.into());
        }
        row["uri"] = json!(uri);
        row["_meta"] = json!({(ORIGIN):self.source.origin(&self.version),"digest":digest});
        Ok(json!({"contents":[row],"ttlMs":0,"cacheScope":"private"}))
    }
}
fn bytes(item: &Value) -> Result<Vec<u8>> {
    let data = match (item["text"].as_str(), item["blob"].as_str()) {
        (Some(text), None) => text.as_bytes().to_vec(),
        (None, Some(data)) => STANDARD.decode(data).map_err(|_| HIDDEN)?,
        _ => return Err(HIDDEN.into()),
    };
    if data.len() > MAX {
        return Err("Attachment too large".into());
    }
    Ok(data)
}

fn sources(e: &LinkEngine) -> Result<Vec<Source>> {
    e.revalidate()?;
    let mut out = vec![];
    let saved = e.connections()?;
    for app in e.db.list_apps().map_err(|_| HIDDEN)? {
        match app.kind.as_str() {
            "mcp" => out.extend(Source::build(e, &app, None)),
            "saved-mcp" => {
                for c in saved.iter().filter(|c| c.integration == app.slug) {
                    out.extend(Source::build(e, &app, Some(c)))
                }
            }
            _ => {}
        }
    }
    out.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(out)
}

#[derive(Default)]
struct Collection {
    items: Vec<Item>,
    failed: Vec<String>,
    watched: bool,
}
impl Collection {
    async fn load(e: &LinkEngine, k: Kind, only: Option<&str>) -> Result<Self> {
        let mut out = Self::default();
        let mut bytes = 0;
        let end = tokio::time::Instant::now() + Duration::from_secs(16);
        for source in sources(e)? {
            if only.is_some_and(|s| s != source.name) {
                continue;
            }
            let deadline = end.min(tokio::time::Instant::now() + Duration::from_secs(5));
            let found = tokio::time::timeout_at(deadline, source.discover(e, k)).await;
            if let Ok(Ok(rows)) = found {
                bytes += rows
                    .iter()
                    .map(|row| row.entry.to_string().len())
                    .sum::<usize>();
                if bytes <= 8 * 1024 * 1024 && out.items.len() + rows.len() <= 10_000 {
                    out.watched = true;
                    out.items.extend(rows);
                    continue;
                }
            }
            out.watched = true;
            out.failed.push(source.name);
        }
        e.revalidate()?;
        Ok(out)
    }
}

pub(super) async fn listing(
    e: &LinkEngine,
    k: Kind,
    p: &Value,
    mut rows: Vec<Value>,
) -> Result<Value> {
    let remote = Collection::load(e, k, None).await?;
    rows.extend(remote.items.iter().map(|v| v.entry.clone()));
    let tag = digest(&json!([e.scope_id(), k.method().0, rows, remote.failed]));
    let offset = if let Some(cursor) = p.get("cursor") {
        let (old, n) = cursor
            .as_str()
            .and_then(|s| s.split_once('.'))
            .ok_or("Invalid cursor")?;
        let pos = n.parse::<usize>().map_err(|_| "Invalid cursor")?;
        if old != tag || pos >= rows.len() {
            return Err("Listing changed. Restart pagination.".into());
        }
        pos
    } else {
        0
    };
    let limit = p["limit"]
        .as_u64()
        .unwrap_or(if k == Kind::Skills { 50 } else { 1000 })
        .clamp(1, 1000) as usize;
    let end = (offset + limit).min(rows.len());
    let mut out = json!({(k.method().1):&rows[offset..end],"ttlMs":0,"cacheScope":"private","resultType":"complete",
        "_meta":{"link/revision":tag,"link/unavailable":remote.failed}});
    if end < rows.len() {
        out["nextCursor"] = json!(format!("{tag}.{end}"))
    }
    Ok(out)
}
pub(super) fn forwarded(uri: &str) -> bool {
    uri.starts_with("skill://upstream/") || uri.starts_with("link-upstream://")
}
async fn lookup(e: &LinkEngine, kind: Kind, key: &str) -> Result<Item> {
    let (provider, expected) = if kind == Kind::Prompts {
        key.split_once("__").ok_or(HIDDEN)?
    } else {
        key.strip_prefix("skill://upstream/")
            .or_else(|| key.strip_prefix("link-upstream://"))
            .and_then(|s| s.split_once('/'))
            .ok_or(HIDDEN)?
    };
    let source = sources(e)?
        .into_iter()
        .find(|s| s.name == provider)
        .ok_or(HIDDEN)?;
    if !expected.starts_with(&source.binding) {
        return Err(HIDDEN.into());
    }
    let catalog = Collection::load(e, kind, Some(provider)).await?;
    let mut matches = catalog
        .items
        .into_iter()
        .filter(|item| item.resolve(key).is_some());
    let one = matches.next().ok_or(HIDDEN)?;
    if matches.next().is_some() {
        return Err(HIDDEN.into());
    }
    Ok(one)
}

fn kind_of(uri: &str) -> Kind {
    if uri.starts_with("skill://upstream/") {
        Kind::Skills
    } else if uri.split('/').nth(4) == Some("t") {
        Kind::Templates
    } else {
        Kind::Resources
    }
}
pub(super) async fn fetch(e: &LinkEngine, method: &str, p: &Value) -> Result<Value> {
    let key = str_field(
        p,
        if method == "prompts/get" {
            "name"
        } else {
            "uri"
        },
    )?;
    let kind = if method == "prompts/get" {
        Kind::Prompts
    } else {
        kind_of(key)
    };
    let item = lookup(e, kind, key).await?;
    if p["revision"]
        .as_str()
        .or_else(|| p["_meta"]["link/revision"].as_str())
        .is_some_and(|v| v != item.version)
    {
        return Err("Content listing changed".into());
    }
    match method {
        "resources/read" => item.read(e, key).await,
        "skills/get" if item.kind == Kind::Skills && item.public == key => {
            let r = item
                .source
                .rpc(e, method, json!({"uri":item.original}))
                .await?;
            if r["skill"] != item.raw {
                return Err("Skill manifest changed".into());
            }
            Ok(json!({"skill":item.entry,"cacheScope":"private","ttlMs":0}))
        }
        "prompts/get" => {
            let args = p.get("arguments").cloned().unwrap_or_else(|| json!({}));
            let provided = args.as_object().ok_or(HIDDEN)?;
            let fields = item.raw["arguments"]
                .as_array()
                .cloned()
                .unwrap_or_default();
            if args.to_string().len() > 64 * 1024
                || provided
                    .iter()
                    .any(|(k, v)| !v.is_string() || !fields.iter().any(|f| f["name"] == *k))
                || fields.iter().any(|f| {
                    f["required"] == true
                        && f["name"].as_str().is_none_or(|k| !provided.contains_key(k))
                })
            {
                return Err("Invalid prompt arguments".into());
            }
            let mut data = item
                .source
                .rpc(e, method, json!({"name":item.original,"arguments":args}))
                .await?;
            let messages = data["messages"]
                .as_array_mut()
                .filter(|m| !m.is_empty() && m.len() <= 256)
                .ok_or(HIDDEN)?;
            for msg in messages.iter_mut() {
                if !matches!(msg["role"].as_str(), Some("user" | "assistant")) {
                    return Err(HIDDEN.into());
                }
                let content = &mut msg["content"];
                match content["type"].as_str() {
                    Some("text") if content["text"].is_string() => {}
                    Some("image" | "audio") if content["mimeType"].is_string() => {
                        STANDARD
                            .decode(content["data"].as_str().ok_or(HIDDEN)?)
                            .map_err(|_| HIDDEN)?;
                    }
                    Some("resource" | "resource_link") => {
                        let key = if content["type"] == "resource" {
                            &mut content["resource"]
                        } else {
                            content
                        };
                        let old = str_field(key, "uri")?;
                        let allowed = item.source.discover(e, Kind::Resources).await?;
                        let found = allowed.iter().find(|r| r.original == old).ok_or(HIDDEN)?;
                        key["uri"] = json!(found.public);
                    }
                    _ => return Err(HIDDEN.into()),
                }
            }
            Ok(
                json!({"messages":messages,"_meta":{(ORIGIN):item.source.origin(&item.version)},"ttlMs":0,"cacheScope":"private"}),
            )
        }
        _ => Err(HIDDEN.into()),
    }
}

pub(super) struct Snapshot {
    pub resources: BTreeMap<String, String>,
    pub prompts: BTreeMap<String, String>,
    pub watched: bool,
}
pub(super) async fn snapshot(e: &LinkEngine) -> Result<Snapshot> {
    let data = Collection::load(e, Kind::All, None).await?;
    let mut files = BTreeMap::new();
    let mut prompts = BTreeMap::new();
    for item in data.items {
        if item.kind == Kind::Prompts {
            prompts.insert(item.public, item.version);
        } else {
            if let Some(arr) = item.entry["resources"].as_array() {
                for file in arr {
                    files.insert(
                        str_field(file, "uri")?.into(),
                        str_field(file, "digest")?.into(),
                    );
                }
            }
            files.insert(item.public, item.version);
        }
    }
    Ok(Snapshot {
        resources: files,
        prompts,
        watched: data.watched,
    })
}
pub(super) async fn propose(e: &LinkEngine, p: &Value) -> Result<Value> {
    if !e.operator_for("publish") {
        return Err("Publisher permission required".into());
    }
    let uri = str_field(p, "uri")?;
    let item = lookup(e, Kind::Skills, uri).await?;
    let name = str_field(p, "name")?;
    if item.public != uri || item.raw["frontmatter"]["name"] != name {
        return Err(HIDDEN.into());
    }
    let mut files = vec![];
    let root = uri.strip_suffix("SKILL.md").ok_or(HIDDEN)?;
    for file in item.entry["resources"].as_array().ok_or(HIDDEN)? {
        let path = str_field(file, "uri")?;
        let data = item.read(e, path).await?;
        files.push(json!({"path":skill_path(path,root)?,"data":STANDARD.encode(bytes(&data["contents"][0])?)}));
    }
    let source =
        json!({"source":item.source.name,"uri":uri,"revision":item.version,"trust":"untrusted"});
    let input =
        json!({"action":"import","name":name,"files":files,"expected":str_field(p,"expected")?});
    e.skill_proposal_with_origin(input, Some(source))
}
pub(crate) async fn recheck(e: &LinkEngine, origin: &Value) -> Result<()> {
    let uri = str_field(origin, "uri")?;
    let item = lookup(e, Kind::Skills, uri).await?;
    if origin["source"] != item.source.name || origin["revision"] != item.version {
        return Err("Stale upstream publication".into());
    }
    Ok(())
}
