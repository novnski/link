//! Private, immutable Link app releases. Publication is reviewed independently.
//! Each installation selects one revision under the member's current policy.
mod cli;
pub(crate) mod operation;
use crate::{
    db::{AppRecord, SourceFile},
    engine::LinkEngine,
    ids::{self, sha256_hex, validate_slug},
    runtime::{AppManifest, evaluate_app_source},
    skill_registry as registry,
    workspace::Actor,
};
use axum::{
    Json,
    extract::{Extension, State},
    http::StatusCode,
    response::{IntoResponse, Response},
};
pub use cli::{Command, GitImport};
pub(crate) use cli::{import_git, run};
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

type Result<T> = std::result::Result<T, String>;
const UNAVAILABLE: &str = "Package unavailable";
fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}
fn field<'a>(v: &'a Value, k: &str) -> Result<&'a str> {
    v[k].as_str()
        .filter(|s| !s.is_empty() && s.len() <= 256)
        .ok_or_else(|| format!("Missing {k}"))
}
fn hash(v: &Value) -> String {
    sha256_hex(v.to_string().as_bytes())
}

pub(crate) fn init(c: &Connection) -> rusqlite::Result<()> {
    c.execute_batch("CREATE TABLE IF NOT EXISTS operation_drafts(
        revision TEXT PRIMARY KEY,author TEXT NOT NULL,name TEXT NOT NULL,verified INTEGER NOT NULL,created INTEGER NOT NULL);
    CREATE TABLE IF NOT EXISTS operation_grants(
        revision TEXT NOT NULL,device TEXT NOT NULL,caller TEXT NOT NULL,service TEXT NOT NULL,expires INTEGER NOT NULL,
        PRIMARY KEY(revision,device));
    CREATE TABLE IF NOT EXISTS package_versions(
        revision TEXT PRIMARY KEY,name TEXT NOT NULL,app TEXT UNIQUE NOT NULL REFERENCES apps(id),bundle TEXT NOT NULL,created TEXT NOT NULL);
    CREATE TABLE IF NOT EXISTS packages(
        name TEXT PRIMARY KEY,owner TEXT NOT NULL,current TEXT REFERENCES package_versions(revision),withdrawn INTEGER NOT NULL DEFAULT 0);
    CREATE TABLE IF NOT EXISTS package_history(subject TEXT NOT NULL,name TEXT NOT NULL,revision TEXT NOT NULL,PRIMARY KEY(subject,name,revision));
    CREATE TABLE IF NOT EXISTS package_installs(
        name TEXT NOT NULL REFERENCES packages(name),subject TEXT NOT NULL REFERENCES workspace_subjects(id),
        revision TEXT NOT NULL REFERENCES package_versions(revision),pinned INTEGER NOT NULL,PRIMARY KEY(name,subject));
    CREATE TRIGGER IF NOT EXISTS package_visibility_changed AFTER UPDATE ON packages BEGIN
      UPDATE policy_versions SET revision=revision+1 WHERE device IN
        (SELECT id FROM workspace_devices WHERE subject IN (SELECT subject FROM package_installs WHERE name=new.name));
    END;")
}
fn audience(bundle: &Value, actor: &Actor) -> bool {
    bundle["manifest"]["audience"]
        .as_array()
        .is_some_and(|groups| groups.iter().any(|g| actor.groups.iter().any(|s| g == s)))
}
pub(crate) fn installed(
    c: &Connection,
    actor: &Actor,
    rights: &crate::policy::Policy,
) -> rusqlite::Result<BTreeSet<String>> {
    // Read only authorization metadata when resolving a device. Never copy
    // package source or account values into the request policy.
    let mut stmt = c.prepare(
        "SELECT v.app,v.revision,a.slug,
        json_extract(v.bundle,'$.manifest.audience'),json_extract(h.bundle,'$.manifest.audience'),
        json_extract(v.bundle,'$.manifest.dependencies'),json_type(v.bundle,'$.manifest.operation') IS 'object' FROM package_installs i
        JOIN packages p ON i.name=p.name JOIN package_versions v ON v.revision=i.revision
        JOIN package_versions h ON h.revision=p.current JOIN apps a ON a.id=v.app
        WHERE i.subject=? AND p.withdrawn=0",
    )?;
    let mut rows = stmt.query([&actor.subject])?;
    let mut candidates = vec![];
    while let Some(row) = rows.next()? {
        let groups = |n: usize| {
            row.get::<_, String>(n)
                .ok()
                .and_then(|s| serde_json::from_str::<Vec<String>>(&s).ok())
                .is_some_and(|names| names.iter().any(|v| actor.groups.contains(v)))
        };
        let slug: String = row.get(2)?;
        let allowed = if row.get::<_, bool>(6)? {
            rights.allows("tool", &format!("{slug}.run"))
        } else {
            rights.allows("app", &slug)
        };
        if !groups(3) || !groups(4) || !allowed {
            continue;
        }
        let dependencies =
            serde_json::from_str::<BTreeMap<String, String>>(&row.get::<_, String>(5)?)
                .map_err(|_| rusqlite::Error::InvalidQuery)?;
        candidates.push((
            row.get::<_, String>(0)?,
            row.get::<_, String>(1)?,
            dependencies,
        ));
    }
    let mut visible = BTreeSet::new();
    let mut ids = BTreeSet::new();
    // Resolve exact pins from leaves upward, excluding cycles and any broken chain.
    loop {
        let before = visible.len();
        for (app, revision, deps) in &candidates {
            if deps.values().all(|dep| visible.contains(dep)) {
                visible.insert(revision.clone());
                ids.insert(app.clone());
            }
        }
        if before == visible.len() {
            break;
        }
    }
    Ok(ids)
}
pub(crate) fn managed(app: &AppRecord) -> bool {
    app.kind == "script" && app.config_json.contains("\"linkPackage\"")
}
pub(crate) fn enforce_immutable(app: &AppRecord) -> Result<()> {
    if managed(app) {
        return Err("Use a reviewed package update or withdrawal".into());
    }
    Ok(())
}
pub(crate) fn destinations(app: &AppRecord) -> Option<BTreeSet<String>> {
    if !managed(app) {
        return None;
    }
    let config = serde_json::from_str::<Value>(&app.config_json).unwrap_or_default();
    Some(serde_json::from_value(config["destinations"].clone()).unwrap_or_default())
}

