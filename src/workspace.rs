//! Opt-in identities. The local control key is the only bootstrap and recovery
//! authority. A device always has its own revocable credential and a profile.
use crate::{
    engine::LinkEngine,
    ids::{sha256_hex, validate_slug},
};
use axum::{
    Json,
    extract::{Extension, State},
    http::StatusCode,
    response::{IntoResponse, Response},
};
use chrono::Utc;
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

type Result<T> = std::result::Result<T, String>;
fn error(e: rusqlite::Error) -> String {
    if e.sqlite_error_code() == Some(rusqlite::ErrorCode::ConstraintViolation) {
        "Conflict: duplicate or missing workspace entry".into()
    } else {
        "Workspace storage unavailable".into()
    }
}

pub(crate) fn active(c: &Connection) -> rusqlite::Result<bool> {
    c.query_row("SELECT EXISTS(SELECT 1 FROM workspace)", [], |r| r.get(0))
}

pub(crate) fn init(c: &Connection) -> rusqlite::Result<()> {
    c.execute_batch("
    CREATE TABLE IF NOT EXISTS workspace(singleton INTEGER PRIMARY KEY CHECK(singleton=1),id TEXT UNIQUE NOT NULL);
    CREATE TABLE IF NOT EXISTS workspace_subjects(id TEXT PRIMARY KEY,role TEXT NOT NULL CHECK(role IN ('owner','admin','member','service')),disabled INTEGER NOT NULL DEFAULT 0);
    CREATE TABLE IF NOT EXISTS workspace_groups(name TEXT PRIMARY KEY);
    CREATE TABLE IF NOT EXISTS workspace_membership(
        subject TEXT REFERENCES workspace_subjects(id),team TEXT REFERENCES workspace_groups(name),PRIMARY KEY(subject,team));
    CREATE TABLE IF NOT EXISTS workspace_invites(
        digest TEXT PRIMARY KEY, subject TEXT NOT NULL REFERENCES workspace_subjects(id),
        profile TEXT NOT NULL REFERENCES profiles(id) ON DELETE CASCADE,
        expires INTEGER NOT NULL,lifetime INTEGER NOT NULL);
    CREATE TABLE IF NOT EXISTS workspace_devices(
        id TEXT PRIMARY KEY, subject TEXT NOT NULL REFERENCES workspace_subjects(id),
        name TEXT NOT NULL,profile TEXT NOT NULL REFERENCES profiles(id) ON DELETE CASCADE,
        credential TEXT UNIQUE NOT NULL,digest TEXT UNIQUE NOT NULL,
        expires INTEGER NOT NULL,last_used INTEGER,revoked INTEGER NOT NULL DEFAULT 0);
    CREATE INDEX IF NOT EXISTS workspace_devices_subject ON workspace_devices(subject);
    ")?;
    crate::library::init(c)?;
    crate::workflows::init(c)?;
    crate::events::init(c)?;
    crate::directory::init(c)?;
    crate::policy::init(c)?;
    crate::bindings::init(c)?;
    crate::audit::init(c)?;
    crate::limits::init(c)?;
    crate::packages::init(c)?;
    crate::browser::init(c)?;
    crate::gateway::auth::remote::init(c)?;
    crate::gateway::discovery::init(c)?;
    crate::mcp::subscriptions::init(c)
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Actor {
    pub workspace: String,
    pub subject: String,
    pub role: String,
    pub device_id: String,
    pub device: String,
    pub credential_id: String,
    pub profile: String,
    pub expires_at: i64,
    pub groups: Vec<String>,
    #[serde(skip)]
    pub(crate) policy: crate::policy::Policy,
}

#[derive(clap::Args, Serialize, Deserialize, Debug)]
#[serde(deny_unknown_fields)]
pub struct Command {
    #[arg(value_parser=["init","list","inspect","add","group","join","leave","invite","rotate","disable","revoke","revoke-all","recover","oauth-device"])]
    action: String,
    /// Member or group slug, or device ID for rotate/revoke
    member: Option<String>,
    #[arg(long)]
    role: Option<String>,
    #[arg(long)]
    group: Option<String>,
    #[arg(long)]
    profile: Option<String>,
    /// Single-use invitation validity, seconds (at most 900)
    #[arg(long)]
    ttl: Option<i64>,
    /// Device credential lifetime, seconds (at most 90 days)
    #[arg(long)]
    lifetime: Option<i64>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Pair {
    invite: String,
    device: String,
}

fn opaque(prefix: &str) -> String {
    format!("{prefix}_{}", hex::encode(rand::random::<[u8; 32]>()))
}
fn identifier(prefix: &str) -> String {
    format!("{prefix}_{}", hex::encode(rand::random::<[u8; 16]>()))
}
fn now() -> i64 {
    Utc::now().timestamp()
}
fn name(v: Option<&str>) -> Result<&str> {
    v.filter(|s| validate_slug(s) && *s != "local")
        .ok_or("Invalid or reserved workspace name".into())
}
fn groups(c: &Connection, subject: &str) -> Result<Vec<String>> {
    c.prepare("SELECT team FROM workspace_membership WHERE subject=? ORDER BY team")
        .map_err(error)?
        .query_map([subject], |r| r.get(0))
        .map_err(error)?
        .collect::<rusqlite::Result<_>>()
        .map_err(error)
}
pub(crate) fn actor(c: &Connection, id: &str) -> Result<Actor> {
    let mut a = c
        .query_row(
            "SELECT w.id,d.subject,s.role,d.id,d.name,d.credential,p.slug,d.expires
      FROM workspace w CROSS JOIN workspace_devices d JOIN workspace_subjects s ON s.id=d.subject
      JOIN profiles p ON p.id=d.profile
      WHERE d.credential=?1 AND d.revoked=0 AND s.disabled=0 AND d.expires>?2",
            params![id, now()],
            |r| {
                Ok(Actor {
                    workspace: r.get(0)?,
                    subject: r.get(1)?,
                    role: r.get(2)?,
                    device_id: r.get(3)?,
                    device: r.get(4)?,
                    credential_id: r.get(5)?,
                    profile: r.get(6)?,
                    expires_at: r.get(7)?,
                    groups: vec![],
                    policy: Default::default(),
                })
            },
        )
        .map_err(|_| "Inactive device")?;
    a.groups = groups(c, &a.subject)?;
    a.policy = crate::policy::Policy::load(c, &a)?;
    Ok(a)
}

pub(crate) fn inventory(c: &Connection, workspace: &str, member: Option<&str>) -> Result<Value> {
    let mut subjects = vec![];
    let mut stmt = c
        .prepare(
            "SELECT id, role,disabled FROM workspace_subjects WHERE ? IS NULL OR id=? ORDER BY id",
        )
        .map_err(error)?;
    for entry in stmt
        .query_map(params![member, member], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, bool>(2)?,
            ))
        })
        .map_err(error)?
    {
        let (id, role, disabled) = entry.map_err(error)?;
        subjects
            .push(json!({"subject":id,"role":role,"disabled":disabled,"groups":groups(c,&id)?}));
    }
    if subjects.is_empty() && member.is_some() {
        return Err("Unknown member".into());
    }
    let devices=c.prepare("SELECT d.id,d.name,d.subject,p.slug,d.expires,d.last_used,d.revoked FROM workspace_devices d
         JOIN profiles p ON p.id=d.profile WHERE ? IS NULL OR d.subject=? ORDER BY d.subject,d.name").map_err(error)?
        .query_map(params![member,member],|r|Ok(json!({"id":r.get::<_,String>(0)?,"name":r.get::<_,String>(1)?,"subject":r.get::<_,String>(2)?,
         "profile":r.get::<_,String>(3)?,"expiresAt":r.get::<_,i64>(4)?,"lastUsed":r.get::<_,Option<i64>>(5)?,"revoked":r.get::<_,bool>(6)?}))).map_err(error)?
        .collect::<rusqlite::Result<Vec<Value>>>().map_err(error)?;
    let list = |sql| -> Result<Vec<String>> {
        c.prepare(sql)
            .map_err(error)?
            .query_map([], |r| r.get(0))
            .map_err(error)?
            .collect::<rusqlite::Result<_>>()
            .map_err(error)
    };
    Ok(
        json!({"enabled":true,"workspace":workspace,"members":subjects,"devices":devices,
        "groups":list("SELECT name FROM workspace_groups ORDER BY name")?,
        "legacyProfiles":list("SELECT slug FROM profiles ORDER BY slug")?}),
    )
}

impl LinkEngine {
    pub(crate) fn device(&self, token: &[u8]) -> Result<Actor> {
        let c = self.db.lock();
        let credential: String = c
            .query_row(
                "SELECT credential FROM workspace_devices WHERE digest=?",
                [sha256_hex(token)],
                |r| r.get(0),
            )
            .map_err(|_| "Invalid credential")?;
        let a = actor(&c, &credential)?;
        c.execute("UPDATE workspace_devices SET last_used=? WHERE credential=? AND (last_used IS NULL OR last_used<>?)",params![now(),credential,now()]).map_err(error)?;
        Ok(a)
    }

    pub(crate) fn acting(&self, a: Actor) -> Result<Self> {
        let scope = self.profile(&a.profile, None)?;
        let mut e = self.scoped(scope);
        e.actor = Some(a);
        Ok(e)
    }

    pub(crate) fn accept_browser_invite(&self, invite: String) -> Result<Actor> {
        self.redeem_invitation(
            Pair {
                invite,
                device: "browser".into(),
            },
            None,
        )
    }

    fn pair_device(&self, p: Pair) -> Result<Value> {
        let token = opaque("device");
        let a = self.redeem_invitation(p, Some(&token))?;
        Ok(json!({"token":token,"deviceId":a.device_id,"caller":a}))
    }

    fn redeem_invitation(&self, p: Pair, device_token: Option<&str>) -> Result<Actor> {
        if !validate_slug(&p.device) || !p.invite.starts_with("invite_") {
            return Err("Invalid pairing".into());
        }
        let mut c = self.db.lock();
        let tx = c.transaction().map_err(error)?;
        let hash = sha256_hex(p.invite.as_bytes());
        let (member,profile,lifetime):(String,String,i64)=tx.query_row(
            "DELETE FROM workspace_invites WHERE digest=?1 AND expires>?2 AND subject IN (SELECT id FROM workspace_subjects WHERE disabled=0) RETURNING subject,profile,lifetime",
            params![hash,now()], |r|Ok((r.get(0)?,r.get(1)?,r.get(2)?))).map_err(|_|"Invalid invitation")?;
        let id = identifier("dev");
        // Browser-only access gets a short-lived, non-rotatable binding.
        // No reusable device credential is returned to or stored by the page.
        let (key, digest, expires) = match device_token {
            Some(token) => (
                identifier("credential"),
                sha256_hex(token.as_bytes()),
                now() + lifetime,
            ),
            None => (
                identifier("browser"),
                sha256_hex(opaque("unused").as_bytes()),
                now() + lifetime.min(900),
            ),
        };
        tx.execute("INSERT INTO workspace_devices(id,subject,name,profile,credential,digest,expires) VALUES(?,?,?,?,?,?,?)",
            params![id,member,p.device,profile,key,digest,expires]).map_err(error)?;
        let a = actor(&tx, &key)?;
        if device_token.is_none() && (a.role == "service" || a.role == "owner") {
            return Err("Browser invitation requires a human member.".into());
        }
        crate::audit::change(&tx, Some(&a), "workspace", "pair")?;
        tx.commit().map_err(error)?;
        Ok(a)
    }

    pub fn workspace_control(&self, who: Option<&Actor>, cmd: Command) -> Result<Value> {
        let mut c = self.db.lock();
        let tx = c.transaction().map_err(error)?;
        let existing: Option<String> = tx
            .query_row("SELECT id FROM workspace", [], |r| r.get(0))
            .optional()
            .map_err(error)?;
        if let Some(caller) = who {
            let current = actor(&tx, &caller.credential_id)?;
            // Delegated admins maintain the roster without minting credentials or
            // controlling group grants. Only the private operator can recover.
            if current.role != "admin"
                || !matches!(cmd.action.as_str(), "list" | "inspect" | "add" | "group")
                || cmd.role.as_deref().is_some_and(|r| r != "member")
            {
                return Err("Forbidden".into());
            }
        }
        let Some(workspace) = existing else {
            if cmd.action == "list" {
                return Ok(json!({"enabled":false}));
            }
            if cmd.action != "init" {
                return Err("Initialize a workspace first".into());
            }
            let workspace = identifier("workspace");
            tx.execute("INSERT INTO workspace VALUES(1,?)", [&workspace])
                .map_err(error)?;
            tx.execute(
                "INSERT INTO workspace_subjects(id,role) VALUES('local','owner')",
                [],
            )
            .map_err(error)?;
            // Personal schedules have no service identity in the new workspace.
            tx.execute("UPDATE schedules SET enabled=0", [])
                .map_err(error)?;
            crate::audit::change(&tx, None, "workspace", "init")?;
            tx.commit().map_err(error)?;
            return Ok(json!({"workspace":workspace,"owner":"local"}));
        };
        let value = cmd.member.as_deref();
        let target = || name(value);
        let result = match cmd.action.as_str() {
            "init" => return Err("Workspace already initialized".into()),
            "recover" => {
                tx.execute("INSERT INTO workspace_subjects(id,role) VALUES('local','owner') ON CONFLICT(id) DO UPDATE SET role='owner',disabled=0",[]).map_err(error)?;
                json!({"owner":"local"})
            }
            "list" => return inventory(&tx, &workspace, None),
            "inspect" => return inventory(&tx, &workspace, Some(value.ok_or("Missing member")?)),
            "add" => {
                let role = cmd.role.as_deref().unwrap_or("member");
                if !matches!(role, "member" | "service" | "admin") {
                    return Err("Unsupported role".into());
                }
                tx.execute(
                    "INSERT INTO workspace_subjects(id,role) VALUES(?,?)",
                    params![target()?, role],
                )
                .map_err(error)?;
                json!({"subject":target()?,"role":role})
            }
            "group" => {
                tx.execute("INSERT INTO workspace_groups(name) VALUES(?)", [target()?])
                    .map_err(error)?;
                json!({"group":target()?})
            }
            "join" | "leave" => {
                if tx
                    .query_row(
                        "SELECT EXISTS(SELECT 1 FROM directory_members WHERE subject=?)",
                        [target()?],
                        |r| r.get::<_, bool>(0),
                    )
                    .map_err(error)?
                {
                    return Err("Use directory synchronization for managed groups".into());
                }
                let group = name(cmd.group.as_deref())?;
                let sql = if cmd.action == "join" {
                    "INSERT INTO workspace_membership(subject,team) VALUES(?,?)"
                } else {
                    "DELETE FROM workspace_membership WHERE subject=? AND team=?"
                };
                if tx.execute(sql, params![target()?, group]).map_err(error)? != 1 {
                    return Err("Unknown membership".into());
                }
                json!({"subject":target()?,"groups":groups(&tx,target()?)?})
            }
            "oauth-device" => {
                let lifetime = cmd.lifetime.unwrap_or(30 * 86400);
                if !(1..=90 * 86400).contains(&lifetime) {
                    return Err("Invalid OAuth binding lifetime".into());
                }
                let id = identifier("dev");
                let credential = identifier("oauth");
                let expires = now() + lifetime;
                // The credential is an internal binding. There is no independent bearer.
                if tx.execute("INSERT INTO workspace_devices(id,subject,name,profile,credential,digest,expires)
                    SELECT ?1,s.id,'oauth',p.id,?2,?3,?4 FROM workspace_subjects s CROSS JOIN profiles p
                    WHERE s.id=?5 AND s.disabled=0 AND s.role!='owner' AND p.slug=?6",
                    params![id,credential,sha256_hex(opaque("unused").as_bytes()),expires,target()?,cmd.profile]).map_err(error)?!=1 {
                    return Err("Unknown member or profile".into())
                }
                json!({"deviceId":id,"credentialId":credential,"expiresAt":expires,"profile":cmd.profile})
            }
            "invite" => {
                let ttl = cmd.ttl.unwrap_or(600);
                let lifetime = cmd.lifetime.unwrap_or(30 * 86400);
                if !(1..=900).contains(&ttl) || !(1..=90 * 86400).contains(&lifetime) {
                    return Err("Invalid credential lifetime".into());
                }
                let code = opaque("invite");
                let expires = now() + ttl;
                tx.execute("DELETE FROM workspace_invites WHERE expires<=?", [now()])
                    .map_err(error)?;
                if tx
                    .execute(
                        "INSERT INTO workspace_invites(digest,subject,profile,expires,lifetime)
                    SELECT ?1,s.id,p.id,?2,?3 FROM workspace_subjects s CROSS JOIN profiles p
                    WHERE s.id=?4 AND s.disabled=0 AND p.slug=?5",
                        params![
                            sha256_hex(code.as_bytes()),
                            expires,
                            lifetime,
                            target()?,
                            cmd.profile
                        ],
                    )
                    .map_err(error)?
                    != 1
                {
                    return Err("Unknown member or profile".into());
                }
                json!({"invite":code,"expiresAt":expires})
            }
            "disable" | "revoke-all" => {
                if tx.execute("UPDATE workspace_subjects SET disabled=max(disabled,?1) WHERE id=?2 AND role<>'owner'",
                    params![cmd.action=="disable",target()?]).map_err(error)?!=1{return Err("Unknown member".into())}
                tx.execute("DELETE FROM workspace_invites WHERE subject=?", [target()?])
                    .map_err(error)?;
                let count = tx
                    .execute(
                        "UPDATE workspace_devices SET revoked=1 WHERE subject=? AND revoked=0",
                        [target()?],
                    )
                    .map_err(error)?;
                json!({"subject":target()?,"revoked":count})
            }
            "revoke" | "rotate" => {
                let device = value.ok_or("Missing device ID")?;
                let token = opaque("device");
                let rotate = cmd.action == "rotate";
                if tx.execute("UPDATE workspace_devices SET credential=?, digest=?, revoked=? WHERE id=? AND revoked=0 AND expires>? AND (?=0 OR (substr(credential,1,6)!='oauth_' AND substr(credential,1,4)!='sso_' AND substr(credential,1,8)!='browser_'))",
                    params![identifier("credential"),sha256_hex(token.as_bytes()),!rotate,device,now(),rotate]).map_err(error)?!=1{return Err("Inactive device".into())}
                if rotate {
                    json!({"deviceId":device,"token":token})
                } else {
                    json!({"deviceId":device,"revoked":true})
                }
            }
            _ => return Err("Unknown workspace request".into()),
        };
        if matches!(cmd.action.as_str(), "join" | "leave") {
            crate::library::forget_ungranted(&tx, value)?;
        }
        crate::audit::change(&tx, who, "workspace", &cmd.action)?;
        tx.commit().map_err(error)?;
        Ok(result)
    }
}

pub(crate) async fn manage(
    State(e): State<LinkEngine>,
    actor: Option<Extension<Actor>>,
    Json(cmd): Json<Command>,
) -> Response {
    match e.workspace_control(actor.as_ref().map(|v| &v.0), cmd) {
        Ok(v) => Json(v).into_response(),
        Err(msg) => {
            let status = if msg == "Forbidden" {
                StatusCode::FORBIDDEN
            } else {
                StatusCode::BAD_REQUEST
            };
            (status, Json(json!({"error":{"message":msg}}))).into_response()
        }
    }
}
pub(crate) async fn pair(State(e): State<LinkEngine>, Json(p): Json<Pair>) -> Response {
    match e.pair_device(p) {
        Ok(v) => Json(v).into_response(),
        Err(_) => (
            StatusCode::UNAUTHORIZED,
            Json(json!({"error":"invalid_or_expired_invitation"})),
        )
            .into_response(),
    }
}
pub(crate) async fn me(Extension(a): Extension<Actor>) -> Json<Actor> {
    Json(a)
}

/// Device self-service never accepts a different actor or device ID.
pub(crate) async fn device_action(
    State(e): State<LinkEngine>,
    Extension(a): Extension<Actor>,
    Json(v): Json<Value>,
) -> Response {
    let change = || -> Result<Value> {
        let action = v["action"]
            .as_str()
            .filter(|op| matches!(*op, "rotate" | "revoke"))
            .ok_or("Unsupported device operation")?;
        let mut c = e.db.lock();
        let tx = c.transaction().map_err(error)?;
        let token = opaque("device");
        if tx.execute("UPDATE workspace_devices SET credential=?,digest=?,revoked=? WHERE credential=? AND id=? AND revoked=0 AND expires>?",
            params![identifier("credential"),sha256_hex(token.as_bytes()),action=="revoke",a.credential_id,a.device_id,now()]).map_err(error)?!=1{return Err("Inactive credential".into())}
        crate::audit::change(&tx, Some(&a), "device", action)?;
        tx.commit().map_err(error)?;
        if action == "rotate" {
            Ok(json!({"token":token}))
        } else {
            Ok(json!({"revoked":true}))
        }
    };
    match change() {
        Ok(value) => Json(value).into_response(),
        Err(_) => StatusCode::FORBIDDEN.into_response(),
    }
}
