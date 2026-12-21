//! Teams are the existing workspace groups. Edits are tied to the complete
//! roster and rule set that was reviewed. A preview runs in a rolled-back
//! transaction, so the effect includes overlapping membership and denies.
use super::*;
use crate::{
    ids::{sha256_hex, validate_slug},
    policy::Policy,
};
use rusqlite::Connection as Db;
use std::collections::BTreeSet;
fn bad(_: rusqlite::Error) -> String {
    "Unable to read the current team. Check the workspace and try again.".into()
}
fn id<'a>(v: &'a Value, key: &str) -> Result<&'a str> {
    field(v, key).and_then(|k| {
        if validate_slug(k) && k != "local" {
            Ok(k)
        } else {
            Err("Use a short lowercase identifier.".into())
        }
    })
}
fn services(db: &Db) -> Result<Vec<Value>> {
    let mut stmt = db
        .prepare(
            "SELECT c.address,a.slug,json_extract(c.public,'$.label'),c.generation,
       json_extract(c.public,'$.method'),coalesce(p.icon,p.brand,'generic'),d.mode,d.label
       FROM gateway_connections c JOIN apps a ON c.app_id=a.id
       LEFT JOIN presentation p ON p.address=c.address
       LEFT JOIN service_delivery d ON d.address=c.address
       WHERE c.address LIKE 'tools.%' ORDER BY a.slug,c.address",
        )
        .map_err(bad)?;
    let mut tools = db
        .prepare(
            "SELECT path,policy,kind FROM effective_gateway_tools WHERE address=? ORDER BY path",
        )
        .map_err(bad)?;
    let mut result = vec![];
    let mut rows = stmt.query([]).map_err(bad)?;
    while let Some(row) = rows.next().map_err(bad)? {
        let address: String = row.get(0).map_err(bad)?;
        let items = tools
            .query_map([&address], |r| {
                let path: String = r.get(0)?;
                Ok(
                    json!({"name":path.strip_prefix(&format!("{address}.")).unwrap_or(&path),
              "path":path,"policy":r.get::<_,String>(1)?,"kind":r.get::<_,String>(2)?}),
                )
            })
            .map_err(bad)?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(bad)?;
        result.push(json!({"address":address,"slug":row.get::<_,String>(1).map_err(bad)?,
         "label":row.get::<_,String>(2).map_err(bad)?,"generation":row.get::<_,i64>(3).map_err(bad)?,
         "oauth":row.get::<_,Option<String>>(4).map_err(bad)?.as_deref()==Some("oauth"),
         "brand":row.get::<_,String>(5).map_err(bad)?,"mode":row.get::<_,Option<String>>(6).map_err(bad)?,
         "accountLabel":row.get::<_,Option<String>>(7).map_err(bad)?,"tools":items}))
    }
    Ok(result)
}
fn roster(db: &Db, full: bool) -> Result<Value> {
    let workspace: String = db
        .query_row("SELECT id FROM workspace", [], |r| r.get(0))
        .map_err(bad)?;
    let mut r = crate::workspace::inventory(db, &workspace, None)?;
    // Do not expose enrollment credentials, unrelated profiles or device identifiers.
    r.as_object_mut().unwrap().remove("devices");
    if !full {
        r.as_object_mut().unwrap().remove("legacyProfiles");
        r["owner"] = json!(false);
        return Ok(r);
    }
    r["owner"] = json!(true);
    r["services"] = json!(services(db)?);
    r["skills"] = json!(
        skill_registry::search(db, "")?
            .into_iter()
            .map(|s| json!({
                "name":s["name"],"version":s["version"],"description":s["description"]
            }))
            .collect::<Vec<_>>()
    );
    r["rules"] = json!(
        crate::policy::rules(db, None)?
            .into_iter()
            .filter_map(|rule| {
                let v = json!(rule);
                (v["principal"].as_str()?.starts_with("group:")
                    && matches!(
                        v["kind"].as_str()?,
                        "tool" | "skill" | "account" | "app" | "connection" | "source"
                    ))
                .then_some(v)
            })
            .collect::<Vec<_>>()
    );
    Ok(r)
}
fn permission(policy: &Policy, t: &Value) -> &'static str {
    let path = t["path"]
        .as_str()
        .unwrap_or("")
        .trim_start_matches("tools.");
    if t["policy"] == "block" || !policy.allows("tool", path) {
        "deny"
    } else if t["policy"] == "ask" || policy.requires_review(path) {
        "ask"
    } else {
        "allow"
    }
}
fn access(db: &Db, state: &Value, subject: &str) -> Result<Value> {
    let person = state["members"]
        .as_array()
        .and_then(|a| {
            a.iter()
                .find(|m| m["subject"] == subject && m["disabled"] == false)
        })
        .ok_or("Unknown member")?;
    let grants = Policy::member(db, subject)?;
    let mut allowed = vec![];
    for svc in state["services"].as_array().into_iter().flatten() {
        let tools = svc["tools"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|t| {
                let mode = permission(&grants, t);
                (mode != "deny").then(|| json!({"name":t["name"],"effect":mode}))
            })
            .collect::<Vec<_>>();
        if !tools.is_empty() {
            allowed.push(
                json!({"name":svc["slug"],"label":svc["label"],"mode":svc["mode"],"tools":tools}),
            )
        }
    }
    let skills = state["skills"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|s| {
            grants.allows(
                "skill",
                &format!("standalone/{}", s["name"].as_str().unwrap_or_default()),
            )
        })
        .map(|s| &s["name"])
        .collect::<Vec<_>>();
    Ok(json!({"services":allowed,"skills":skills,"member":person["subject"]}))
}
fn impact(before: &Value, after: &Value) -> Value {
    let list = |v: &Value, k: &str| -> BTreeSet<String> {
        v[k].as_array()
            .into_iter()
            .flatten()
            .filter_map(|m| m.as_str().or_else(|| m["name"].as_str()).map(str::to_owned))
            .collect()
    };
    let old = list(before, "services");
    let now = list(after, "services");
    let prev = list(before, "skills");
    let next = list(after, "skills");
    json!({"lostServices":old.difference(&now).collect::<Vec<_>>(),"retainedServices":old.intersection(&now).collect::<Vec<_>>(),
      "lostSkills":prev.difference(&next).collect::<Vec<_>>(),"retainedSkills":prev.intersection(&next).collect::<Vec<_>>(),
      "gainedServices":now.difference(&old).collect::<Vec<_>>(),"gainedSkills":next.difference(&prev).collect::<Vec<_>>()})
}
fn rule(db: &Db, group: &str, kind: &str, target: &str, mode: &str) -> Result<()> {
    let who = format!("group:{group}");
    db.execute(
        "DELETE FROM workspace_rules WHERE principal=? AND kind=? AND target=?",
        params![who, kind, target],
    )
    .map_err(bad)?;
    if mode == "none" {
        return Ok(());
    }
    if !matches!(mode, "allow" | "ask" | "deny") {
        return Err("Invalid permission".into());
    }
    let effect = if mode == "ask" { "allow" } else { mode };
    db.execute(
        "INSERT INTO workspace_rules(principal,kind,target,effect) VALUES (?,?,?,?)",
        params![who, kind, target, effect],
    )
    .map_err(bad)?;
    if mode == "ask" {
        db.execute(
            "INSERT INTO team_reviews VALUES(?,?,?)",
            params![who, kind, target],
        )
        .map_err(bad)?;
    }
    Ok(())
}
fn edit(db: &Db, roster: &Value, v: &Value, owner: bool) -> Result<Value> {
    let change = field(v, "change")?;
    if !owner && !matches!(change, "person" | "group") {
        return Err("Forbidden".into());
    }
    if change == "person" {
        let member = id(v, "member")?;
        db.execute(
            "INSERT INTO workspace_subjects(id,role) VALUES(?,'member')",
            [member],
        )
        .map_err(|_| "Person already exists")?;
        return Ok(json!({"preview":format!("Add {member} as a member of this workspace?")}));
    }
    if change == "delivery" {
        return delivery(db, roster, v);
    }
    let group = id(v, "group")?;
    if change == "group" {
        db.execute("INSERT INTO workspace_groups(name) VALUES(?)", [group])
            .map_err(|_| "Team already exists")?;
        return Ok(json!({"preview":format!("Create the {group} team?")}));
    }
    if !roster["groups"]
        .as_array()
        .is_some_and(|rows| rows.iter().any(|g| g == group))
    {
        return Err("Unknown team".into());
    }
    if change == "join" || change == "leave" {
        let member = id(v, "member")?;
        if db
            .prepare("SELECT 1 FROM directory_members WHERE subject=?")
            .map_err(bad)?
            .exists([member])
            .map_err(bad)?
        {
            return Err("Use directory synchronization for this member.".into());
        }
        let before = access(db, roster, member)?;
        let sql = if change == "join" {
            "INSERT OR IGNORE INTO workspace_membership(subject,team) VALUES(?,?)"
        } else {
            "DELETE FROM workspace_membership WHERE subject=? AND team=?"
        };
        if db.execute(sql, [member, group]).map_err(bad)? != 1 {
            return Err("Conflict: membership changed".into());
        }
        let after = access(db, roster, member)?;
        return Ok(
            json!({"preview":if change=="join"{format!("Add {member} to {group}?")}else{format!("Remove {member} from {group}?")},"impact":impact(&before,&after)}),
        );
    }
    let message = match change {
        "rules" => {
            let address = field(v, "address")?;
            let svc = roster["services"]
                .as_array()
                .and_then(|items| items.iter().find(|s| s["address"] == address))
                .ok_or("Unknown service")?;
            let modes = v["tools"].as_object().ok_or("Select tool permissions")?;
            let tools = svc["tools"].as_array().ok_or("Unknown tools")?;
            if modes.is_empty() || tools.len() != modes.len() {
                return Err("Conflict: review the current tools.".into());
            }
            for tool in tools {
                let path = field(tool, "path")?;
                let mode = modes
                    .get(path)
                    .and_then(|v| v.as_str())
                    .ok_or("Conflict: tool list changed")?;
                rule(
                    db,
                    group,
                    "tool",
                    path.strip_prefix("tools.").ok_or("Unknown tool")?,
                    mode,
                )?;
            }
            let enabled = modes.values().any(|m| m == "allow" || m == "ask");
            if svc["mode"] == "individual" || svc["mode"] == "shared" {
                rule(
                    db,
                    group,
                    "account",
                    &format!("saved/{address}"),
                    if enabled { "allow" } else { "none" },
                )?;
            }
            format!("Update {} permissions for {group}?", field(svc, "label")?)
        }
        "skill" => {
            let name = field(v, "name")?;
            if !roster["skills"]
                .as_array()
                .is_some_and(|a| a.iter().any(|s| s["name"] == name))
            {
                return Err("Skill no longer available".into());
            }
            let yes = v["grant"].as_bool().ok_or("Specify grant")?;
            rule(
                db,
                group,
                "skill",
                &format!("standalone/{name}"),
                if yes { "allow" } else { "none" },
            )?;
            if yes {
                format!("Share {name} with {group}?")
            } else {
                format!("Remove {group} access to {name}?")
            }
        }
        _ => return Err("Unsupported team action".into()),
    };
    let changed=db.execute("UPDATE policy_versions SET revision=revision+1 WHERE device IN
        (SELECT id FROM workspace_devices WHERE subject IN (SELECT subject FROM workspace_membership WHERE team=?))",[group]).map_err(bad)?;
    Ok(json!({"preview":message,"devicesAffected":changed}))
}
fn delivery(db: &Db, state: &Value, v: &Value) -> Result<Value> {
    let address = field(v, "address")?;
    let item = state["services"]
        .as_array()
        .and_then(|items| items.iter().find(|s| s["address"] == address))
        .ok_or("Unknown service")?;
    let mode = field(v, "mode")?;
    if !matches!(mode, "individual" | "shared") || mode == "individual" && item["oauth"] != true {
        return Err("Choose an OAuth service for individual sign-in.".into());
    }
    let label = if mode == "shared" {
        Some(field(v, "label")?)
    } else {
        None
    };
    if label.is_some_and(|s| s.len() > 80 || s.chars().any(char::is_control)) {
        return Err("Invalid account label".into());
    }
    if item["mode"].is_string() && item["mode"] != mode {
        return Err(
            "Remove existing grants and use a separate connection for a different account type."
                .into(),
        );
    }
    let previous: i64 = db
        .query_row(
            "SELECT count(*) FROM workspace_rules WHERE kind='account' AND target=?",
            [format!("saved/{address}")],
            |r| r.get(0),
        )
        .map_err(bad)?;
    if previous > 0 && item["mode"].is_null() {
        return Err("Review existing account grants before changing delivery.".into());
    }
    db.execute("INSERT INTO service_delivery(address,mode,label) VALUES(?,?,?) ON CONFLICT(address) DO UPDATE SET label=excluded.label",params![address,mode,label]).map_err(bad)?;
    Ok(
        json!({"preview":if let Some(label)=label{format!("Provision {label} as a company account? Teams you grant access to will use this identity.")}else{"Require a separate provider sign-in from each employee?".into()}}),
    )
}
impl LinkEngine {
    pub(super) fn team_action(&self, v: &Value) -> Result<Value> {
        self.revalidate()?;
        let owner = self.actor.is_none() && self.scope.is_none();
        if !self.shared() || !(owner || self.actor.as_ref().is_some_and(|a| a.role == "admin")) {
            return Err("Forbidden".into());
        }
        let action = field(v, "action")?;
        if action == "invite" && owner {
            let args = json!({"action":"invite","member":id(v,"member")?,"profile":field(v,"profile")?,"ttl":600});
            return self.workspace_control(
                None,
                serde_json::from_value(args).map_err(|_| "Invalid invitation")?,
            );
        }
        if action == "team" && v["change"] == "delivery" && owner {
            let connection = self.selected(&json!({"address":field(v,"address")?}))?;
            if v["mode"] == "shared" {
                if self.auth_owner(&connection)? != "local"
                    || connection.reauth
                    || self.refresh_status(&connection)["state"] == "expired"
                {
                    return Err(
                        "Connect a dedicated company identity as the local operator first.".into(),
                    );
                }
                let private = self.secret_for(&connection)?;
                if private.values.is_empty() && private.grant.is_none() {
                    return Err("A shared identity must have a provisioned credential.".into());
                }
            } else if v["mode"] == "individual"
                && (self.config.public_origin.is_none()
                    || connection.template != "managed"
                    || connection.method.as_deref() != Some("oauth"))
            {
                return Err(
                    "Individual sign-in requires a managed OAuth provider on an HTTPS gateway."
                        .into(),
                );
            }
        }
        let mut db = self.db.lock();
        let tx = db.transaction().map_err(bad)?;
        let state = roster(&tx, owner)?;
        if action == "admin" {
            return Ok(state);
        }
        if action == "effective" && owner {
            return access(&tx, &state, id(v, "member")?);
        }
        if action != "team" {
            return Err("Forbidden".into());
        }
        let mut body = v.clone();
        let supplied = body
            .as_object_mut()
            .ok_or("Invalid change")?
            .remove("confirm");
        let preview = edit(&tx, &state, &body, owner)?;
        let digest = sha256_hex(json!([state, body, preview]).to_string().as_bytes());
        if let Some(expected) = supplied {
            if expected != digest {
                return Err("Conflict: reload the current access before confirming.".into());
            }
            super::forget_ungranted(
                &tx,
                v["member"]
                    .as_str()
                    .filter(|_| matches!(v["change"].as_str(), Some("leave" | "join"))),
            )?;
            crate::audit::change(&tx, self.actor.as_ref(), "team", field(v, "change")?)?;
            tx.commit().map_err(bad)?;
            self.gateway.auth.changed();
            Ok(json!({"applied":true}))
        } else {
            let mut view = preview;
            view["confirm"] = json!(digest);
            Ok(view)
        }
    }
}