fn validate_files(files: &[SourceFile]) -> Result<()> {
    if files.is_empty()
        || files.len() > 128
        || !files.iter().any(|f| {
            matches!(
                f.path.as_str(),
                "index.ts" | "index.js" | "src/index.ts" | "src/index.js"
            )
        })
    {
        return Err("Expected a portable script app with an index file".into());
    }
    let mut paths = BTreeSet::new();
    let mut size = 0;
    for f in files {
        registry::checked_path(&f.path)?;
        size += f.content.len();
        if size > 512 * 1024
            || !paths.insert(f.path.to_lowercase())
            || !f.path.ends_with(".ts") && !f.path.ends_with(".js")
        {
            return Err("Only bounded, unambiguous JS and TS source files may be packaged".into());
        }
        let s = f.content.to_lowercase();
        if [
            "-----begin ",
            "authorization: bearer ",
            "gateway.token",
            "keys.json",
            "/users/",
            "/home/",
            "/private/",
            "/tmp/",
            "c:\\users\\",
            "file://",
            "?token=",
            "api_key=",
            "ghp_",
            "sk-live-",
            "process.env.",
            "access_token=",
        ]
        .iter()
        .any(|bad| s.contains(bad))
        {
            return Err("Check source for local paths or embedded credentials".into());
        }
    }
    Ok(())
}
fn build(
    name: &str,
    owner: &str,
    groups: &[String],
    dependencies: &BTreeMap<String, String>,
    files: &[SourceFile],
) -> Result<(Value, AppManifest)> {
    if name.len() > 40
        || !validate_slug(name)
        || !validate_slug(owner)
        || groups.is_empty()
        || groups.len() > 64
        || groups.iter().any(|s| !validate_slug(s))
        || dependencies.len() > 32
        || dependencies.iter().any(|(key, d)| {
            !validate_slug(key)
                || key == name
                || d.len() != 64
                || !d.bytes().all(|b| b.is_ascii_hexdigit())
        })
    {
        return Err("Invalid package declaration".into());
    }
    validate_files(files)?;
    let manifest = evaluate_app_source(files, 8 * 1024 * 1024)?;
    if !manifest.schedules.is_empty() {
        return Err("Configure schedules separately after installation".into());
    }
    let mut slots = vec![];
    let mut hosts = BTreeSet::new();
    for p in &manifest.providers {
        if p.scope != "user"
            || p.many
            || p.hosts.is_empty()
            || p.hosts
                .iter()
                .any(|h| h.is_empty() || h.contains(['*', '/', '@', ':']))
        {
            return Err(
                "Packages require explicit destinations and single user account slots".into(),
            );
        }
        hosts.extend(p.hosts.iter().map(|h| h.to_lowercase()));
        slots.push(json!({"name":p.requirement,"provider":p.name,"methods":p.methods,"hosts":p.hosts,"scope":p.scope}));
    }
    let mut skills = BTreeMap::new();
    for skill in &manifest.skills {
        let (entry, _) = crate::skill_catalog::app_entry(
            name,
            &skill.name,
            &skill.description,
            &skill.content,
            &skill.files,
        )?;
        if skills.insert(skill.name.clone(), entry.revision).is_some() {
            return Err("Duplicate skill".into());
        }
    }
    let mut schemas = BTreeMap::new();
    let mut permissions = BTreeMap::new();
    for tool in &manifest.tools {
        let schema = json!({"input":tool.input_schema,"output":tool.output_schema,"annotations":tool.annotations});
        if schemas.insert(&tool.name, schema).is_some() {
            return Err("Duplicate operation".into());
        }
        permissions.insert(
            &tool.name,
            json!({"kind":tool.kind,"approval":tool.has_approval}),
        );
    }
    let code = hash(&json!(files));
    let declaration = json!({"format":"link-package/v1","name":name,"owner":owner,"source":{"kind":"script-tree","digest":code},
        "appRevision":code,"audience":groups,"dependencies":dependencies,"runtimes":["link-quickjs-v1"],"skills":skills,
        "destinations":hosts,"toolSchemas":schemas,"permissions":permissions,"slots":slots,"requiredTools":schemas.keys().collect::<Vec<_>>()});
    let revision = hash(&declaration);
    let slug = format!("pkg-{name}-{}", &revision[..12]);
    Ok((
        json!({"revision":revision,"app":slug,"manifest":declaration,"files":files}),
        manifest,
    ))
}

