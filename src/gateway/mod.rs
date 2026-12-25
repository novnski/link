//! The gateway owns saved MCP sessions. Clients see public metadata only.
pub mod access;
pub mod auth;
pub(crate) mod discovery;
pub(crate) mod inbound;
mod isolated;
mod manage;
pub mod migrate;
pub mod origin;
mod providers;
pub mod routes;
pub mod sessions;
pub(crate) mod store;
#[cfg(unix)]
pub(crate) mod terminal;
mod token;

use crate::{
    engine::LinkEngine,
    runtime::{DiscoveredTool, ToolExecOutcome},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{collections::BTreeMap, sync::Arc};

#[derive(Default)]
pub struct Gateway {
    pub(crate) workflow_wakeup: tokio::sync::Notify,
    pub(crate) event_wakeup: tokio::sync::Notify,
    pub(crate) limits: crate::limits::Limits,
    pub(crate) streams: crate::mcp::subscriptions::Registry,
    pub(crate) stopping: tokio::sync::watch::Sender<bool>,
    pub(crate) tasks: crate::mcp::extensions::Tasks,
    pub(crate) interactive: crate::mcp::interactive::Interactive,
    pub access: Option<String>,
    pub(crate) inbound: Option<inbound::Server>,
    pub(crate) directory: Option<crate::directory::Directory>,
    pub sessions: sessions::Pool,
    pub auth: auth::Auth,
    pub(crate) search: std::sync::Mutex<Option<store::Index>>,
}

impl Gateway {
    /// Release long polls and pending prompts before waiting for HTTP connections.
    pub(crate) async fn shutdown(&self) {
        let mut rx = self.stopping.subscribe();
        let _ = rx.wait_for(|stopping| *stopping).await;
    }
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Helper {
    pub program: String,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub env: BTreeMap<String, String>,
    #[serde(default)]
    pub verified_only: bool,
    #[serde(default)]
    pub terminal: bool,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Grant {
    #[serde(flatten)]
    pub options: BTreeMap<String, Value>,
    pub issuer: String,
    pub authorize: String,
    pub token: String,
    pub client: String,
    pub redirect: String,
    pub resource: Option<String>,
    pub scope: Option<String>,
    pub refresh: Option<String>,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct PrivateConnection {
    pub config: Value,
    pub values: BTreeMap<String, String>,
    pub grant: Option<Grant>,
    pub helper: Option<Helper>,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Connection {
    pub address: String,
    pub integration: String,
    pub name: String,
    pub owner: String,
    pub label: String,
    pub transport: String,
    pub template: String,
    pub provider: String,
    pub method: Option<String>,
    pub expires_at: Option<i64>,
    pub renewable: bool,
    pub reauth: bool,
    pub receipt: Value,
    pub generation: i64,
}
pub type Result<T> = std::result::Result<T, String>;
pub(crate) fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}
pub fn failure(code: &str) -> Value {
    json!({"ok":false,"error":{"code":code,"message":code.replace('_'," ")}})
}

/// Use the same defaults at install, live discovery and dispatch. A provider
/// may describe an operation differently for each account. It may not change
/// its schema or turn a reviewed read into a write under the old grant.
pub(crate) fn provider_kind(tool: &Value) -> &'static str {
    if tool["annotations"]["readOnlyHint"] == true && tool["annotations"]["destructiveHint"] != true
    {
        "query"
    } else {
        "mutation"
    }
}
pub(crate) fn compatible_definition(live: &Value, input: &Value, kind: &str) -> bool {
    kind == provider_kind(live)
        && live.get("inputSchema").map_or_else(
            || input == &json!({"type":"object"}),
            |schema| schema == input,
        )
}

pub fn builtins() -> Vec<DiscoveredTool> {
    let mut out = Vec::new();
    for (name, desc, write) in [
        (
            "coreTools.connections.list",
            "List saved MCP connections, addresses and authentication status.",
            false,
        ),
        (
            "coreTools.connections.authStatus",
            "Check token renewal support, expiry, last refresh and pending sign-in for a connection.",
            false,
        ),
        (
            "coreTools.connections.refreshToken",
            "Refresh a saved MCP token. auto tries silent renewal before browser sign-in. silent never opens a browser. browser explicitly reauthorizes. Only start browser sign-in when requested.",
            true,
        ),
        (
            "coreTools.connections.cancelRefresh",
            "Cancel a pending sign-in without changing the saved token.",
            true,
        ),
        (
            "coreTools.connections.refresh",
            "Refresh a saved connection's tool catalog from its upstream MCP server.",
            true,
        ),
        (
            "coreTools.policies.list",
            "List saved tool approval policies.",
            false,
        ),
        (
            "coreTools.integrations.list",
            "List saved MCP integrations.",
            false,
        ),
        (
            "coreTools.providers.list",
            "List credential providers in use.",
            false,
        ),
        (
            "mcp.getServer",
            "Inspect a saved MCP server without disclosing credentials or command arguments.",
            false,
        ),
    ] {
        let mut properties = json!({"address":{"type":"string","description":"Exact tools.integration.owner.connection address or unique integration slug"},"integration":{"type":"string"},"owner":{"type":"string"},"name":{"type":"string"}});
        if name.ends_with("refreshToken") {
            properties["mode"] = json!({"enum":["auto","browser","silent","link"]});
        }
        if name.ends_with("list") {
            properties["verbose"] = json!({"type":"boolean"});
        }
        if name == "mcp.getServer" {
            properties = json!({"slug":{"type":"string"}});
        }
        out.push(DiscoveredTool{name:name.into(),kind:if write{"mutation"}else{"query"}.into(),
            description:desc.into(),input_schema:json!({"type":"object","properties":properties,"additionalProperties":false}),
            output_schema:None,has_approval:false,approval_static:None,annotations:json!({"readOnlyHint":!write})});
    }
    out
}

impl LinkEngine {
    pub fn connection_list(&self, filter: &Value) -> Result<Vec<Connection>> {
        let mut rows = self.connections()?;
        rows.retain(|c| {
            let eq = |key: &str, actual: &str| {
                filter[key].is_null() || filter[key].as_str() == Some(actual)
            };
            eq("integration", &c.integration)
                && eq("slug", &c.integration)
                && eq("owner", &c.owner)
                && eq("name", &c.name)
                && (eq("address", &c.address)
                    || eq("address", crate::ids::tool_target(&c.address))
                    || eq("address", &c.integration))
        });
        Ok(rows)
    }
    pub fn selected(&self, args: &Value) -> Result<Connection> {
        let mut rows = self.connection_list(args)?;
        if (!args["address"].is_string()
            && !args["integration"].is_string()
            && !args["slug"].is_string())
            || rows.len() != 1
        {
            return Err("select_one_saved_connection".into());
        }
        Ok(rows.remove(0))
    }
    pub fn saved_catalog(&self, filter: &Value, details: bool) -> Result<Vec<Value>> {
        let mut result = Vec::new();
        for c in self.connection_list(filter)? {
            let auth = self.refresh_status(&c);
            let mut item = json!({"address":c.address,"label":c.label,"integration":c.integration,"owner":c.owner,"name":c.name,
                "template":c.template,"provider":c.provider,"transport":c.transport,"expiresAt":c.expires_at,
                "override":self.access_override(&c.address)?,"toolCount":self.connection_count(&c.address)?,"reauth":c.reauth,"auth":auth,
                "lastHealth":if c.reauth{json!({"status":"expired"})}else{Value::Null}});
            if details {
                self.presentation(&c, &mut item)?;
            }
            if c.transport == "stdio" {
                let scope = c.receipt["processScope"].as_str().unwrap_or("Unscoped");
                item["scope"] = json!(scope);
                if scope == "Container" {
                    item["reviewState"] = json!(if c.receipt["approvedRevision"].is_string() {
                        "approved"
                    } else {
                        "quarantined"
                    });
                }
                item["label"] = json!(format!("{} · {scope}", c.label));
            }
            item["capabilities"] =
                json!({"access":true,"auth":c.renewable||c.reauth,"refresh":true,"deploy":false});
            if details {
                item["tools"] = Value::Array(self.connection_tools(&c.address)?);
            }
            result.push(item);
        }
        let policies = self.policies()?;
        for app in self.db.list_apps().map_err(err)? {
            if !matches!(app.kind.as_str(), "script" | "graphql" | "mcp" | "openapi")
                || app.active_deployment.is_none()
            {
                continue;
            }
            let address = format!("tools.{}", app.slug);
            if ["integration", "slug", "address", "name"].iter().any(|k| {
                filter[*k]
                    .as_str()
                    .is_some_and(|v| v != address && v != app.slug)
            }) || filter["owner"].as_str().is_some_and(|v| v != "local")
            {
                continue;
            }
            let tools = self
                .native_tools(&app)
                .unwrap_or_default()
                .unwrap_or_default();
            let mut row = json!({"address":address,"name":app.slug,"label":app.name,"owner":"local","transport":app.kind,"integration":app.slug,"toolCount":tools.len(),"auth":{"state":"local","canRefresh":false},"capabilities":{"access":false,"auth":false,"refresh":true,"deploy":app.kind=="script"}});
            if app.kind == "mcp"
                && let Ok(crate::connectors::McpConnectorConfig::Stdio { process_scope, .. }) =
                    self.connector_config(&app)
            {
                let scope = crate::process_scope::badge(&process_scope);
                row["scope"] = json!(scope);
                row["label"] = json!(format!("{} · {scope}", app.name));
            }
            if details {
                row["tools"]=Value::Array(tools.iter().map(|t|{
                    let path=format!("{address}.{}",t.name);
                    let action=if app.kind=="script"{if t.has_approval{"ask"}else{"approve"}}else{store::policy_for(&policies,&path,t.has_approval || t.kind!="query")};
                    json!({"name":t.name,"path":path,"address":path,"kind":t.kind,"policy":action,"inherited":action})
                }).collect());
            }
            result.push(row);
        }
        Ok(result)
    }
    pub async fn gateway_call(&self, name: &str, args: Value) -> Result<Value> {
        let data = match name {
            "coreTools.connections.list" => json!({"connections":self.saved_catalog(&args,false)?}),
            "coreTools.connections.authStatus" => {
                json!({"connections":self.connection_list(&args)?.iter().map(|c|self.refresh_status(c)).collect::<Vec<_>>()})
            }
            "coreTools.connections.refreshToken" => self.auth_action("refresh", &args).await?,
            "coreTools.connections.cancelRefresh" => self.auth_action("cancel", &args).await?,
            "coreTools.connections.refresh" => self.refresh_catalog(&self.selected(&args)?).await?,
            "coreTools.policies.list" => {
                json!({"policies":self.policies()?,"connections":self.saved_catalog(&args,true)?})
            }
            "coreTools.providers.list" => {
                json!({"providers":self.connections()?.into_iter().map(|c|c.provider).collect::<std::collections::BTreeSet<_>>()})
            }
            "coreTools.integrations.list" => {
                json!({"integrations":self.connections()?.iter().map(|c|json!({"slug":c.integration,"name":c.label,"kind":"mcp","canRefresh":true})).collect::<Vec<_>>()})
            }
            "mcp.getServer" => {
                let c = self.selected(&args)?;
                json!({"integration":{"slug":c.integration,"name":c.label,"config":{"transport":c.transport},"auth":self.refresh_status(&c)}})
            }
            _ => return Err("unknown_gateway_tool".into()),
        };
        Ok(json!({"ok":true,"data":data}))
    }
    pub async fn invoke_saved(
        &self,
        slug: &str,
        tool: &str,
        input: Value,
        approved: bool,
        explicit: bool,
    ) -> Result<ToolExecOutcome> {
        let path = format!("tools.{slug}.{tool}");
        let (connection, upstream, policy) = self.binding(&path)?;
        if policy == "block" {
            return Ok(ToolExecOutcome::Completed(failure("policy_denied")));
        }
        if self.actor.is_some() {
            let visible = match self.provider_catalog(&connection).await {
                Ok(visible) => visible,
                Err(message)
                    if message == "oauth_reauth_required" && connection.method.is_none() =>
                {
                    return Ok(ToolExecOutcome::Completed(
                        json!({"ok":false,"error":{"code":"oauth_discovery_required","message":"Use mlink connection edit with --url and --authorize for this provider. Verify status before retrying."}}),
                    ));
                }
                Err(message) if message == "oauth_reauth_required" => {
                    let mut result = failure(&message);
                    self.add_consent(&connection, &mut result)?;
                    return Ok(ToolExecOutcome::Completed(result));
                }
                Err(error) => return Err(error),
            };
            let mut matches = visible.iter().filter(|t| t["name"] == upstream);
            let live = matches
                .next()
                .ok_or("Operation unavailable to this account")?;
            let (schema,kind):(String,String)=self.db.lock().query_row(
                "SELECT input, kind FROM gateway_tools WHERE path=? AND upstream=? AND address=?",
                rusqlite::params![path,upstream,connection.address],|row|Ok((row.get(0)?,row.get(1)?))
            ).map_err(|_|"Catalog changed")?;
            if matches.next().is_some()
                || !compatible_definition(
                    live,
                    &serde_json::from_str(&schema).map_err(|_| "Invalid stored schema")?,
                    &kind,
                )
            {
                return Err(
                    "Provider tool changed. Ask the owner to refresh and review it.".into(),
                );
            }
        }
        let changed=self.db.lock().query_row("SELECT EXISTS(SELECT 1 FROM tool_review WHERE path=? AND approved_schema_hash!=current_hash)",[&path],|r|r.get::<_,bool>(0)).map_err(err)?;
        if changed && !explicit {
            return Ok(ToolExecOutcome::ApprovalRequired {
                message: format!(
                    "The description or schema changed for {path}. Review the changes before running."
                ),
            });
        }
        if changed && explicit {
            self.db.lock().execute(
                "UPDATE tool_review SET approved=current,current='',approved_schema_hash=current_hash WHERE path=? AND approved_schema_hash!=current_hash AND current!=''",
                [&path],
            ).map_err(err)?;
        }
        let team_review = self
            .actor
            .as_ref()
            .is_some_and(|a| a.policy.requires_review(crate::ids::tool_target(&path)));
        if team_review && !explicit || policy != "approve" && !approved {
            return Ok(ToolExecOutcome::ApprovalRequired {
                message: format!("Run {path}?"),
            });
        }
        if !input.is_object() {
            return Err("InvalidToolInput: expected an object".into());
        }
        let reply = self
            .saved_rpc(
                &connection,
                "tools/call",
                json!({"name":upstream,"arguments":input}),
            )
            .await;
        Ok(ToolExecOutcome::Completed(match reply {
            Ok(data) if data["isError"] == true => {
                json!({"ok":false,"error":{"code":"mcp_tool_error","message":"The upstream tool reported an error.","details":data}})
            }
            Ok(data) => json!({"ok":true,"data":data}),
            Err(message) if message.starts_with("insufficient_scope:") => {
                let personal = self.employee_connection(&connection, false)?;
                let mut v = self
                    .missing_scope(personal.as_ref().unwrap_or(&connection), &message[19..])
                    .await?;
                v["error"]["address"] = json!(connection.address);
                // An owner scope update advances the grant generation. Authorize the
                // sign-in link against the current record, not the pre-call snapshot.
                self.add_consent(&self.latest(&connection.address)?, &mut v)?;
                v
            }
            Err(message) if message == "oauth_reauth_required" && connection.method.is_none() => {
                json!({"ok":false,"error":{"code":"oauth_discovery_required","message":"Use mlink connection edit with --url and --authorize for this provider. Verify status before retrying."}})
            }
            Err(message) if message == "oauth_reauth_required" => {
                let mut v = failure(&message);
                self.add_consent(&connection, &mut v)?;
                v
            }
            Err(message) => failure(&message),
        }))
    }
    pub(crate) async fn saved_rpc(
        &self,
        c: &Connection,
        method: &str,
        params: Value,
    ) -> Result<Value> {
        self.revalidate()?;
        let (live, private) = if let Some(personal) = self.employee_connection(c, false)? {
            let live = self.ensure_token(&personal).await?;
            let private = self.secret_for(&live)?;
            (live, private)
        } else if let Some(bound) = self.member_connection(c)? {
            (c.clone(), bound)
        } else {
            let live = self.ensure_token(c).await?;
            let private = self.secret_for(&live)?;
            (live, private)
        };
        // Saved connections use the pooled transport instead of connector_rpc.
        // Protect both linked credentials and static transport values when a
        // provider echoes them in resource, prompt, skill or catalog content.
        let mut secrets = crate::crypto::SecretHandleRegistry::new();
        if method != "tools/call" {
            for value in private.values.values() {
                secrets.protect_header(value);
            }
            for key in ["headers", "env", "queryParams"] {
                if let Some(fields) = private.config[key].as_object() {
                    for (name, field) in fields {
                        if let Some(value) = field.as_str() {
                            crate::connectors::mcp_proxy::protect_setting(
                                &mut secrets,
                                key,
                                name,
                                value,
                            );
                        }
                    }
                }
            }
        }
        let mut result = self
            .gateway
            .sessions
            .request(self, &live, Arc::new(private), method, params)
            .await
            .map_err(|msg| secrets.scrub_output(&msg))?;
        secrets.scrub_value(&mut result);
        Ok(result)
    }
    pub async fn refresh_catalog(&self, c: &Connection) -> Result<Value> {
        let start = std::time::Instant::now();
        let result = self.discover_catalog(c).await;
        let now = result.is_ok().then(|| chrono::Utc::now().to_rfc3339());
        let _=self.db.lock().execute("INSERT INTO discoveries(address,success,elapsed,state) VALUES(?,?,?,?) ON CONFLICT(address) DO UPDATE SET success=coalesce(excluded.success,success),elapsed=excluded.elapsed,state=excluded.state",rusqlite::params![c.address,now,start.elapsed().as_millis() as i64,if result.is_ok(){"ready"}else{"failed"}]);
        result
    }
    pub(crate) async fn member_tools(
        &self,
        app: &crate::db::AppRecord,
    ) -> Result<Vec<DiscoveredTool>> {
        let mut catalogs = std::collections::HashMap::new();
        let mut allowed = Vec::new();
        for mut tool in self.saved_tools(&app.id, true)? {
            if !self.permitted_tool(app, &tool) {
                continue;
            }
            let (connection, upstream, policy) =
                self.binding(&format!("tools.{}.{}", app.slug, tool.name))?;
            if policy == "block" {
                continue;
            }
            if !catalogs.contains_key(&connection.address) {
                let tools = self.provider_catalog(&connection).await?;
                catalogs.insert(connection.address.clone(), tools);
            }
            if let Some(def) = catalogs[&connection.address]
                .iter()
                .find(|v| v["name"] == upstream)
            {
                if !compatible_definition(def, &tool.input_schema, &tool.kind) {
                    continue;
                }
                tool.description = def["description"].as_str().unwrap_or_default().to_string();
                allowed.push(tool);
            }
        }
        Ok(allowed)
    }
    async fn discover_catalog(&self, c: &Connection) -> Result<Value> {
        let tools = self.provider_catalog(c).await?;
        self.replace_tools(c, &tools)?;
        self.gateway.auth.changed();
        Ok(
            json!({"address":c.address, "toolCount":self.connection_count(&c.address)?,"tools":self.connection_tools(&c.address)?,"lastHealth":{"status":"healthy"}}),
        )
    }
    pub(crate) async fn provider_catalog(&self, c: &Connection) -> Result<Vec<Value>> {
        let mut tools = Vec::new();
        let mut params = json!({});
        let mut cursors = std::collections::HashSet::new();
        for _ in 0..64 {
            let result = self.saved_rpc(c, "tools/list", params).await?;
            let page = result["tools"].as_array().ok_or("invalid_discovery")?;
            tools.extend(page.iter().cloned());
            if tools.len() > 10_000 {
                return Err("catalog_too_large".into());
            }
            if !result["nextCursor"].is_null() && !result["nextCursor"].is_string() {
                return Err("invalid_discovery_cursor".into());
            }
            if let Some(cursor) = result["nextCursor"].as_str().filter(|s| !s.is_empty()) {
                if !cursors.insert(cursor.to_owned()) {
                    return Err("repeated_discovery_cursor".into());
                }
                params = json!({"cursor":cursor});
            } else {
                return Ok(tools);
            }
        }
        Err("too_many_pages".into())
    }
}
