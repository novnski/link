//! The definition of an app is shared. A credential is selected for one
//! subject and slot, never inferred from the first account linked by the owner.
use crate::{
    db::{AccountLinkRecord, AppRecord, ScheduleRecord},
    engine::LinkEngine,
    gateway::{Connection as Provider, PrivateConnection},
    ids::{sha256_hex, validate_slug},
    runtime::DiscoveredProvider,
};
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};
type Result<T> = std::result::Result<T, String>;
const CONNECT: &str = "AccountRequired: connect an authorized account for this identity";
fn err(_: rusqlite::Error) -> String {
    "Invalid or unavailable account binding".into()
}
fn required<'a>(v: &'a Value, key: &str) -> Result<&'a str> {
    v[key]
        .as_str()
        .filter(|s| !s.is_empty() && s.len() <= 256)
        .ok_or_else(|| format!("Missing {key}"))
}
pub(crate) fn init(c: &Connection) -> rusqlite::Result<()> {
    c.execute_batch("
    CREATE TABLE IF NOT EXISTS account_custody(
        account TEXT PRIMARY KEY REFERENCES accounts(id) ON DELETE CASCADE,kind TEXT NOT NULL,owner TEXT NOT NULL);
    CREATE TABLE IF NOT EXISTS member_accounts(
        subject TEXT NOT NULL REFERENCES workspace_subjects(id),app TEXT NOT NULL REFERENCES apps(id) ON DELETE CASCADE,
        scope TEXT NOT NULL,requirement TEXT NOT NULL,account TEXT REFERENCES accounts(id) ON DELETE SET NULL,
        PRIMARY KEY(subject,app,scope,requirement));
    CREATE TABLE IF NOT EXISTS state_collections(
        subject TEXT NOT NULL REFERENCES workspace_subjects(id), app TEXT NOT NULL REFERENCES apps(id) ON DELETE CASCADE,
        collection TEXT NOT NULL, PRIMARY KEY(subject,app));
    CREATE TABLE IF NOT EXISTS service_schedules(
        schedule TEXT PRIMARY KEY REFERENCES schedules(id) ON DELETE CASCADE,device TEXT NOT NULL,deployment TEXT NOT NULL);
    CREATE TABLE IF NOT EXISTS workspace_cache(
        app_id TEXT NOT NULL,key TEXT NOT NULL,value_json TEXT NOT NULL,expires_at INTEGER,PRIMARY KEY(app_id,key));
    CREATE TRIGGER IF NOT EXISTS scoped_cache_cleanup AFTER DELETE ON apps BEGIN
        DELETE FROM workspace_cache WHERE substr(app_id,1,length(old.id)+1)=old.id||'.';
    END;
    CREATE TRIGGER IF NOT EXISTS changed_account_credential AFTER UPDATE OF encrypted_credentials ON accounts BEGIN
        UPDATE policy_versions SET revision=revision+1 WHERE device IN
            (SELECT id FROM workspace_devices WHERE subject IN (SELECT subject FROM member_accounts WHERE account=new.id));
    END;
    CREATE TRIGGER IF NOT EXISTS changed_member_account AFTER UPDATE OF account ON member_accounts BEGIN
        UPDATE policy_versions SET revision=revision+1 WHERE device IN (SELECT id FROM workspace_devices WHERE subject=new.subject);
    END;
    CREATE TRIGGER IF NOT EXISTS added_member_account AFTER INSERT ON member_accounts BEGIN
        UPDATE policy_versions SET revision=revision+1 WHERE device IN (SELECT id FROM workspace_devices WHERE subject=new.subject);
    END;")
}

fn alias(id: &str) -> String {
    format!("account-{}", &sha256_hex(id.as_bytes())[..12])
}

impl LinkEngine {
    pub(crate) fn resolved_links(&self, app: &str) -> Result<Vec<AccountLinkRecord>> {
        let Some(a) = &self.actor else {
            return self.db.list_account_links(app).map_err(|e| e.to_string());
        };
        self.revalidate()?;
        let db = self.db.lock();
        let mut q=db.prepare("SELECT l.scope,l.requirement,l.account,c.owner,c.kind FROM member_accounts l
            LEFT JOIN account_custody c ON c.account=l.account WHERE l.subject=? AND l.app=? ORDER BY l.scope,l.requirement").map_err(err)?;
        let mut rows = q.query(params![a.subject, app]).map_err(err)?;
        let mut links = vec![];
        while let Some(row) = rows.next().map_err(err)? {
            let account_id: String = row.get(2).map_err(|_| CONNECT)?;
            let owner: String = row.get(3).map_err(|_| CONNECT)?;
            let kind: String = row.get(4).map_err(|_| CONNECT)?;
            if !a.policy.allows("account", &account_id)
                || kind != "shared" && owner != a.subject
                || (kind == "service" && a.role != "service")
            {
                return Err(CONNECT.into());
            }
            links.push(AccountLinkRecord {
                app_id: app.into(),
                account_id,
                scope: row.get(0).map_err(err)?,
                requirement: row.get(1).map_err(err)?,
                created_at: String::new(),
            });
        }
        Ok(links)
    }

    pub(crate) fn aliases(&self, app: &str) -> Vec<String> {
        self.resolved_links(app)
            .unwrap_or_default()
            .iter()
            .map(|l| alias(&l.account_id))
            .collect()
    }

    pub(crate) fn state_id(&self, app: &str) -> Result<String> {
        let Some(a) = &self.actor else {
            return Ok(app.into());
        };
        let shared: Option<String> = self
            .db
            .lock()
            .query_row(
                "SELECT collection FROM state_collections WHERE subject=? AND app=?",
                params![a.subject, app],
                |r| r.get(0),
            )
            .optional()
            .map_err(err)?;
        let key = match shared {
            Some(v) => format!("collection:{v}"),
            None => format!(
                "user:{}:{}",
                a.subject,
                self.resolved_links(app)?
                    .iter()
                    .map(|l| l.account_id.clone())
                    .collect::<Vec<_>>()
                    .join(",")
            ),
        };
        Ok(format!("{}.{}", app, sha256_hex(key.as_bytes())))
    }

    /// A saved HTTP server can have a per-member credential. The owner
    /// connection's static auth is never merged into the member's request.
    pub(crate) fn member_connection(&self, c: &Provider) -> Result<Option<PrivateConnection>> {
        let Some(a) = &self.actor else {
            return Ok(None);
        };
        let app = self
            .db
            .get_app(&c.integration)
            .map_err(|_| CONNECT)?
            .ok_or(CONNECT)?;
        let binds = self.resolved_links(&app.id)?;
        if binds.is_empty() && a.policy.allows("account", &format!("saved/{}", c.address)) {
            return Ok(None);
        }
        let mut private = self.secret_for(c)?;
        if c.transport == "stdio"
            || private.config["queryParams"]
                .as_object()
                .is_some_and(|v| !v.is_empty())
        {
            return Err(CONNECT.into());
        }
        let url = required(&private.config, "endpoint")?;
        if url::Url::parse(url).map_err(|_| CONNECT)?.query().is_some() {
            return Err(CONNECT.into());
        }
        if binds.is_empty() {
            if !private.values.is_empty()
                || private.grant.is_some()
                || private.config["headers"]
                    .as_object()
                    .is_some_and(|v| !v.is_empty())
                || c.method.is_some()
            {
                return Err(CONNECT.into());
            }
        } else {
            if binds.len() != 1 || binds[0].requirement != "remote" {
                return Err(CONNECT.into());
            }
            let mut secrets = crate::crypto::SecretHandleRegistry::new();
            let headers = self.connector_auth_headers(&app.id, url, &mut secrets)?;
            if headers.is_empty() {
                return Err(CONNECT.into());
            }
            private.config["headers"] = json!(headers);
            private.config["authenticationTemplate"] = json!([{"slug":c.template,"kind":"none"}]);
            private.values.clear();
            private.grant = None;
            private.helper = None;
        }
        Ok(Some(private))
    }

    pub(crate) fn service_for(&self, s: &ScheduleRecord) -> Result<Self> {
        let (actor, deployment) = {
            let db = self.db.lock();
            let info: Option<(String, String)> = db
                .query_row(
                    "SELECT device,deployment FROM service_schedules WHERE schedule=?",
                    [&s.id],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()
                .map_err(err)?;
            let Some((device, version)) = info else {
                if crate::workspace::active(&db).map_err(err)? {
                    return Err("Schedule paused: bind a service identity first".into());
                }
                return Ok(self.clone());
            };
            let credential:String=db.query_row("SELECT d.credential FROM workspace_devices d JOIN apps a ON a.id=?1 WHERE d.id=?2 AND a.active_deployment=?3",params![s.app_id,device,version],|r|r.get(0)).map_err(|_|"Schedule paused: verify service and deployment")?;
            (crate::workspace::actor(&db, &credential)?, version)
        };
        let mut e = self.acting(actor)?;
        e.pinned_deployment = Some(deployment);
        let app = self
            .db
            .get_app(&s.app_id)
            .map_err(|_| CONNECT)?
            .ok_or(CONNECT)?;
        if !e
            .actor
            .as_ref()
            .is_some_and(|v| v.role == "service" && v.policy.allows("app", &app.slug))
            || !e.profile_includes(&app, None)
            || e.scope.as_ref().is_some_and(|s| s.read_only)
        {
            return Err("Schedule paused: check the service grant".into());
        }
        Ok(e)
    }

    pub async fn binding_control(&self, input: Value) -> Result<Value> {
        if self.scope.is_some() || self.actor.is_some() {
            return Err("Owner access required".into());
        }
        let action = required(&input, "action")?;
        self.record("binding.manage", "attempted", None, None, None)?;
        if matches!(action, "grant-operation" | "revoke-operation") {
            return self.operation_grant(&input);
        }
        if action == "rotate" {
            let id = required(&input, "account")?;
            let fields = input["fields"]
                .as_object()
                .filter(|o| !o.is_empty())
                .ok_or("Missing credential fields")?;
            let sealed = self
                .vault
                .encrypt(
                    id,
                    &serde_json::to_vec(fields).map_err(|_| "Invalid credential")?,
                )
                .map_err(|_| "Cannot seal credential")?;
            let mut db = self.db.lock();
            let tx = db.transaction().map_err(err)?;
            if tx.execute("UPDATE accounts SET encrypted_credentials=?,updated_at=? WHERE id=? AND id IN (SELECT account FROM account_custody)",
                params![sealed,chrono::Utc::now().to_rfc3339(),id]).map_err(err)?!=1{return Err("Unknown binding".into())}
            crate::audit::change(&tx, None, "binding", "rotate")?;
            tx.commit().map_err(err)?;
            return Ok(json!({"rotated":alias(id)}));
        }
        let app = self
            .db
            .get_app(required(&input, "app")?)
            .map_err(|_| "Cannot read app")?
            .ok_or("Unknown app")?;
        if matches!(action, "schedule" | "run") {
            let name = required(&input, "schedule")?;
            let s = self
                .db
                .list_schedules(Some(&app.id))
                .map_err(|_| "Unknown schedule")?
                .into_iter()
                .find(|s| s.name == name)
                .ok_or("Unknown schedule")?;
            if action == "schedule" {
                let device = required(&input, "device")?;
                let mut db = self.db.lock();
                let tx = db.transaction().map_err(err)?;
                let key: String = tx
                    .query_row(
                        "SELECT credential FROM workspace_devices WHERE id=?",
                        [device],
                        |r| r.get(0),
                    )
                    .map_err(err)?;
                let actor = crate::workspace::actor(&tx, &key)?;
                if actor.role != "service" || !actor.policy.allows("app", &app.slug) {
                    return Err("Explicit service grant required".into());
                }
                tx.execute(
                    "INSERT OR REPLACE INTO service_schedules VALUES(?,?,?)",
                    params![s.id, device, app.active_deployment],
                )
                .map_err(err)?;
                tx.execute("UPDATE schedules SET enabled=1 WHERE id=?", [&s.id])
                    .map_err(err)?;
                crate::audit::change(&tx, None, "binding", "schedule")?;
                tx.commit().map_err(err)?;
                return Ok(json!({"subject":actor.subject,"schedule":name}));
            }
            let runner = self.service_for(&s)?;
            let actor = runner
                .actor
                .as_ref()
                .ok_or("Choose a service identity first")?;
            let result = runner.execute_schedule(&s).await;
            if result.is_err() {
                self.db
                    .set_schedule_enabled(&s.id, false)
                    .map_err(|_| "Cannot pause")?
            }
            result?;
            return Ok(
                json!({"subject":actor.subject,"schedule":name,"accounts":runner.aliases(&app.id)}),
            );
        }
        self.change_binding(action, &app, &input)
    }

    fn change_binding(&self, action: &str, app: &AppRecord, input: &Value) -> Result<Value> {
        let member = required(input, "subject")?;
        let mut c = self.db.lock();
        let tx = c.transaction().map_err(err)?;
        let role: String = tx
            .query_row(
                "SELECT role FROM workspace_subjects WHERE id=? AND disabled=0 AND role<>'owner'",
                [member],
                |r| r.get(0),
            )
            .map_err(err)?;
        if action == "collection" {
            let collection = required(input, "collection")?;
            if !validate_slug(collection) {
                return Err("Invalid collection".into());
            }
            if collection == "private" {
                tx.execute(
                    "DELETE FROM state_collections WHERE subject=? AND app=?",
                    params![member, app.id],
                )
                .map_err(err)?;
            } else {
                tx.execute(
                    "INSERT OR REPLACE INTO state_collections VALUES(?,?,?)",
                    params![member, app.id, collection],
                )
                .map_err(err)?;
            }
            tx.execute("UPDATE policy_versions SET revision=revision+1 WHERE device IN(SELECT id FROM workspace_devices WHERE subject=?)",[member]).map_err(err)?;
            crate::audit::change(&tx, None, "binding", "collection")?;
            tx.commit().map_err(err)?;
            return Ok(json!({"collection":collection}));
        }
        let slot = required(input, "requirement")?;
        let scope = input["scope"].as_str().unwrap_or("user");
        if !matches!(scope, "user" | "app") {
            return Err("Unknown scope".into());
        }
        if action == "unset" {
            if tx.execute("UPDATE member_accounts SET account=NULL WHERE subject=? AND app=? AND scope=? AND requirement=?",params![member,app.id,scope,slot]).map_err(err)?!=1{return Err("Missing binding".into())}
            crate::audit::change(&tx, None, "binding", "unset")?;
            tx.commit().map_err(err)?;
            return Ok(json!({"unlinked":true}));
        }
        if action != "set" {
            return Err("Unknown binding action".into());
        }
        let id = required(input, "account")?;
        let kind = required(input, "kind")?;
        if !matches!(kind, "shared" | "personal" | "service")
            || kind != "shared" && (kind == "service") != (role == "service")
        {
            return Err("Account ownership does not match subject".into());
        }
        let account_owner = if kind == "shared" { "local" } else { member };
        let current: Option<(String, String)> = tx
            .query_row(
                "SELECT kind,owner FROM account_custody WHERE account=?",
                [id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
            .map_err(err)?;
        if current.is_some_and(|(k, o)| k != kind || o != account_owner) {
            return Err("Account already belongs to another identity".into());
        }
        if kind != "shared"
            && tx
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM app_account_links WHERE account_id=?)",
                    [id],
                    |r| r.get::<_, bool>(0),
                )
                .map_err(err)?
        {
            return Err("Create a dedicated personal account".into());
        }
        let provider: String = tx
            .query_row("SELECT provider_id FROM accounts WHERE id=?", [id], |r| {
                r.get(0)
            })
            .map_err(err)?;
        if app.kind == "script" {
            let reqs: Vec<DiscoveredProvider> =
                serde_json::from_str(&app.requirements_json).map_err(|_| "Invalid app")?;
            if !reqs
                .iter()
                .any(|r| r.scope == scope && r.requirement == slot && r.provider_id == provider)
            {
                return Err("Account does not match this deployment".into());
            }
        } else if slot != "remote" || scope != "user" {
            return Err("Use the remote slot for connectors".into());
        }
        tx.execute(
            "INSERT OR IGNORE INTO account_custody VALUES(?,?,?)",
            params![id, kind, account_owner],
        )
        .map_err(err)?;
        tx.execute("INSERT INTO member_accounts VALUES(?,?,?,?,?) ON CONFLICT(subject,app,scope,requirement) DO UPDATE SET account=excluded.account",
            params![member,app.id,scope,slot,id]).map_err(err)?;
        crate::audit::change(&tx, None, "binding", "set")?;
        tx.commit().map_err(err)?;
        Ok(json!({"subject":member,"alias":alias(id),"kind":kind,"requirement":slot}))
    }
}
