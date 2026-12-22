//! The UI is a client. Keep daemon-owned approvals, logins and sessions in
//! that process. Only explicitly standalone or offline profiles own an engine.
use super::*;
use crate::cli::remote_path;
use crate::config::Config;
use reqwest::{Client, RequestBuilder};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Serialize, Deserialize)]
pub(crate) struct Snapshot {
    pub apps: Vec<AppRecord>,
    pub accounts: Vec<Value>,
    pub pending: Vec<PendingSummary>,
    pub activity: Vec<ToolCallRecord>,
    pub servers: Vec<Value>,
    pub memory: u64,
    pub revision: String,
    #[serde(default)]
    pub identity: Value,
    #[serde(default)]
    pub library: Value,
    #[serde(default)]
    pub requesters: BTreeMap<String, Value>,
}
impl Snapshot {
    pub fn read(engine: &LinkEngine) -> Result<Self, String> {
        let pending = engine.list_pending_approvals();
        let requesters = pending
            .iter()
            .map(|p| (p.request_id.clone(), engine.approval_context(&p.request_id)))
            .collect();
        Ok(Self {
            requesters,
            identity: Value::Null,
            library: engine.library_summary()?,
            apps: engine.db.list_apps().map_err(|e| e.to_string())?,
            accounts: engine.list_accounts_redacted(None)?,
            pending,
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
pub(super) async fn send(req: RequestBuilder) -> Result<Value, String> {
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
                        .get(remote_path(base, &["v1", "apps", &app.id])?)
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
                send(client.delete(remote_path(base, &["v1", "apps", id])?)).await
            }
        }
    }
    pub async fn delete_account(&self, id: &str) -> Result<Value, String> {
        match self {
            Self::Local(e) => e.delete_account(id).await,
            Self::Remote { base, client } => {
                send(client.delete(remote_path(base, &["v1", "accounts", id])?)).await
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
            Self::Remote { base, client } => send(
                client
                    .post(remote_path(base, &["v1", "approvals", id])?)
                    .json(
                        &json!({"action":response.action,"content":response.content,"scope":scope}),
                    ),
            )
            .await,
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
    pub async fn library(&self, args: &Value) -> Result<Value, String> {
        match self {
            Self::Local(e) => e.library_action(args).await,
            Self::Remote { base, client } => {
                let res = client
                    .post(format!("{base}/v1/library"))
                    .timeout(Duration::from_secs(28))
                    .json(args)
                    .send()
                    .await
                    .map_err(|_| "Gateway unavailable")?;
                let ok = res.status().is_success();
                let body: Value = res
                    .json()
                    .await
                    .map_err(|_| "Check gateway access and version.")?;
                if ok {
                    Ok(body)
                } else {
                    Err(body["error"]["message"]
                        .as_str()
                        .unwrap_or("Check access.")
                        .to_owned())
                }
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
                    if let Some(url) = crate::cli::gateway::sign_in_url(origin, &data)? {
                        crate::gateway::auth::open_url(url).await?;
                    }
                    return Ok(data);
                }
                crate::cli::gateway::post(client, base, op, args).await
            }
            Self::Local(e) => match op {
                "access" => e.set_access(&args),
                "profiles" => e.profile_control(&args),
                "manage" => e.manage_connection(&args).await,
                "refresh" => {
                    if let Some(name) = args["address"].as_str()
                        && let Ok(Some(app)) = e.db.get_app(name.trim_start_matches("tools."))
                        && matches!(app.kind.as_str(), "script" | "mcp" | "openapi" | "graphql")
                    {
                        return e.refresh_native(&app).await;
                    }
                    e.refresh_catalog(&e.selected(&args)?).await
                }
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

impl Backend {
    pub async fn skills(&self, args: Value) -> Result<Value, String> {
        match self {
            Self::Local(engine) => engine.mcp_skills(args).await,
            Self::Remote { base, client } => {
                let route = if base.ends_with("/client") {
                    "tools/skills"
                } else {
                    "skills"
                };
                send(
                    client
                        .post(format!("{base}/v1/{route}"))
                        .json(&args)
                        .timeout(Duration::from_secs(10)),
                )
                .await
            }
        }
    }
    pub async fn catalog(&self) -> Result<Vec<Value>, String> {
        let mut out = Vec::new();
        let mut cursor = Value::Null;
        let mut digest = Value::Null;
        loop {
            let result = self.skills(json!({"limit":100,"cursor":cursor})).await?;
            if !digest.is_null() && result["catalogDigest"] != digest {
                return Err("Skills changed during loading. Press r to reload.".into());
            }
            digest = result["catalogDigest"].clone();
            let rows = result["skills"]
                .as_array()
                .ok_or("Skill catalog unavailable")?;
            out.extend(rows.iter().cloned());
            let next = &result["nextCursor"];
            if !next.is_string() {
                break;
            }
            if next == &cursor || rows.is_empty() || out.len() > 20_000 {
                return Err("Invalid skill catalog page".into());
            }
            cursor = next.clone();
        }
        Ok(out)
    }

    pub async fn profiles(&self) -> Result<Vec<Value>, String> {
        let mut out = self.manage("profiles", json!({"action":"list"})).await?;
        serde_json::from_value(out["profiles"].take())
            .map_err(|_| "Cannot read access profiles".into())
    }
    pub async fn load(config: &Config) -> Result<Self, String> {
        if let Some(target) = &config.remote {
            return Self::remote(config, target.url.clone()).await;
        }
        if let Some(url) = crate::cli::daemon::read_service_url(config) {
            if crate::cli::daemon::probe_running_daemon(config)
                .await
                .is_none()
            {
                return Err("Local gateway unavailable. Check mlink service status.".into());
            }
            return Self::remote(config, url).await;
        }
        Ok(Self::Local(Box::new(LinkEngine::open(config.clone())?)))
    }
}

/// One refresh belongs to one selected target. The event loop drops the
/// entire operation on workspace changes, including a delayed app manifest.
pub(super) struct Refresh {
    pub snapshot: Snapshot,
    pub skills: Result<Vec<Value>>,
    pub agents: Result<setup::Agents>,
    pub manifest: Option<(String, Result<Vec<DiscoveredTool>>)>,
}
impl Backend {
    pub async fn refresh(
        &self,
        config: &Config,
        detached: bool,
        app: Option<String>,
    ) -> Result<Refresh> {
        let snapshot = self.snapshot().await?;
        let tools = async {
            let item = snapshot.apps.iter().find(|a| Some(&a.id) == app.as_ref())?;
            Some((item.id.clone(), self.tools(item).await))
        };
        let (skills, agents, manifest) = tokio::join!(
            self.catalog(),
            setup::Agents::read(config, self, detached),
            tools
        );
        Ok(Refresh {
            snapshot,
            skills,
            agents,
            manifest,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn remote_ids_stay_in_one_segment_under_the_client_prefix() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let backend = Backend::Remote {
            base: format!("http://{}/client", listener.local_addr().unwrap()),
            client: Client::builder().no_proxy().build().unwrap(),
        };
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let router = axum::Router::new().fallback(move |uri: axum::http::Uri| async move {
            tx.send(uri.to_string()).unwrap();
            axum::Json(json!({"tools":[]}))
        });
        let server = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        let id = "../a?#%";
        let app = serde_json::from_value(json!({
            "id":id,"slug":"app","name":"Demo","kind":"script",
            "requirementsJson":"[]","createdAt":"","updatedAt":""
        }))
        .unwrap();
        backend.tools(&app).await.unwrap();
        backend.delete_app(id).await.unwrap();
        backend.delete_account(id).await.unwrap();
        let reply = ResumeResponse {
            action: "decline".into(),
            content: None,
        };
        backend.decide(id, reply, "once").await.unwrap();
        for kind in ["apps", "apps", "accounts", "approvals"] {
            assert_eq!(
                rx.try_recv().unwrap(),
                format!("/client/v1/{kind}/..%2Fa%3F%23%25")
            );
        }
        for invalid in ["", ".", "..", "a\nb"] {
            assert!(backend.delete_app(invalid).await.is_err());
        }
        assert!(rx.try_recv().is_err());
        server.abort();
    }
}
