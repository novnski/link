use crate::{
    db::AppRecord,
    engine::LinkEngine,
    ids::{sha256_hex, validate_slug},
};
use rusqlite::{OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use subtle::ConstantTimeEq;

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Scope {
    pub id: String,
    pub slug: String,
    pub allow: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub allow_skills: Option<Vec<String>>,
    pub read_only: bool,
    pub tool_mode: Option<String>,
    pub max_result_bytes: Option<usize>,
}
fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}
impl LinkEngine {
    pub(crate) fn init_profiles(&self) -> Result<(), String> {
        let c = self.db.lock();
        c.execute_batch("CREATE TABLE IF NOT EXISTS profiles(
        slug TEXT PRIMARY KEY, id TEXT UNIQUE NOT NULL, token_hash TEXT NOT NULL, settings TEXT NOT NULL);
        CREATE TABLE IF NOT EXISTS profile_members(profile_id TEXT REFERENCES profiles(id) ON DELETE CASCADE,target TEXT NOT NULL,PRIMARY KEY(profile_id,target));
        CREATE TABLE IF NOT EXISTS remembered(profile TEXT, app TEXT, deployment TEXT,tool TEXT,expires INTEGER,PRIMARY KEY(profile,app,tool));").map_err(err)?;
        crate::workspace::init(&c).map_err(err)
    }
    pub fn profile_control(&self, v: &Value) -> Result<Value, String> {
        let mut db = self.db.lock();
        let action = v["action"].as_str().unwrap_or("list");
        if action == "list" {
            let mut q = db
                .prepare("SELECT settings FROM profiles ORDER BY slug")
                .map_err(err)?;
            let rows = q
                .query_map([], |r| r.get::<_, String>(0))
                .map_err(err)?
                .map(|s| serde_json::from_str::<Value>(&s.map_err(err)?).map_err(err))
                .collect::<Result<Vec<_>, String>>()?;
            return Ok(json!({"profiles":rows}));
        }
        let slug = v["slug"]
            .as_str()
            .filter(|s| validate_slug(s) && *s != "default" && *s != "whoami")
            .ok_or("invalid_profile_slug")?;
        let tx = db.transaction().map_err(err)?;
        let existing = tx
            .query_row("SELECT settings FROM profiles WHERE slug=?", [slug], |r| {
                r.get::<_, String>(0)
            })
            .optional()
            .map_err(err)?;
        // An interactive editor may have displayed an older profile while a
        // different operator changed its grants. Compare inside the write transaction.
        if let Some(expected) = v.get("expected") {
            let actual = existing
                .as_deref()
                .map(serde_json::from_str::<Value>)
                .transpose()
                .map_err(err)?
                .unwrap_or(Value::Null);
            if actual != *expected {
                return Err("Profile changed. Reload and review access again.".into());
            }
        }
        if action == "create" && existing.is_some() {
            return Err("profile_exists".into());
        }
        if action != "create" && existing.is_none() {
            return Err("unknown_profile".into());
        }
        if action == "delete" {
            tx.execute(
                "DELETE FROM remembered WHERE profile=(SELECT id FROM profiles WHERE slug=?)",
                [slug],
            )
            .map_err(err)?;
            tx.execute("DELETE FROM profiles WHERE slug=?", [slug])
                .map_err(err)?;
            crate::audit::change(&tx, self.actor.as_ref(), "profile", "delete")?;
            tx.commit().map_err(err)?;
            return Ok(json!({"deleted":slug}));
        }
        let mut scope: Scope = if let Some(settings) = existing {
            serde_json::from_str(&settings).map_err(err)?
        } else {
            Scope {
                id: crate::ids::new_call_id(),
                slug: slug.into(),
                ..Default::default()
            }
        };
        if let Some(members) = v["allow"].as_array() {
            scope.allow = members
                .iter()
                .map(|m| {
                    m.as_str()
                        .filter(|s| !s.is_empty())
                        .map(|s| crate::ids::tool_target(s).to_string())
                        .ok_or("invalid_member")
                })
                .collect::<Result<Vec<_>, _>>()?;
            scope.allow.sort();
            scope.allow.dedup();
        }
        if let Some(names) = v["allowSkills"].as_array() {
            let mut all = vec![];
            for n in names {
                let n = n.as_str().ok_or("Invalid skill key")?;
                if n != "*"
                    && !n.starts_with("standalone/")
                    && !n.starts_with("app/")
                    && !crate::mcp::upstream::source_name(n)
                {
                    return Err("Use a qualified skill key".into());
                }
                all.push(n.to_owned());
            }
            all.sort();
            all.dedup();
            scope.allow_skills = Some(all)
        }
        if let Some(read) = v["readOnly"].as_bool() {
            scope.read_only = read;
        }
        if let Some(mode) = v["toolMode"].as_str() {
            if !matches!(mode, "codemode" | "direct" | "per-app") {
                return Err("invalid_tool_mode".into());
            }
            scope.tool_mode = Some(mode.into());
        }
        if let Some(n) = v["maxResultBytes"].as_u64() {
            scope.max_result_bytes = Some(n as usize)
        }
        let mut reply = json!({"profile":scope,"endpoint":format!("/mcp/{slug}")});
        let settings = serde_json::to_string(&scope).map_err(err)?;
        match action {
            "create" | "rotate-token" => {
                let token = hex::encode(rand::random::<[u8; 32]>());
                tx.execute("INSERT INTO profiles(slug,id,token_hash,settings) VALUES(?,?,?,?) ON CONFLICT(slug) DO UPDATE SET token_hash=excluded.token_hash,settings=excluded.settings",params![slug,scope.id,sha256_hex(token.as_bytes()),settings]).map_err(err)?;
                reply["token"] = json!(token);
            }
            "edit" => {
                tx.execute(
                    "UPDATE profiles SET settings=? WHERE slug=?",
                    params![settings, slug],
                )
                .map_err(err)?;
            }
            _ => return Err("invalid_profile_action".into()),
        }
        tx.execute(
            "DELETE FROM profile_members WHERE profile_id=?",
            [&scope.id],
        )
        .map_err(err)?;
        for target in &scope.allow {
            tx.execute(
                "INSERT INTO profile_members VALUES(?,?)",
                params![scope.id, target],
            )
            .map_err(err)?;
        }
        crate::audit::change(&tx, self.actor.as_ref(), "profile", action)?;
        tx.commit().map_err(err)?;
        Ok(reply)
    }
    pub(crate) fn profile(&self, slug: &str, token: Option<&[u8]>) -> Result<Scope, String> {
        let (settings, hash): (String, String) = self
            .db
            .lock()
            .query_row(
                "SELECT settings,token_hash FROM profiles WHERE slug=?",
                [slug],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .map_err(|_| "unknown_profile")?;
        if let Some(token) = token
            && !bool::from(sha256_hex(token).as_bytes().ct_eq(hash.as_bytes()))
        {
            return Err("unauthorized".into());
        }
        serde_json::from_str(&settings).map_err(err)
    }
    pub(crate) fn scoped(&self, scope: Scope) -> Self {
        let mut result = self.clone();
        if let Some(mode) = scope.tool_mode.clone() {
            result.config.tool_mode = Some(mode)
        }
        if let Some(n) = scope.max_result_bytes {
            result.config.max_result_bytes = n
        }
        result.scope = Some(scope);
        result
    }
    pub(crate) fn scope_id(&self) -> &str {
        if let Some(actor) = &self.actor {
            return &actor.policy.binding;
        }
        self.scope.as_ref().map_or("", |s| s.id.as_str())
    }
    pub(crate) fn includes(&self, app: &AppRecord, tool: Option<&str>) -> bool {
        self.profile_includes(app, tool)
            && self.actor.as_ref().is_none_or(|a| match tool {
                Some(op) => a.policy.allows("tool", &format!("{}.{op}", app.slug)),
                None => a.policy.potential(&app.slug),
            })
    }
    pub(crate) fn profile_includes(&self, app: &AppRecord, tool: Option<&str>) -> bool {
        if crate::packages::managed(app)
            && self.scope.is_some()
            && self
                .actor
                .as_ref()
                .is_none_or(|a| !a.policy.packages.contains(&app.id))
        {
            return false;
        }
        self.scope.as_ref().is_none_or(|s| {
            app.kind != "builtin"
                && s.allow.iter().any(|m| {
                    if m == "*" || *m == app.slug {
                        return true;
                    }
                    let Some(member) = m.strip_prefix(&format!("{}.", app.slug)) else {
                        return false;
                    };
                    app.kind == "saved-mcp"
                        && tool.is_none_or(|name| name.starts_with(&format!("{member}.")))
                })
        })
    }
    pub(crate) async fn check_profile(
        &self,
        app: &AppRecord,
        name: &str,
        offload: bool,
    ) -> Result<(), String> {
        self.revalidate()?;
        if self
            .pinned_deployment
            .as_ref()
            .is_some_and(|id| app.active_deployment.as_ref() != Some(id))
        {
            return Err("Deployment changed before dispatch. Review the binding again.".into());
        }
        if !self.includes(app, Some(name)) {
            return Err("Forbidden: tool outside profile".into());
        }
        if self.scope.as_ref().is_some_and(|s| s.read_only) {
            let allowed = if app.kind == "saved-mcp" && self.actor.is_none() {
                let path = format!("tools.{}.{name}", app.slug);
                matches!(
                    self.saved_tool(&app.id, &path, false)?,
                    Some(t) if t.kind == "query" && t.annotations["destructiveHint"] != true
                )
            } else {
                let m = self.load_app_manifest_opts(app, offload).await?;
                m.tools.iter().any(|t| {
                    t.name == name && t.kind == "query" && t.annotations["destructiveHint"] != true
                })
            };
            if !allowed {
                return Err("Forbidden: read-only profile".into());
            }
        }
        Ok(())
    }
}
