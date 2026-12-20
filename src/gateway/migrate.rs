//! One-way, explicit import. The source is opened read-only. No helper
//! command, user profile or credential ever appears in the public catalog.
use super::store::{ToolRow, insert_tool};
use super::*;
use rusqlite::{Connection as Db, OpenFlags, params};
use std::{collections::HashSet, fs, path::Path};

fn read_json(file: &Path) -> Result<Value> {
    let data = fs::read(file).map_err(|_| "Cannot read private import file")?;
    serde_json::from_slice(&data).map_err(|_| "Invalid private import file".into())
}
fn valid_part(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 128
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}
fn get_string(value: &Value, field: &str) -> Result<String> {
    value[field]
        .as_str()
        .filter(|v| !v.is_empty())
        .map(str::to_owned)
        .ok_or_else(|| format!("Missing {field} in connection"))
}
fn credential(store: &Value, key: &str) -> Result<String> {
    store
        .get(key)
        .and_then(Value::as_str)
        .filter(|v| !v.is_empty())
        .map(str::to_owned)
        .ok_or_else(|| "An imported credential is missing. No changes made.".into())
}
/// Inspect only schema names, counts and row ordinals. Private source values
/// are never copied into a diagnostic.
fn compatibility(src: &Db, engine: &LinkEngine) -> Result<Value> {
    let mut warnings = Vec::new();
    for (table, required) in [
        (
            "connection",
            "integration owner name tenant subject template provider item_ids expires_at provider_state refresh_item_id oauth_client oauth_client_owner oauth_scope oauth_token_url row_id",
        ),
        ("integration", "slug plugin_id name config tenant"),
        (
            "tool",
            "integration owner connection tenant subject name description input_schema output_schema annotations plugin_id",
        ),
        ("tool_policy", "id owner pattern position action"),
        (
            "oauth_client",
            "slug owner subject tenant origin_issuer authorization_url origin_redirect_uri origin_integration client_id client_secret_item_id token_url resource",
        ),
    ] {
        let mut q = src
            .prepare("SELECT name FROM pragma_table_info(?)")
            .map_err(err)?;
        let fields = q
            .query_map([table], |r| r.get::<_, String>(0))
            .map_err(err)?
            .collect::<rusqlite::Result<HashSet<_>>>()
            .map_err(err)?;
        let missing = required
            .split_whitespace()
            .filter(|key| !fields.contains(*key))
            .collect::<Vec<_>>();
        if !missing.is_empty() {
            warnings.push(format!("{table} missing {}", missing.join(",")))
        }
    }
    if !warnings.is_empty() {
        return Err(format!(
            "Incompatible source schema. {}. Export a compatible profile and retry.",
            warnings.join(". ")
        ));
    }
    let mut q=src.prepare("SELECT c.integration,c.owner,c.name,i.plugin_id,i.config,c.item_ids FROM connection c LEFT JOIN integration i ON c.integration=i.slug AND c.tenant=i.tenant ORDER BY c.row_id").map_err(err)?;
    let mut rows = q.query([]).map_err(err)?;
    let mut seen = HashSet::new();
    let mut count = 0;
    while let Some(row) = rows.next().map_err(err)? {
        count += 1;
        let field = |i| row.get::<_, String>(i).unwrap_or_default();
        let key = (field(0), field(1), field(2));
        if !valid_part(&key.0) || !valid_part(&key.1) || !valid_part(&key.2) {
            warnings.push(format!("row {count} invalid address"))
        }
        if field(3) != "mcp" {
            warnings.push(format!("row {count} unsupported plugin"))
        }
        if !seen.insert(key.clone()) {
            warnings.push(format!("row {count} duplicate address"))
        }
        if engine.db.get_app(&key.0).map_err(err)?.is_some() {
            warnings.push(format!("row {count} destination slug collision"))
        }
        let config = serde_json::from_str::<Value>(&field(4)).unwrap_or_default();
        if !matches!(
            config["transport"].as_str(),
            Some("stdio" | "http" | "remote")
        ) || !config["authenticationTemplate"].is_array()
        {
            warnings.push(format!(
                "row {count} unsupported transport or missing authentication template"
            ))
        }
        if serde_json::from_str::<Value>(&field(5)).is_err() {
            warnings.push(format!("row {count} invalid credential references"))
        }
        if warnings.len() >= 12 {
            break;
        }
    }
    if !warnings.is_empty() {
        return Err(format!(
            "Import preflight failed. {}. No changes made. Correct the source export or use an empty destination.",
            warnings.join(". ")
        ));
    }
    Ok(json!({"compatible":true,"checkedConnections":count,"sourceReadOnly":true}))
}

