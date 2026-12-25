//! Compose a profile ceiling with device restrictions and explicit group grants.
//! Keep a request-local snapshot for discovery. A generation change invalidates
//! outstanding work even if exactly the same permission is subsequently restored.
use crate::{db::AppRecord, engine::LinkEngine, runtime::DiscoveredTool, workspace::Actor};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
type Result<T> = std::result::Result<T, String>;
fn err(_: rusqlite::Error) -> String {
    "Cannot access policy store".into()
}

pub(crate) fn init(c: &Connection) -> rusqlite::Result<()> {
    c.execute_batch("
    CREATE TABLE IF NOT EXISTS workspace_rules(
        principal TEXT NOT NULL,kind TEXT NOT NULL,target TEXT NOT NULL,effect TEXT NOT NULL CHECK(effect IN ('allow','deny')),
        PRIMARY KEY(principal,kind,target));
    CREATE TABLE IF NOT EXISTS team_reviews(
        principal TEXT NOT NULL,kind TEXT NOT NULL,target TEXT NOT NULL,
        PRIMARY KEY(principal,kind,target),FOREIGN KEY(principal,kind,target)
        REFERENCES workspace_rules(principal,kind,target) ON DELETE CASCADE);
    CREATE TABLE IF NOT EXISTS policy_versions(
        device TEXT PRIMARY KEY REFERENCES workspace_devices(id) ON DELETE CASCADE,
        revision INTEGER NOT NULL DEFAULT 0);
    INSERT OR IGNORE INTO policy_versions(device) SELECT id FROM workspace_devices;
    CREATE TRIGGER IF NOT EXISTS new_device_version AFTER INSERT ON workspace_devices BEGIN
        INSERT INTO policy_versions(device) VALUES(new.id);
    END;
    CREATE TRIGGER IF NOT EXISTS new_membership AFTER INSERT ON workspace_membership BEGIN
        UPDATE policy_versions SET revision=revision+1 WHERE device IN (SELECT id FROM workspace_devices WHERE subject=new.subject);
    END;
    CREATE TRIGGER IF NOT EXISTS lost_membership AFTER DELETE ON workspace_membership BEGIN
        UPDATE policy_versions SET revision=revision+1 WHERE device IN (SELECT id FROM workspace_devices WHERE subject=old.subject);
    END;
    CREATE TRIGGER IF NOT EXISTS changed_profile AFTER UPDATE OF settings ON profiles WHEN old.settings<>new.settings BEGIN
        UPDATE policy_versions SET revision=revision+1 WHERE device IN (SELECT id FROM workspace_devices WHERE profile=new.id);
    END;")
}

#[derive(Clone, Debug, Serialize)]
pub(crate) struct Rule {
    principal: String,
    kind: String,
    target: String,
    effect: String,
}

#[derive(clap::Args, Serialize, Deserialize, Debug)]
#[serde(deny_unknown_fields)]
pub struct Command {
    #[arg(value_parser=["set","remove","list","preview"])]
    action: String,
    /// member:NAME, group:NAME, device:ID, or a device ID for preview
    principal: Option<String>,
    #[arg(value_parser=["app","connection","tool","skill","source","account","admin","event","event-field"])]
    kind: Option<String>,
    target: Option<String>,
    #[arg(long,value_parser=["allow","deny"])]
    effect: Option<String>,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct Policy {
    pub(crate) packages: std::collections::BTreeSet<String>,
    pub binding: String,
    rules: Vec<Rule>,
}

pub(crate) fn rules(c: &Connection, user: Option<&Actor>) -> Result<Vec<Rule>> {
    let sql = "SELECT principal,kind,target,CASE WHEN effect='allow' AND EXISTS(
        SELECT 1 FROM team_reviews r WHERE r.principal=w.principal AND r.kind=w.kind AND r.target=w.target
      ) THEN 'ask' ELSE effect END FROM workspace_rules w
      WHERE ?1 IS NULL OR principal='member:'||?1 OR principal='device:'||?2
      OR principal IN (SELECT 'group:'||team FROM workspace_membership WHERE subject=?1)
      ORDER BY principal,kind,target";
    c.prepare(sql)
        .map_err(err)?
        .query_map(
            params![user.map(|a| &a.subject), user.map(|a| &a.device_id)],
            |r| {
                Ok(Rule {
                    principal: r.get(0)?,
                    kind: r.get(1)?,
                    target: r.get(2)?,
                    effect: r.get(3)?,
                })
            },
        )
        .map_err(err)?
        .collect::<rusqlite::Result<_>>()
        .map_err(err)
}
fn binding(c: &Connection, credential: &str) -> Result<String> {
    c.query_row(
        "SELECT d.credential||':'||p.revision FROM workspace_devices d
        JOIN policy_versions p ON p.device=d.id JOIN workspace_subjects s ON s.id=d.subject
        WHERE d.credential=? AND d.expires>unixepoch() AND d.revoked=0 AND s.disabled=0
          AND NOT EXISTS(SELECT 1 FROM directory_members m WHERE m.subject=d.subject
            AND (m.valid_until<=unixepoch() OR m.profile!=d.profile))",
        [credential],
        |r| r.get(0),
    )
    .map_err(|_| "Device is no longer active".into())
}

impl Policy {
    pub fn load(c: &Connection, a: &Actor) -> Result<Self> {
        let mut view = Self {
            packages: Default::default(),
            binding: binding(c, &a.credential_id)?,
            rules: rules(c, Some(a))?,
        };
        view.packages = crate::packages::installed(c, a, &view).map_err(err)?;
        Ok(view)
    }
    fn matches(r: &Rule, kind: &str, target: &str) -> bool {
        if r.kind == kind && r.target == target {
            return true;
        }
        match (r.kind.as_str(), kind) {
            ("app", "tool") | ("connection", "tool") => target
                .strip_prefix(&r.target)
                .is_some_and(|rest| rest.starts_with('.')),
            ("source", "skill") => target
                .strip_prefix(&r.target)
                .is_some_and(|rest| rest.starts_with('/')),
            _ => false,
        }
    }
    fn decision(&self, kind: &str, target: &str) -> (bool, &'static str) {
        let mut allow = false;
        for r in &self.rules {
            if !Self::matches(r, kind, target) {
                continue;
            }
            if r.effect == "deny" {
                return (false, "explicit deny");
            }
            allow = true;
        }
        if allow {
            (true, "explicit grant")
        } else {
            (false, "no grant")
        }
    }
    pub fn allows(&self, kind: &str, target: &str) -> bool {
        self.decision(kind, target).0
    }
    /// Like `allows`, this takes a namespace-relative policy target, not an MCP path.
    pub(crate) fn requires_review(&self, target: &str) -> bool {
        self.rules
            .iter()
            .any(|r| r.effect == "ask" && Self::matches(r, "tool", target))
    }
    pub(crate) fn member(c: &Connection, subject: &str) -> Result<Self> {
        let mut view = Self::default();
        let mut q=c.prepare("SELECT principal,kind,target,CASE WHEN effect='allow' AND EXISTS(
            SELECT 1 FROM team_reviews r WHERE r.principal=w.principal AND r.kind=w.kind AND r.target=w.target)
            THEN 'ask' ELSE effect END FROM workspace_rules w WHERE principal='member:'||?1 OR principal IN
            (SELECT 'group:'||team FROM workspace_membership WHERE subject=?1)").map_err(err)?;
        view.rules = q
            .query_map([subject], |r| {
                Ok(Rule {
                    principal: r.get(0)?,
                    kind: r.get(1)?,
                    target: r.get(2)?,
                    effect: r.get(3)?,
                })
            })
            .map_err(err)?
            .collect::<rusqlite::Result<_>>()
            .map_err(err)?;
        Ok(view)
    }
    pub fn potential(&self, app: &str) -> bool {
        self.rules.iter().any(|r| {
            r.effect != "deny"
                && match r.kind.as_str() {
                    "app" => r.target == app,
                    "connection" | "tool" => r
                        .target
                        .strip_prefix(app)
                        .is_some_and(|rest| rest.starts_with('.')),
                    _ => false,
                }
        })
    }
    pub fn skill_source(&self, source: &str) -> bool {
        self.rules.iter().any(|r| {
            r.effect == "allow"
                && (r.kind == "source" && r.target == source
                    || r.kind == "skill"
                        && r.target
                            .strip_prefix(source)
                            .is_some_and(|v| v.starts_with('/')))
        })
    }
}

impl LinkEngine {
    pub(crate) fn revalidate(&self) -> Result<()> {
        if let Some(a) = &self.actor
            && binding(&self.db.lock(), &a.credential_id)? != a.policy.binding
        {
            return Err("Access changed. Start a new request.".into());
        }
        Ok(())
    }

    pub(crate) fn permitted_tool(&self, app: &AppRecord, t: &DiscoveredTool) -> bool {
        self.includes(app, Some(&t.name))
            && (!self.scope.as_ref().is_some_and(|p| p.read_only)
                || t.kind == "query" && t.annotations["destructiveHint"] != true)
    }

    pub(crate) fn app_skills(&self, app: &AppRecord) -> bool {
        self.profile_includes(app, None)
            && self
                .actor
                .as_ref()
                .is_none_or(|a| a.policy.skill_source(&format!("app/{}", app.slug)))
    }
    pub(crate) fn skill_allowed(&self, slug: &str, name: &str) -> bool {
        if let Some(list) = self.scope.as_ref().and_then(|s| s.allow_skills.as_ref())
            && !list
                .iter()
                .any(|v| v == "*" || v == &format!("app/{slug}/{name}"))
        {
            return false;
        }
        self.actor
            .as_ref()
            .is_none_or(|a| a.policy.allows("skill", &format!("app/{slug}/{name}")))
    }

    pub async fn policy_control(&self, command: Command) -> Result<Value> {
        if self.actor.is_some() || self.scope.is_some() {
            return Err("Forbidden".into());
        }
        if command.action == "list" {
            return Ok(json!({"rules":rules(&self.db.lock(),None)?}));
        }
        let principal = command.principal.as_deref().ok_or("Missing principal")?;
        let kind = command.kind.as_deref().ok_or("Missing type")?;
        let target = command
            .target
            .as_deref()
            .filter(|s| !s.is_empty() && s.len() <= 512 && !s.contains(['*', '\n', '\r']))
            .ok_or("Invalid target")?;
        if !matches!(
            kind,
            "app"
                | "connection"
                | "tool"
                | "skill"
                | "source"
                | "account"
                | "admin"
                | "event"
                | "event-field"
        ) {
            return Err("Invalid rule kind".into());
        }
        if command.action == "preview" {
            return self.preview(principal, kind, target).await;
        }
        let (category, id) = principal
            .split_once(':')
            .ok_or("Use member:, group: or device:")?;
        let sql = match category {
            "member" => "SELECT 1 FROM workspace_subjects WHERE id=?",
            "group" => "SELECT 1 FROM workspace_groups WHERE name=?",
            "device" => "SELECT 1 FROM workspace_devices WHERE id=?",
            _ => return Err("Unknown principal type".into()),
        };
        if matches!(kind, "event" | "event-field") && !crate::events::valid_target(kind, target)
            || kind == "app" && !crate::ids::validate_slug(target)
            || kind == "connection" && target.split('.').count() != 3
            || kind == "source"
                && target != "standalone"
                && !crate::mcp::upstream::source_name(target)
                && !target
                    .strip_prefix("app/")
                    .is_some_and(crate::ids::validate_slug)
            || kind == "admin" && !matches!(target, "publish" | "review" | "connections" | "audit")
        {
            return Err("Invalid policy target".into());
        }
        let mut c = self.db.lock();
        let tx = c.transaction().map_err(err)?;
        if !tx.prepare(sql).map_err(err)?.exists([id]).map_err(err)? {
            return Err("Unknown principal".into());
        }
        let changed = match command.action.as_str() {
            "set" => {
                let effect = command.effect.as_deref().ok_or("Expected an effect")?;
                if !matches!(effect, "allow" | "deny") || category == "device" && effect != "deny" {
                    return Err("Devices may only narrow permissions".into());
                }
                tx.execute("INSERT INTO workspace_rules(principal,kind,target,effect) VALUES(?,?,?,?)
                    ON CONFLICT(principal,kind,target) DO UPDATE SET effect=excluded.effect WHERE effect<>excluded.effect",params![principal,kind,target,effect]).map_err(err)?
            }
            "remove" => tx
                .execute(
                    "DELETE FROM workspace_rules WHERE principal=? AND kind=? AND target=?",
                    params![principal, kind, target],
                )
                .map_err(err)?,
            _ => return Err("Unknown policy operation".into()),
        };
        let reviewed = tx
            .execute(
                "DELETE FROM team_reviews WHERE principal=? AND kind=? AND target=?",
                params![principal, kind, target],
            )
            .map_err(err)?;
        let changed = changed + reviewed;
        if changed > 0 {
            tx.execute(
                "UPDATE policy_versions SET revision=revision+1 WHERE device IN (
                SELECT id FROM workspace_devices WHERE 'member:'||subject=?1 OR 'device:'||id=?1
                OR subject IN (SELECT subject FROM workspace_membership WHERE 'group:'||team=?1))",
                [principal],
            )
            .map_err(err)?;
        }
        if changed > 0 && kind == "account" && category != "device" {
            crate::library::forget_ungranted(&tx, (category == "member").then_some(id))?;
        }
        crate::audit::change(&tx, None, "policy", &command.action)?;
        tx.commit().map_err(err)?;
        Ok(json!({"changed":changed>0}))
    }

    async fn preview(&self, device: &str, kind: &str, target: &str) -> Result<Value> {
        let a = {
            let c = self.db.lock();
            let key: String = c
                .query_row(
                    "SELECT credential FROM workspace_devices WHERE id=?",
                    [device],
                    |r| r.get(0),
                )
                .map_err(|_| "Unknown device")?;
            crate::workspace::actor(&c, &key)?
        };
        let e = self.acting(a.clone())?;
        let (mut allowed, mut reason) = a.policy.decision(kind, target);
        let mut review = false;
        if kind == "tool" {
            let (slug, name) = target.split_once('.').ok_or("Expected app.operation")?;
            let app = self
                .db
                .get_app(slug)
                .map_err(|_| "Database unavailable")?
                .ok_or("Unknown app")?;
            let tool = if app.kind == "saved-mcp" && self.actor.is_none() {
                self.saved_tool(&app.id, &format!("tools.{target}"), false)?
                    .ok_or("Unknown operation")?
            } else {
                let m = self.load_app_manifest(&app).await?;
                m.tools
                    .into_iter()
                    .find(|t| t.name == name)
                    .ok_or("Unknown operation")?
            };
            let t = &tool;
            if !e.profile_includes(&app, Some(name)) {
                allowed = false;
                reason = "outside profile";
            } else if allowed && !e.permitted_tool(&app, t) {
                allowed = false;
                reason = "read-only or blocked";
            }
            review = t.has_approval;
            if app.kind == "saved-mcp" {
                let action: Option<String> = self
                    .db
                    .lock()
                    .query_row(
                        "SELECT policy FROM effective_gateway_tools WHERE path=?",
                        [format!("tools.{target}")],
                        |r| r.get(0),
                    )
                    .optional()
                    .map_err(err)?;
                if action.as_deref() == Some("block") {
                    allowed = false;
                    reason = "provider block"
                }
                review = action.as_deref() != Some("approve") || a.policy.requires_review(target);
            }
        }
        Ok(
            json!({"allowed":allowed,"reason":reason,"review":allowed&&review,"profile":a.profile,"subject":a.subject,
        "matching":a.policy.rules.iter().filter(|r|Policy::matches(r,kind,target)).collect::<Vec<_>>()}),
        )
    }
}
