//! Shared, permission-scoped operations used by the terminal, native app and
//! opted-in web console. No installation state is required by these handlers.
mod accounts;
pub(crate) use accounts::forget_ungranted;
pub(crate) mod clients;
pub(crate) mod marks;
mod team;
use crate::{engine::LinkEngine, gateway::Connection, skill_registry};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use rusqlite::{OptionalExtension, params};
use serde_json::{Value, json};
pub(super) type Result<T> = std::result::Result<T, String>;
pub(crate) fn init(c: &rusqlite::Connection) -> rusqlite::Result<()> {
    c.execute_batch("
    CREATE TABLE IF NOT EXISTS client_observations(
      id INTEGER PRIMARY KEY AUTOINCREMENT, created INTEGER NOT NULL,device TEXT NOT NULL,
      actor TEXT,profile TEXT,transport TEXT NOT NULL,operation TEXT NOT NULL,name TEXT,version TEXT);
    CREATE INDEX IF NOT EXISTS observations_by_device ON client_observations(device,id);
    CREATE TRIGGER IF NOT EXISTS trim_client_observations AFTER INSERT ON client_observations
      BEGIN DELETE FROM client_observations WHERE id<=new.id-4096 OR created<new.created-604800000; END;
    CREATE TABLE IF NOT EXISTS service_delivery(
      address TEXT PRIMARY KEY REFERENCES gateway_connections(address) ON DELETE CASCADE,
      mode TEXT NOT NULL CHECK(mode IN ('individual','shared')),label TEXT);
    CREATE TABLE IF NOT EXISTS presentation(
      address TEXT PRIMARY KEY REFERENCES gateway_connections(address) ON DELETE CASCADE,
      added_by TEXT,brand TEXT NOT NULL DEFAULT 'generic',host TEXT,icon TEXT);")?;
    accounts::init(c)
}
fn field<'a>(v: &'a Value, key: &str) -> Result<&'a str> {
    v[key]
        .as_str()
        .filter(|t| !t.trim().is_empty())
        .ok_or_else(|| format!("Missing {key}"))
}
pub(crate) fn note_service(
    db: &rusqlite::Connection,
    c: &Connection,
    config: &Value,
    creator: Option<&str>,
) -> Result<()> {
    let info = marks::endpoint(config["endpoint"].as_str().unwrap_or_default());
    db.execute(
        "INSERT INTO presentation(address,added_by,brand,host) VALUES(?,?,?,?)
    ON CONFLICT(address) DO UPDATE SET brand=excluded.brand,host=excluded.host",
        params![
            c.address,
            creator,
            info["brand"].as_str().unwrap_or("generic"),
            info["host"].as_str()
        ],
    )
    .map_err(|_| "Cannot save service details")?;
    Ok(())
}
impl LinkEngine {
    pub(crate) fn library_summary(&self) -> Result<Value> {
        self.revalidate()?;
        let owner = self.actor.is_none() && self.scope.is_none();
        let shared = self.shared();
        let admin = shared && (owner || self.actor.as_ref().is_some_and(|a| a.role == "admin"));
        let console = if crate::console::enabled(self) {
            Some(format!("{}/console", self.external_base()?))
        } else {
            None
        };
        Ok(json!({
            "seen": clients::recent(self)?,
            "console": console,
            "owner": owner,
            "admin": admin,
            "shared": shared,
            "subject": self.actor.as_ref().map_or("local",|a|a.subject.as_str()),
            "profile": self.scope.as_ref().map(|s| &s.slug),
            "publish": !shared&&owner || self.operator_for("publish"),
            "review": !shared&&owner || self.operator_for("review"),
            "groups": self.actor.as_ref().map(|a|&a.groups)
        }))
    }
    pub(crate) fn presentation(&self, c: &Connection, item: &mut Value) -> Result<()> {
        let meta = self
            .db
            .lock()
            .query_row(
                "SELECT added_by,brand,host,icon FROM presentation WHERE address=?",
                [&c.address],
                |r| {
                    Ok((
                        r.get::<_, Option<String>>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, Option<String>>(2)?,
                        r.get::<_, Option<String>>(3)?,
                    ))
                },
            )
            .optional()
            .map_err(|_| "Service details unavailable")?;
        let (creator, brand, host, selected) = meta.unwrap_or_else(|| {
            let info = self
                .secret_for(c)
                .ok()
                .map(|p| marks::endpoint(p.config["endpoint"].as_str().unwrap_or_default()))
                .unwrap_or_default();
            (
                None,
                info["brand"].as_str().unwrap_or("generic").into(),
                info["host"].as_str().map(String::from),
                None,
            )
        });
        item["generation"] = json!(c.generation);
        item["addedBy"] = json!(creator);
        item["brand"] = json!(selected.as_ref().unwrap_or(&brand));
        item["icon"] = json!(selected);
        item["host"] = json!(host);
        item["providerAccount"] = Value::Null;
        if let Some((mode, account)) = self.delivery(c)? {
            item["accountMode"] = json!(mode);
            item["providerAccount"] = json!(account);
        }
        Ok(())
    }
    async fn library_probe(&self, v: &Value) -> Result<Value> {
        let address = field(v, "address")?;
        let rows = if self.actor.is_some() {
            self.client_catalog()?
        } else {
            self.saved_catalog(&Value::Null, true)?
        };
        let row = rows
            .iter()
            .find(|s| s["address"] == address)
            .ok_or("Forbidden")?;
        if row["reviewState"] == "quarantined" {
            return Err("Review the isolated provider first.".into());
        }
        if let Some(generation) = v.get("generation").filter(|g| !g.is_null())
            && row["generation"] != *generation
        {
            return Err("Conflict: connection changed. Reload before testing.".into());
        }
        let mut tools = vec![];
        let available = row["tools"].as_array().ok_or("Missing tool list")?;
        if self.actor.is_some() && available.iter().all(|v| v["policy"] == "block") {
            return Err("No authorized tools on this profile.".into());
        }
        if let Some(c) = self
            .connections()?
            .into_iter()
            .find(|c| c.address == address)
        {
            let catalog = self
                .provider_catalog(&c)
                .await
                .map_err(|_| "Discovery failed. Check the account and provider.")?;
            if available.is_empty()
                && self.actor.is_none()
                && self.scope.is_none()
                && !catalog.is_empty()
            {
                let preview = self.preview_first_catalog(&c, &catalog)?;
                let tools = preview
                    .into_iter()
                    .filter(|v| v["policy"] != "block")
                    .map(|v| json!({"name":v["name"],"path":v["path"],"policy":v["policy"]}))
                    .collect::<Vec<_>>();
                if tools.is_empty() {
                    return Err("No tools available under the current access rules.".into());
                }
                return Ok(
                    json!({"address":address,"firstDiscovery":true,"toolCount":tools.len(),"tools":tools,"checkedAt":chrono::Utc::now().timestamp_millis()}),
                );
            }
            let mut live = std::collections::HashMap::with_capacity(catalog.len());
            for item in &catalog {
                let name = field(item, "name")?;
                if live.insert(name, item).is_some() {
                    return Err("Provider returned duplicate tool names.".into());
                }
            }
            let db = self.db.lock();
            let mut lookup = db
                .prepare("SELECT upstream,input,kind,description,output FROM gateway_tools WHERE path=? AND address=?")
                .map_err(|_| "Missing catalog")?;
            for tool in available.iter().filter(|v| v["policy"] != "block") {
                let (upstream, schema, kind, description, output): (
                    String,
                    String,
                    String,
                    String,
                    Option<String>,
                ) = lookup
                    .query_row(params![tool["path"].as_str(), address], |r| {
                        Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
                    })
                    .map_err(|_| "Catalog changed")?;
                let Some(current) = live.get(upstream.as_str()) else {
                    continue;
                };
                let expected: Value =
                    serde_json::from_str(&schema).map_err(|_| "Invalid stored schema")?;
                if !crate::gateway::compatible_definition(current, &expected, &kind) {
                    continue;
                }
                if self.actor.is_none()
                    && (current["description"].as_str().unwrap_or(&upstream) != description
                        || current["outputSchema"]
                            != serde_json::from_str::<Value>(output.as_deref().unwrap_or("null"))
                                .map_err(|_| "Invalid output schema")?)
                {
                    continue;
                }
                tools
                    .push(json!({"name":tool["name"],"path":tool["path"],"policy":tool["policy"]}));
            }
            if self.actor.is_none()
                && (catalog.len() != available.len()
                    || tools.len() != available.iter().filter(|v| v["policy"] != "block").count())
            {
                return Err("Catalog changed. Refresh tools to review the new definitions.".into());
            }
        } else {
            let app = self
                .db
                .get_app(field(row, "integration")?)
                .map_err(|_| "App unavailable")?
                .ok_or("App removed")?;
            let manifest = self.load_app_manifest(&app).await?;
            for t in &manifest.tools {
                if self.permitted_tool(&app, t)
                    && let Some(tool) = available
                        .iter()
                        .find(|tool| tool["name"] == t.name && tool["policy"] != "block")
                {
                    tools.push(json!({"name":t.name,"path":tool["path"],"policy":tool["policy"]}));
                }
            }
        }
        self.revalidate()?;
        if tools.is_empty() {
            return Err("No authorized tools returned. Check sign-in and access.".into());
        }
        Ok(
            json!({"address":address,"toolCount":tools.len(),"tools":tools,"checkedAt":chrono::Utc::now().timestamp_millis()}),
        )
    }
    pub(crate) async fn library_action(&self, v: &Value) -> Result<Value> {
        self.revalidate()?;
        let owner = self.actor.is_none() && self.scope.is_none();
        let action = field(v, "action")?;
        match action {
            "admin" | "team" | "effective" | "invite" => self.team_action(v),
            "probe" => self.library_probe(v).await,
            "recognize" => Ok(marks::endpoint(field(v, "url")?)),
            "icon" if owner => {
                let c = self.selected(v)?;
                let icon = field(v, "icon")?;
                if v["address"] != c.address || !marks::allowed(icon) {
                    return Err("Unknown icon or connection".into());
                }
                let config = self.secret_for(&c)?.config;
                let mut db = self.db.lock();
                let tx = db.transaction().map_err(|_| "Storage unavailable")?;
                let (generation,prior):(i64,Option<String>)=tx.query_row(
                    "SELECT c.generation,p.icon FROM gateway_connections c LEFT JOIN presentation p
                      ON c.address=p.address WHERE c.address=?",
                    [&c.address],|r|Ok((r.get(0)?,r.get(1)?))
                ).map_err(|_|"Service unavailable")?;
                if generation != c.generation
                    || v.get("expected").is_some_and(|expected| {
                        expected != &json!({"icon":prior,"generation":generation})
                    })
                {
                    return Err(
                        "Conflict: connection or icon changed. Reopen it before choosing a mark."
                            .into(),
                    );
                }
                // A saved service from an older gateway may lack presentation
                // metadata. Preserve automatic recognition when clearing an override.
                note_service(&tx, &c, &config, None)?;
                tx.execute(
                    "UPDATE presentation SET icon=? WHERE address=?",
                    params![(icon != "auto").then_some(icon), c.address],
                )
                .map_err(|_| "Could not save icon")?;
                tx.commit().map_err(|_| "Could not save icon")?;
                self.gateway.auth.changed();
                Ok(json!({"saved":true}))
            }
            "personal-instructions" if owner && !self.shared() => {
                let name = field(v, "name")?;
                if !skill_registry::name_ok(name) {
                    return Err("Select a standalone skill.".into());
                }
                let source=self.mcp_skills(json!({"key":format!("standalone/{name}"), "revision":field(v,"revision")?})).await?;
                if self.shared() {
                    return Err("Choose a personal gateway.".into());
                }
                Ok(
                    json!({"key":source["key"],"revision":source["revision"],"content":source["content"]}),
                )
            }
            "share-target" if self.operator_for("publish") => {
                let caller = self
                    .actor
                    .as_ref()
                    .ok_or("Choose your own paired identity.")?;
                Ok(
                    json!({"workspace":caller.workspace,"subject":caller.subject,"groups":caller.groups}),
                )
            }
            "share-instructions" if self.operator_for("publish") => {
                let team = field(v, "team")?;
                let name = field(v, "name")?;
                let raw = field(v, "text")?;
                let req = skill_registry::Request::Import {
                    name: name.into(),
                    expected: Some("*".into()),
                    files: vec![skill_registry::Upload {
                        path: "SKILL.md".into(),
                        data: STANDARD.encode(raw),
                    }],
                };
                self.propose_team_copy(json!(req), team)?;
                Ok(json!({"pending":true}))
            }
            "skill" => self.console_skill(field(v, "name")?, false),
            "edit" | "retire" => self.console_edit(v, action == "retire"),
            "rule" if owner && !self.shared() => {
                let target = field(v, "target")?;
                if !target.starts_with("tools.") || v.get("expected").is_none() {
                    return Err("Review current access first.".into());
                }
                self.set_access(
                    &json!({"target":target,"action":field(v,"mode")?,"expected":v["expected"]}),
                )
            }
            "write-skill" if owner && !self.shared() || self.operator_for("publish") => {
                let name = field(v, "name")?;
                let text = field(v, "text")?;
                let description = field(v, "description")?;
                let raw = format!(
                    "---\nname: {}\ndescription: {}\n---\n{}",
                    json!(name),
                    json!(description),
                    text
                );
                let req = skill_registry::Request::Import {
                    name: name.into(),
                    files: vec![skill_registry::Upload {
                        path: "SKILL.md".into(),
                        data: STANDARD.encode(raw),
                    }],
                    expected: Some("*".into()),
                };
                if self.shared() {
                    self.skill_proposal(json!(req))?;
                    Ok(json!({"pending":true}))
                } else {
                    self.registry_source(req, "link")
                }
            }
            _ => Err("Forbidden".into()),
        }
    }
}