pub fn import(
    engine: &LinkEngine,
    root: &Path,
    helpers: Option<&Path>,
    dry: bool,
) -> Result<Value> {
    let src =
        Db::open_with_flags(root.join("data.db"), OpenFlags::SQLITE_OPEN_READ_ONLY).map_err(err)?;
    src.execute_batch("PRAGMA query_only=ON; BEGIN;")
        .map_err(err)?;
    let report = compatibility(&src, engine)?;
    let token = get_string(&read_json(&root.join("server-control/auth.json"))?, "token")?;
    if token.len() < 32 || !token.bytes().all(|c| c.is_ascii_graphic()) {
        return Err("Invalid control-plane credential".into());
    }
    if let Some(existing) = &engine.gateway.access
        && existing != &token
    {
        return Err("Use a new data directory to avoid overwriting another service".into());
    }
    let vault = read_json(&root.join("auth.json"))?;
    let log = root.join("gateway-refresh.json");
    let receipts = if log.exists() {
        read_json(&log)?
    } else {
        json!({})
    };
    let helpers = helpers.map(read_json).transpose()?.unwrap_or(json!({}));
    let tenants: i64 = src
        .query_row("SELECT count(distinct tenant) FROM connection", [], |r| {
            r.get(0)
        })
        .map_err(err)?;
    let users: i64 = src
        .query_row(
            "SELECT count(distinct subject) FROM connection WHERE owner='user'",
            [],
            |r| r.get(0),
        )
        .map_err(err)?;
    if tenants != 1 || users > 1 {
        return Err("Only one local profile can be imported at a time".into());
    }
    let mut dst = engine.db.lock();
    let tx = dst.transaction().map_err(err)?;
    let mut policy_query = src
        .prepare("SELECT id,owner,pattern,action,cast(position as text) FROM tool_policy")
        .map_err(err)?;
    let policies=policy_query.query_map([],|r|Ok(json!({"id":r.get::<_,String>(0)?,"owner":r.get::<_,String>(1)?,"pattern":r.get::<_,String>(2)?,"action":r.get::<_,String>(3)?,"position":r.get::<_,String>(4)?}))).map_err(err)?.collect::<rusqlite::Result<Vec<_>>>().map_err(err)?;
    for p in &policies {
        tx.execute(
            "INSERT INTO gateway_policies(id,policy) VALUES(?1,?2)",
            params![p["id"].as_str(), p.to_string()],
        )
        .map_err(|_| "Policy already present. Import into an empty Link profile.")?;
    }
    // Use exactly the same ordered snapshot as subsequent discovery refreshes.
    let policies = store::read_policies(&tx)?;
    let mut profiles=src.prepare("SELECT c.integration,c.owner,c.name,coalesce(i.name,c.integration),c.template,c.provider,
    cast(i.config as text),cast(c.item_ids as text),cast(c.expires_at as integer),cast(c.provider_state as text),
    c.row_id,c.refresh_item_id,c.oauth_scope,o.client_id,o.authorization_url,coalesce(c.oauth_token_url,o.token_url),
    o.origin_issuer,o.origin_redirect_uri,o.resource,o.client_secret_item_id,c.tenant,c.subject
    FROM connection c JOIN integration i ON i.slug=c.integration AND i.tenant=c.tenant
    LEFT JOIN oauth_client o ON o.tenant=c.tenant AND o.slug=c.oauth_client AND o.owner=c.oauth_client_owner
    AND (o.owner='org' OR o.subject IS c.subject) WHERE i.plugin_id='mcp' ORDER BY c.integration,c.name").map_err(err)?;
    let mut rows = profiles.query([]).map_err(err)?;
    let now = chrono::Utc::now().to_rfc3339();
    let mut seen = HashSet::new();
    let mut names: BTreeMap<String, String> = BTreeMap::new();
    let mut count = 0;
    while let Some(r) = rows.next().map_err(err)? {
        let text = |n| r.get::<_, String>(n).map_err(err);
        let optional = |n| r.get::<_, Option<String>>(n).map_err(err);
        let slug = text(0)?;
        let owner = text(1)?;
        let name = text(2)?;
        if [&slug, &owner, &name].iter().any(|p| !valid_part(p))
            || matches!(
                slug.as_str(),
                "link"
                    | "executor"
                    | "search"
                    | "describe"
                    | "constructor"
                    | "__proto__"
                    | "prototype"
            )
        {
            return Err("Unsupported or reserved connection address".into());
        }
        let address = format!("tools.{slug}.{owner}.{name}");
        if !seen.insert(address.clone()) {
            return Err("Ambiguous connection".into());
        }
        let label = text(3)?.trim_end_matches(" MCP").to_string();
        let template = text(4)?;
        let provider = text(5)?;
        let config: Value = serde_json::from_str(&text(6)?).map_err(err)?;
        let slots: Value = serde_json::from_str(&text(7)?).map_err(err)?;
        let transport = get_string(&config, "transport")?;
        let method = config["authenticationTemplate"]
            .as_array()
            .and_then(|a| a.iter().find(|v| v["slug"] == template))
            .ok_or("Unsupported authentication method")?;
        let auth = get_string(method, "kind")?;
        if !matches!(auth.as_str(), "none" | "stdio_env" | "apikey" | "oauth2") {
            return Err("Unsupported credential method".into());
        }
        let mut values = BTreeMap::new();
        if auth != "none" {
            if provider != "file" {
                return Err("Only file-backed credentials can be migrated automatically".into());
            }
            for (key, id) in slots.as_object().ok_or("Invalid credential slots")? {
                values.insert(
                    key.clone(),
                    credential(&vault, id.as_str().ok_or("Invalid credential reference")?)?,
                );
            }
        }
        let grant = if auth == "oauth2" {
            if optional(19)?.is_some() {
                return Err("Confidential OAuth clients need a separate registration".into());
            }
            let mut scopes = method["scopes"]
                .as_array()
                .map(|x| {
                    x.iter()
                        .filter_map(Value::as_str)
                        .collect::<Vec<_>>()
                        .join(" ")
                })
                .unwrap_or_default();
            let prior = optional(12)?.unwrap_or_default();
            if scopes.is_empty() {
                scopes = prior.clone();
            } else if prior.split_whitespace().any(|s| s == "offline_access")
                && !scopes.split_whitespace().any(|s| s == "offline_access")
            {
                scopes.insert_str(0, "offline_access ");
            }
            let g = Grant {
                options: Default::default(),
                issuer: text(16)?,
                authorize: text(14)?,
                token: text(15)?,
                client: text(13)?,
                redirect: text(17)?,
                resource: optional(18)?,
                scope: (!scopes.is_empty()).then_some(scopes),
                refresh: optional(11)?
                    .map(|id| credential(&vault, &id))
                    .transpose()?,
            };
            auth::validate(&g)?;
            Some(g)
        } else {
            None
        };
        let helper = helpers
            .get(&address)
            .map(|v| {
                serde_json::from_value::<Helper>(v.clone())
                    .map_err(|_| "Invalid local sign-in helper")
            })
            .transpose()?;
        if let Some(h) = &helper
            && !Path::new(&h.program).is_absolute()
        {
            return Err("Helper requires an absolute program path".into());
        }
        let state: Value =
            serde_json::from_str(optional(9)?.as_deref().unwrap_or("{}")).map_err(err)?;
        let mut receipt = json!({});
        if let Some(raw) = receipts.get(text(10)?) {
            for field in ["lastAttemptAt", "lastRefreshedAt", "lastVerifiedAt"] {
                if let Some(ts) = raw[field].as_str()
                    && chrono::DateTime::parse_from_rfc3339(ts).is_ok()
                {
                    receipt[field] = json!(ts);
                }
            }
            if receipt["lastRefreshedAt"] == receipt["lastVerifiedAt"] {
                receipt.as_object_mut().unwrap().remove("lastVerifiedAt");
            }
            if let Some(m @ ("refresh_token" | "browser" | "helper")) = raw["lastMethod"].as_str() {
                receipt["lastMethod"] = json!(m);
            }
        }
        let c = Connection {
            address: address.clone(),
            integration: slug.clone(),
            owner,
            name,
            label: label.clone(),
            transport,
            template,
            provider,
            method: if grant.is_some() {
                Some("oauth".into())
            } else if helper.is_some() {
                Some("helper".into())
            } else {
                None
            },
            expires_at: r.get::<_, Option<i64>>(8).map_err(err)?,
            renewable: grant.as_ref().is_some_and(|g| g.refresh.is_some()),
            reauth: !state["oauthReauthRequiredAt"].is_null(),
            receipt,
            generation: 0,
        };
        let private = PrivateConnection {
            config,
            values,
            grant,
            helper,
        };
        let sealed = engine
            .vault
            .encrypt(&address, &serde_json::to_vec(&private).map_err(err)?)
            .map_err(err)?;
        let id = if let Some(existing) = names.get(&slug) {
            existing.clone()
        } else {
            let id = crate::ids::new_app_id();
            tx.execute("INSERT INTO apps (id,slug,name,kind,active_deployment,created_at,updated_at) VALUES (?,?,?,'saved-mcp',?,?,?)",
        params![id,slug,label,crate::ids::new_deployment_id(),now,now]).map_err(|_|"An app already uses an imported slug. No changes made.")?;
            names.insert(slug.clone(), id.clone());
            id
        };
        tx.execute(
            "INSERT INTO gateway_connections(address,app_id,public,sealed) VALUES (?,?,?,?)",
            params![address, id, serde_json::to_string(&c).map_err(err)?, sealed],
        )
        .map_err(err)?;
        let mut tools=src.prepare("SELECT name,coalesce(description,name),coalesce(cast(input_schema as text),'{}'),cast(output_schema as text),
       coalesce(json_extract(annotations,'$.mcp.toolName'),name),coalesce(json_extract(annotations,'$.requiresApproval'),1),
       coalesce(json_extract(annotations,'$.mcp.upstream.readOnlyHint'),0) FROM tool WHERE tenant=? AND integration=? AND owner=? AND connection=? AND subject IS ? AND plugin_id='mcp'").map_err(err)?;
        let mut tools = tools
            .query(params![text(20)?, slug, c.owner, c.name, text(21)?])
            .map_err(err)?;
        while let Some(t) = tools.next().map_err(err)? {
            let string = |n| t.get::<_, String>(n).map_err(err);
            let input = string(2)?;
            serde_json::from_str::<Value>(&input).map_err(|_| "Invalid saved input schema")?;
            insert_tool(
                &tx,
                &c,
                ToolRow {
                    name: &string(0)?,
                    upstream: &string(4)?,
                    description: &string(1)?,
                    kind: if t.get::<_, bool>(6).map_err(err)? {
                        "query"
                    } else {
                        "mutation"
                    },
                    input: &input,
                    output: t.get::<_, Option<String>>(3).map_err(err)?.as_deref(),
                    approval: t.get::<_, bool>(5).map_err(err)?,
                },
                &policies,
            )?;
            count += 1;
        }
    }
    let total: i64 = src
        .query_row("SELECT count(*) FROM connection", [], |r| r.get(0))
        .map_err(err)?;
    if total as usize != seen.len() {
        return Err("Incomplete import. Only saved MCP connections are supported.".into());
    }
    if helpers
        .as_object()
        .is_none_or(|h| h.keys().any(|k| !seen.contains(k)))
    {
        return Err("Helper refers to an unknown connection".into());
    }
    if !dry {
        access::install_token(&engine.config, &token)?;
        tx.commit().map_err(err)?;
    }
    Ok(
        json!({"compatibility":report,"connections":seen.len(),"tools":count,"policies":policies.len(),"dryRun":dry}),
    )
}
