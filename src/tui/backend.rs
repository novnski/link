//! The UI is a client. Keep daemon-owned approvals, logins and sessions in
//! that process. Only explicitly standalone or offline profiles own an engine.
use super::*;
use crate::config::Config;
use reqwest::{Client, RequestBuilder};
use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize)]
pub(crate) struct Snapshot {
    pub apps: Vec<AppRecord>,
    pub accounts: Vec<Value>,
    pub pending: Vec<PendingSummary>,
    pub activity: Vec<ToolCallRecord>,
    pub servers: Vec<Value>,
    pub memory: u64,
    pub revision: String,
}
impl Snapshot {
    pub fn read(engine: &LinkEngine) -> Result<Self, String> {
        Ok(Self {
            apps: engine.db.list_apps().map_err(|e| e.to_string())?,
            accounts: engine.list_accounts_redacted(None)?,
            pending: engine.list_pending_approvals(),
            activity: engine.db.list_tool_calls(50).map_err(|e| e.to_string())?,
            servers: engine.saved_catalog(&Value::Null, true)?,
            memory: current_phys_footprint_kb().unwrap_or_else(current_rss_kb),
            revision: engine.gateway.auth.revision.borrow().clone(),
        })
    }
}
#[derive(Clone)]
pub(super) enum Backend {
    Local(Box<LinkEngine>),
    Remote { base: String, client: Client },
}
async fn send(req: RequestBuilder) -> Result<Value, String> {
    let res = req
        .send()
        .await
        .map_err(|_| "Gateway unavailable. Press r to retry.")?;
    if !res.status().is_success() {
        return Err(format!("Gateway returned HTTP {}", res.status().as_u16()));
    }
    res.json()
        .await
        .map_err(|_| "Invalid gateway response".into())
}
impl Backend {
    pub async fn remote(config: &Config, url: String) -> Result<Self, String> {
        let client = crate::gateway::access::client(config, &url).await?;
        Ok(Self::Remote {
            base: if config.remote.is_some() {
                format!("{url}/client")
            } else {
                url.trim_end_matches('/').to_string()
            },
            client,
        })
    }
    pub async fn snapshot(&self) -> Result<Snapshot, String> {
        match self {
            Self::Local(e) => Snapshot::read(e),
            Self::Remote { base, client } => {
                let v = send(
                    client
                        .get(format!("{base}/v1/tui"))
                        .timeout(Duration::from_secs(4)),
                )
                .await?;
                serde_json::from_value(v)
                    .map_err(|_| "This gateway needs a compatible Link version".into())
            }
        }
    }
    pub async fn tools(&self, app: &AppRecord) -> Result<Vec<DiscoveredTool>, String> {
        match self {
            Self::Local(e) => Ok(e.load_app_manifest(app).await?.tools),
            Self::Remote { base, client } => {
                let mut v = send(
                    client
                        .get(format!("{base}/v1/apps/{}", app.id))
                        .timeout(Duration::from_secs(10)),
                )
                .await?;
                serde_json::from_value(v["tools"].take())
                    .map_err(|_| "App tools unavailable".into())
            }
        }
    }
    pub async fn delete_app(&self, id: &str) -> Result<Value, String> {
        match self {
            Self::Local(e) => e.delete_app(id).await,
            Self::Remote { base, client } => {
                send(client.delete(format!("{base}/v1/apps/{id}"))).await
            }
        }
    }
    pub async fn delete_account(&self, id: &str) -> Result<Value, String> {
        match self {
            Self::Local(e) => e.delete_account(id).await,
            Self::Remote { base, client } => {
                send(client.delete(format!("{base}/v1/accounts/{id}"))).await
            }
        }
    }
    pub async fn decide(
        &self,
        id: &str,
        response: ResumeResponse,
        scope: &str,
    ) -> Result<Value, String> {
        match self {
            Self::Local(e) => e.user_decide(id, response, scope).await,
            Self::Remote { base, client } => {
                send(client.post(format!("{base}/v1/approvals/{id}")).json(
                    &json!({"action":response.action,"content":response.content,"scope":scope}),
                ))
                .await
            }
        }
    }
    pub async fn clear_grants(&self) -> Result<Value, String> {
        match self {
            Self::Local(e) => e.grant_list("session"),
            Self::Remote { base, client } => {
                send(
                    client
                        .post(format!("{base}/v1/approvals/grants"))
                        .json(&json!({"clear":"session"})),
                )
                .await
            }
        }
    }
    pub async fn mcp_execute(&self, code: String) -> Result<Value, String> {
        match self {
            Self::Local(e) => e.mcp_execute(code).await,
            Self::Remote { base, client } => {
                send(
                    client
                        .post(format!("{base}/v1/tools/execute"))
                        .json(&json!({"code":code})),
                )
                .await
            }
        }
    }
    pub async fn describe(&self, path: String) -> Result<Value, String> {
        match self {
            Self::Local(e) => e.mcp_describe(vec![path]).await,
            Self::Remote { base, client } => {
                send(
                    client
                        .post(format!("{base}/v1/tools/describe"))
                        .json(&json!({"paths":[path]}))
                        .timeout(Duration::from_secs(4)),
                )
                .await
            }
        }
    }
    pub async fn manage(&self, op: &str, args: Value) -> Result<Value, String> {
        match self {
            Self::Remote { base, client } => {
                if let Some(origin) = base.strip_suffix("/client") {
                    if !matches!(op, "auth/refresh" | "auth/cancel") {
                        return Err("This operation requires a local operator".into());
                    }
                    let mut payload = args;
                    if payload["mode"] == "browser" {
                        payload["mode"] = serde_json::json!("link")
                    }
                    let data = crate::cli::gateway::post(client, origin, op, payload).await?;
                    if let Some(url) = data["authUrl"].as_str() {
                        if !url.starts_with(&format!("{origin}/oauth/start/")) {
                            return Err("Unexpected sign-in origin".into());
                        }
                        crate::gateway::auth::open_url(url).await?;
                    }
                    return Ok(data);
                }
                crate::cli::gateway::post(client, base, op, args).await
            }
            Self::Local(e) => match op {
                "access" => e.set_access(&args),
                "refresh" => e.refresh_catalog(&e.selected(&args)?).await,
                _ => Err("Start the gateway with mlink service start to renew credentials.".into()),
            },
        }
    }
    pub async fn watch(&self, rev: &str) -> Result<bool, String> {
        match self {
            Self::Local(_) => std::future::pending().await,
            Self::Remote { base, client } => {
                let data = send(
                    client
                        .get(format!("{base}/api/gateway/auth/status"))
                        .query(&[("after", rev)])
                        .timeout(Duration::from_secs(24)),
                )
                .await?;
                Ok(data["revision"] != rev)
            }
        }
    }
}