fn verify(bundle: &Value) -> Result<AppManifest> {
    let d = &bundle["manifest"];
    let files = serde_json::from_value::<Vec<SourceFile>>(bundle["files"].clone())
        .map_err(|_| "Missing source")?;
    let groups: Vec<String> =
        serde_json::from_value(d["audience"].clone()).map_err(|_| "Missing audience")?;
    let deps: BTreeMap<String, String> =
        serde_json::from_value(d["dependencies"].clone()).map_err(|_| "Missing dependency pins")?;
    let (actual, manifest) = if let Some(plan) = d.get("operation") {
        operation::assemble(
            field(d, "name")?,
            field(d, "owner")?,
            &groups,
            &operation::parse(plan)?,
        )?
    } else {
        build(
            field(d, "name")?,
            field(d, "owner")?,
            &groups,
            &deps,
            &files,
        )?
    };
    if *bundle != actual {
        return Err("The package does not match its source and declarations".into());
    }
    Ok(manifest)
}
fn current(c: &Connection, name: &str) -> Result<Option<Value>> {
    let raw:Option<String>=c.query_row("SELECT v.bundle FROM packages p JOIN package_versions v ON p.current=v.revision WHERE p.name=? AND p.withdrawn=0",[name],|r|r.get(0)).optional().map_err(err)?;
    raw.map(|x| serde_json::from_str(&x).map_err(err))
        .transpose()
}
fn requirements(c: &Connection, v: &Value, member: Option<&str>) -> Result<Vec<String>> {
    let d = &v["manifest"];
    let mut blocked = vec![];
    for group in d["audience"].as_array().ok_or(UNAVAILABLE)? {
        if !c
            .prepare("SELECT 1 FROM workspace_groups WHERE name=?")
            .map_err(err)?
            .exists([group.as_str()])
            .map_err(err)?
        {
            blocked.push("Create the requested audience group first".into())
        }
    }
    for (name, revision) in d["dependencies"].as_object().ok_or(UNAVAILABLE)? {
        let found=c.prepare("SELECT 1 FROM package_versions v JOIN packages p ON v.name=p.name WHERE v.name=? AND v.revision=? AND p.withdrawn=0 AND (? IS NULL OR EXISTS(SELECT 1 FROM package_installs WHERE subject=? AND revision=v.revision))").map_err(err)?
            .exists(params![name,revision.as_str(),member,member]).map_err(err)?;
        if !found {
            blocked.push(format!("Install the pinned revision of {name}"))
        }
    }
    Ok(blocked)
}
fn diff(old: &Value, new: &Value) -> Value {
    let mut updates = json!({});
    for key in [
        "appRevision",
        "permissions",
        "destinations",
        "audience",
        "toolSchemas",
        "skills",
        "slots",
        "dependencies",
    ] {
        let previous = &old["manifest"][key];
        let next = &new["manifest"][key];
        if previous != next {
            updates[key] = json!({"before":previous,"after":next})
        } else {
            updates[key] = json!(false)
        }
    }
    updates
}
impl LinkEngine {
    fn package_preview(&self, input: &Value) -> Result<Value> {
        if !self.operator_for("publish") {
            return Err("Publisher authority required".into());
        }
        let remove = input["action"] == "withdraw";
        let bundle = &input["bundle"];
        let name = if remove {
            field(input, "name")?
        } else {
            verify(bundle)?;
            self.operation_preview(bundle)?;
            field(&bundle["manifest"], "name")?
        };
        let db = self.db.lock();
        let previous = current(&db, name)?.unwrap_or(Value::Null);
        let operator = self.actor.as_ref().map_or("local", |a| a.subject.as_str());
        if (!remove && bundle["manifest"]["owner"] != operator)
            || (!previous.is_null() && previous["manifest"]["owner"] != operator)
        {
            return Err("Only the package publisher may change it".into());
        }
        if remove && previous.is_null() {
            return Err(UNAVAILABLE.into());
        }
        let expected = previous["revision"].as_str().unwrap_or("*");
        if input["action"] != "preview" && input["expected"] != expected {
            return Err("Package changed. Review again.".into());
        }
        let missing = if remove {
            vec![]
        } else {
            requirements(&db, bundle, None)?
        };
        let plan = json!({"action":if remove{"withdraw"}else{"publish"},"name":name,"previous":expected,"revision":bundle["revision"],"app":bundle["app"],"manifest":bundle["manifest"],"missing":missing,
            "changes":diff(&previous,bundle),"before":previous["files"],"after":bundle["files"]});
        Ok(plan)
    }
    fn propose_package(&self, input: Value) -> Result<Value> {
        let preview = self.package_preview(&input)?;
        if input["action"] == "preview" {
            return Ok(preview);
        }
        if !preview["missing"].as_array().is_some_and(Vec::is_empty) {
            return Err("Unresolved package dependency".into());
        }
        let digest = hash(&json!([input, preview]));
        let data = json!({"kind":"publish","package":true,"requester":self.scope_id(),"subject":self.actor.as_ref().map_or("local",|a|&a.subject),"input":input,"preview":preview,"digest":digest});
        self.record("package.proposal", "pending", None, Some(&digest), None)?;
        Ok(
            json!({"status":"review-required","digest":digest,"reviewUrl":self.capability("review",data)?}),
        )
    }
}

impl LinkEngine {
    pub(crate) fn release_package(&self, d: &Value) -> Result<Value> {
        let input = &d["input"];
        let preview = self.package_preview(input)?;
        if preview != d["preview"] || d["digest"] != hash(&json!([input, preview])) {
            return Err("Review outdated".into());
        }
        let name = field(&preview, "name")?;
        let publisher = field(d, "subject")?;
        let compiled = if input["action"] == "withdraw" {
            None
        } else {
            Some(verify(&input["bundle"])?)
        };
        self.revalidate()?;
        let mut db = self.db.lock();
        let tx = db.transaction().map_err(err)?;
        let prior = current(&tx, name)?;
        let expected = prior
            .as_ref()
            .and_then(|v| v["revision"].as_str())
            .unwrap_or("*");
        if expected != preview["previous"] {
            return Err("Conflicting publication".into());
        }
        if let Some(compiled) = compiled {
            let bundle = &input["bundle"];
            if !requirements(&tx, bundle, None)?.is_empty() {
                return Err("Unresolved dependency".into());
            }
            let revision = field(bundle, "revision")?;
            let slug = field(bundle, "app")?;
            let app = ids::new_app_id();
            let deployment = ids::new_deployment_id();
            let now = chrono::Utc::now().to_rfc3339();
            let code = field(&bundle["manifest"], "appRevision")?;
            let config = json!({"linkPackage":name,"version":revision,"linkOperation":bundle["manifest"]["operation"].is_object(),"destinations":bundle["manifest"]["destinations"]});
            tx.execute("INSERT INTO apps(id,slug,name,kind,active_deployment,head_commit,config_json,requirements_json,created_at,updated_at) VALUES(?1,?2,?3,'script',?4,?5,?6,?7,?8,?8)",
                params![app,slug,name,deployment,code,config.to_string(),json!(compiled.providers).to_string(),now]).map_err(err)?;
            tx.execute("INSERT INTO app_commits(hash,app_id,message,files_json,created_at) VALUES(?,?,'Reviewed package',?,?)",
                params![code,app,bundle["files"].to_string(),now]).map_err(err)?;
            tx.execute("INSERT INTO app_deployments(id,app_id,commit_hash,status,created_at) VALUES(?,?,?,'active',?)",
                params![deployment,app,code,now]).map_err(err)?;
            for provider in &compiled.providers {
                tx.execute(
                    "INSERT OR IGNORE INTO providers VALUES(?,?,?,?,?)",
                    params![
                        provider.provider_id,
                        provider.name,
                        provider.methods.to_string(),
                        json!(provider.hosts).to_string(),
                        now
                    ],
                )
                .map_err(err)?;
            }
            crate::search_index::replace(&tx, slug, name, "", &compiled.tools).map_err(err)?;
            tx.execute(
                "INSERT INTO package_versions VALUES(?,?,?,?,?)",
                params![revision, name, app, bundle.to_string(), now],
            )
            .map_err(err)?;
            if tx.execute("INSERT INTO packages VALUES(?,?,?,0) ON CONFLICT(name) DO UPDATE SET current=excluded.current,withdrawn=0 WHERE packages.owner=excluded.owner",params![name,publisher,revision]).map_err(err)?!=1{return Err("Wrong package owner".into())}
            crate::audit::change(&tx, self.actor.as_ref(), "package", "publish")?;
        } else {
            if tx
                .execute(
                    "UPDATE packages SET withdrawn=1 WHERE name=? AND current=? AND owner=?",
                    params![name, expected, publisher],
                )
                .map_err(err)?
                != 1
            {
                return Err("Stale withdrawal".into());
            }
            crate::audit::change(&tx, self.actor.as_ref(), "package", "withdraw")?;
        }
        tx.commit().map_err(err)?;
        self.gateway.auth.changed();
        Ok(json!({"name":name,"applied":true}))
    }
    fn package_member(&self) -> Result<&Actor> {
        self.actor
            .as_ref()
            .filter(|a| a.role != "service")
            .ok_or_else(|| "Use a paired personal device".into())
    }
    fn package_plan(&self, c: &Connection, input: &Value) -> Result<Value> {
        let member = self.package_member()?;
        let name = field(input, "name")?;
        let head = current(c, name)?
            .filter(|v| audience(v, member))
            .ok_or(UNAVAILABLE)?;
        let revision = input["revision"]
            .as_str()
            .unwrap_or(field(&head, "revision")?);
        let raw: String = c
            .query_row(
                "SELECT bundle FROM package_versions WHERE name=? AND revision=?",
                params![name, revision],
                |r| r.get(0),
            )
            .map_err(|_| UNAVAILABLE)?;
        let v: Value = serde_json::from_str(&raw).map_err(err)?;
        if !audience(&v, member) {
            return Err(UNAVAILABLE.into());
        }
        let prior: Option<(String, bool)> = c
            .query_row(
                "SELECT revision,pinned FROM package_installs WHERE name=? AND subject=?",
                params![name, member.subject],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
            .map_err(err)?;
        let before = if let Some((old, _)) = &prior {
            let data: String = c
                .query_row(
                    "SELECT bundle FROM package_versions WHERE revision=?",
                    [old],
                    |r| r.get(0),
                )
                .map_err(err)?;
            serde_json::from_str(&data).map_err(err)?
        } else {
            Value::Null
        };
        let slug = field(&v, "app")?;
        let mut missing = requirements(c, &v, Some(&member.subject))?;
        let operation = &v["manifest"]["operation"];
        if !self
            .scope
            .as_ref()
            .is_some_and(|s| s.allow.iter().any(|v| v == "*" || v == slug))
            || (!operation.is_object() && !member.policy.allows("app", slug))
        {
            missing.push(format!("Request profile and app access to {slug}"));
        }
        for skill in v["manifest"]["skills"]
            .as_object()
            .ok_or(UNAVAILABLE)?
            .keys()
        {
            if !self.skill_allowed(slug, skill) {
                missing.push(format!("Request skill app/{slug}/{skill}"))
            }
        }
        let mut require = |key: &str| {
            if !member.policy.allows("tool", key) {
                missing.push(format!("Request permission for {key}"));
            }
        };
        let tools = v["manifest"]["requiredTools"]
            .as_array()
            .ok_or(UNAVAILABLE)?;
        if operation.is_object() {
            require(&format!("{slug}.run"));
            // A service projection checks dependencies against its bound identity at invocation.
            if operation["serviceBacked"] != true {
                for path in tools {
                    require(crate::ids::tool_target(path.as_str().ok_or(UNAVAILABLE)?));
                }
            }
        } else {
            for op in tools {
                require(&format!("{slug}.{}", op.as_str().ok_or(UNAVAILABLE)?));
            }
        }
        Ok(
            json!({"name":name,"revision":revision,"current":head["revision"],"app":slug,"manifest":v["manifest"],"missing":missing,
            "pinned":prior.as_ref().is_some_and(|p|p.1),"installed":prior.as_ref().map(|p|&p.0),"changes":diff(&before,&v)}),
        )
    }
    fn install_package(&self, input: &Value) -> Result<Value> {
        let actor = self.package_member()?;
        if self.scope.as_ref().is_some_and(|s| s.read_only) {
            return Err("Read-only profile".into());
        }
        let action = field(input, "action")?;
        let name = field(input, "name")?;
        let revision = field(input, "revision")?;
        let mut db = self.db.lock();
        let tx = db.transaction().map_err(err)?;
        if crate::workspace::actor(&tx, &actor.credential_id)?
            .policy
            .binding
            != actor.policy.binding
        {
            return Err(UNAVAILABLE.into());
        }
        let plan = self.package_plan(&tx, input)?;
        if matches!(action, "pin" | "unpin") {
            if tx.execute("UPDATE package_installs SET pinned=? WHERE name=? AND revision=? AND subject=?",params![action=="pin",name,revision,actor.subject]).map_err(err)?!=1{return Err("Select an installed revision".into())}
        } else {
            let rollback = action == "rollback";
            if !matches!(action, "install" | "update" | "rollback")
                || plan["pinned"] == true
                || input["accept"] != revision
                || !plan["missing"].as_array().is_some_and(Vec::is_empty)
                || (!rollback && plan["current"] != revision)
                || (action == "install") != plan["installed"].is_null()
            {
                return Err(
                    "Review the current plan, unpin if necessary and accept the exact revision"
                        .into(),
                );
            }
            let (app,requirements):(String,String)=tx.query_row("SELECT a.id,a.requirements_json FROM apps a JOIN package_versions v ON v.app=a.id WHERE v.revision=?",[revision],|r|Ok((r.get(0)?,r.get(1)?))).map_err(err)?;
            let providers: Vec<crate::runtime::DiscoveredProvider> =
                serde_json::from_str(&requirements).map_err(err)?;
            let offered = input["accounts"].as_object();
            if !rollback && offered.map_or(0, |v| v.len()) != providers.len() {
                return Err("Provide personal account consent for each slot".into());
            }
            if rollback
                && !tx
                    .prepare(
                        "SELECT 1 FROM package_history WHERE subject=? AND name=? AND revision=?",
                    )
                    .map_err(err)?
                    .exists(params![actor.subject, name, revision])
                    .map_err(err)?
            {
                return Err("Only a previously installed revision can be restored".into());
            }
            for slot in providers {
                if rollback {
                    let account:String=tx.query_row("SELECT l.account FROM member_accounts l JOIN account_custody o ON o.account=l.account WHERE l.subject=?1 AND l.app=?2 AND l.requirement=?3 AND o.owner=?1 AND o.kind='personal'",params![actor.subject,app,slot.requirement],|r|r.get(0)).map_err(|_|"Review the original account grant")?;
                    if !actor.policy.allows("account", &account) {
                        return Err("Account permission was revoked".into());
                    }
                    continue;
                }
                let credentials = &input["accounts"][&slot.requirement];
                let method = field(credentials, "method")?;
                let fields = &credentials["fields"];
                let spec = &slot.methods[method]["fields"];
                if !spec.is_object()
                    || !fields.is_object()
                    || slot.methods[method]["_kind"] == "oauth2"
                {
                    return Err("Unsupported account method or missing personal fields".into());
                }
                let validated = crate::schema::validate_and_apply_defaults(spec, fields)
                    .map_err(|_| "Check the required account fields")?;
                if validated
                    .as_object()
                    .is_none_or(|m| m.is_empty() || m.values().any(|v| !v.is_string()))
                {
                    return Err("Expected personal text credentials".into());
                }
                let id = ids::new_account_id();
                let now = chrono::Utc::now().to_rfc3339();
                let encrypted = self
                    .vault
                    .encrypt(&id, validated.to_string().as_bytes())
                    .map_err(err)?;
                tx.execute("INSERT INTO accounts(id,provider_id,method,label,hosts_json,encrypted_credentials,created_at,updated_at) VALUES(?1,?2,?3,?4,?5,?6,?7,?7)",params![id,slot.provider_id,method,format!("Package {name}"),json!(slot.hosts).to_string(),encrypted,now]).map_err(err)?;
                tx.execute(
                    "INSERT INTO account_custody VALUES(?,'personal',?)",
                    params![id, actor.subject],
                )
                .map_err(err)?;
                tx.execute("INSERT INTO member_accounts VALUES(?,?,?,?,?) ON CONFLICT(subject,app,scope,requirement) DO UPDATE SET account=excluded.account",params![actor.subject,app,slot.scope,slot.requirement,id]).map_err(err)?;
                tx.execute("INSERT INTO workspace_rules(principal,kind,target,effect) VALUES(?,'account',?,'allow')",params![format!("member:{}",actor.subject),id]).map_err(err)?;
            }
            tx.execute("INSERT INTO package_installs VALUES(?,?,?,0) ON CONFLICT(name,subject) DO UPDATE SET revision=excluded.revision",params![name,actor.subject,revision]).map_err(err)?;
            tx.execute(
                "INSERT OR IGNORE INTO package_history VALUES(?,?,?)",
                params![actor.subject, name, revision],
            )
            .map_err(err)?;
            tx.execute("UPDATE policy_versions SET revision=revision+1 WHERE device IN (SELECT id FROM workspace_devices WHERE subject=?)",[&actor.subject]).map_err(err)?;
        }
        crate::audit::change(&tx, Some(actor), "package", action)?;
        tx.commit().map_err(err)?;
        self.gateway.auth.changed();
        Ok(json!({"action":action,"revision":revision,"app":plan["app"],"applied":true}))
    }
    fn packages(&self, input: Value) -> Result<Value> {
        self.revalidate()?;
        match field(&input, "action")? {
            "list" => {
                let user = self.package_member()?;
                let db = self.db.lock();
                let mut query=db.prepare("SELECT v.bundle FROM packages p JOIN package_versions v ON v.revision=p.current WHERE p.withdrawn=0 ORDER BY p.name").map_err(err)?;
                let mut rows = query.query([]).map_err(err)?;
                let mut packages = vec![];
                while let Some(row) = rows.next().map_err(err)? {
                    let item: Value = serde_json::from_str(&row.get::<_, String>(0).map_err(err)?)
                        .map_err(err)?;
                    if audience(&item, user) {
                        packages.push(json!({"manifest":item["manifest"],"revision":item["revision"],"app":item["app"]}))
                    }
                }
                Ok(json!({"packages":packages}))
            }
            "draft" => self.operation_draft(&input),
            "versions" => self.operation_versions(field(&input, "name")?),
            "publish" | "preview" | "withdraw" => self.propose_package(input),
            "install" | "update" | "rollback" | "pin" | "unpin" => self.install_package(&input),
            "plan" => self.package_plan(&self.db.lock(), &input),
            "git-skill" => self.git_proposal(&input),
            _ => Err("Invalid package operation".into()),
        }
    }
}
pub(crate) async fn api(
    State(e): State<LinkEngine>,
    who: Option<Extension<Actor>>,
    Json(input): Json<Value>,
) -> Response {
    let engine = match who {
        Some(Extension(actor)) => match e.acting(actor) {
            Ok(v) => v,
            Err(_) => return StatusCode::FORBIDDEN.into_response(),
        },
        None => e,
    };
    match engine.packages(input) {
        Ok(v) => Json(v).into_response(),
        Err(reason) => (
            StatusCode::BAD_REQUEST,
            Json(json!({"error":{"message":reason}})),
        )
            .into_response(),
    }
}
