use super::protocol::dispatch_mcp_tool;
use crate::{
    connectors::{McpConnectorConfig, mcp_proxy::resource_rpc},
    engine::LinkEngine,
};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

#[derive(Default)]
pub(crate) struct Tasks(Mutex<HashMap<String, Job>>);
struct Job {
    owner: String,
    created: String,
    updated: String,
    status: &'static str,
    result: Option<Value>,
    abort: tokio::task::AbortHandle,
    stop: Arc<AtomicBool>,
    until: Instant,
}
impl Job {
    fn data(&self, id: &str) -> Value {
        json!({"taskId":id,"status":self.status,"createdAt":self.created,"lastUpdatedAt":self.updated,"ttl":600000,"pollInterval":250})
    }
}
impl Tasks {
    pub fn start(&self, engine: &LinkEngine, name: &str, args: Value) -> Result<Value, String> {
        let mut map = self.0.lock().unwrap();
        map.retain(|_, v| {
            if v.until <= Instant::now() {
                v.stop.store(true, Ordering::Release);
                v.abort.abort();
                false
            } else {
                true
            }
        });
        if map.len() >= 128 {
            return Err("Task capacity reached".into());
        }
        let mut worker = engine.clone();
        worker.activity = Some(Arc::new(crate::backup::activity(&worker.config.data_dir)?));
        let stop = Arc::new(AtomicBool::new(false));
        worker.cancelled = stop.clone();
        let id = crate::ids::new_call_id();
        let task = id.clone();
        let tool = name.to_string();
        let handle = tokio::spawn(async move {
            let result = dispatch_mcp_tool(&worker, &tool, args).await;
            if let Some(job) = worker.gateway.tasks.0.lock().unwrap().get_mut(&task)
                && job.status == "working"
            {
                job.updated = chrono::Utc::now().to_rfc3339();
                job.status = if result["isError"] == true
                    || result["structuredContent"]["execution"]["ok"] == false
                {
                    "failed"
                } else {
                    "completed"
                };
                job.result = Some(result);
            }
        });
        let now = chrono::Utc::now().to_rfc3339();
        let job = Job {
            owner: engine.scope_id().into(),
            created: now.clone(),
            updated: now,
            status: "working",
            result: None,
            abort: handle.abort_handle(),
            stop,
            until: Instant::now() + Duration::from_secs(600),
        };
        let reply = json!({"task":job.data(&id)});
        map.insert(id, job);
        Ok(reply)
    }
    pub fn action(&self, owner: &str, method: &str, params: &Value) -> Result<Value, String> {
        let id = params["taskId"].as_str().ok_or("Missing taskId")?;
        let mut map = self.0.lock().unwrap();
        let job = map
            .get_mut(id)
            .filter(|j| j.owner == owner && j.until > Instant::now())
            .ok_or("Unknown task")?;
        if method == "tasks/cancel" && job.status == "working" {
            job.stop.store(true, Ordering::Release);
            job.abort.abort();
            job.status = "cancelled";
            job.updated = chrono::Utc::now().to_rfc3339();
        }
        if method == "tasks/result" {
            return job
                .result
                .clone()
                .ok_or("Task has no completed result".into());
        }
        Ok(job.data(id))
    }
}

pub fn app_only(annotations: &Value) -> bool {
    annotations["_meta"]["ui"]["visibility"]
        .as_array()
        .is_some_and(|a| a.iter().any(|v| v == "app") && !a.iter().any(|v| v == "model"))
}
pub fn namespace(prefix: &str, uri: &str) -> String {
    format!("ui://{prefix}/{}", uri.trim_start_matches("ui://"))
}
pub async fn resources(e: &LinkEngine, wanted: Option<&str>) -> Result<Value, String> {
    let mut list = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for app in e.db.list_apps().map_err(|e| e.to_string())? {
        if !matches!(app.kind.as_str(), "mcp" | "saved-mcp") || !e.includes(&app, None) {
            continue;
        }
        let Ok(m) = e.load_app_manifest(&app).await else {
            continue;
        };
        for tool in m.tools {
            if !e.permitted_tool(&app, &tool) {
                continue;
            }
            let Some(uri) = tool.annotations["_meta"]["ui"]["resourceUri"]
                .as_str()
                .filter(|s| s.starts_with("ui://"))
            else {
                continue;
            };
            let prefix = if app.kind == "saved-mcp" {
                format!(
                    "{}.{}",
                    app.slug,
                    tool.name.split('.').take(2).collect::<Vec<_>>().join(".")
                )
            } else {
                app.slug.clone()
            };
            let public = namespace(&prefix, uri);
            if !seen.insert(public.clone()) {
                continue;
            }
            if wanted == Some(&public) {
                let params = json!({"uri":uri});
                let mut result = if app.kind == "saved-mcp" {
                    let c = e.selected(&json!({"address":format!("tools.{prefix}")}))?;
                    e.saved_rpc(&c, "resources/read", params).await?
                } else {
                    let cfg: McpConnectorConfig = e.connector_config(&app)?;
                    let client = e.mcp_http(&cfg).await?;
                    let mut registry = crate::crypto::SecretHandleRegistry::new();
                    let extra = match &cfg {
                        McpConnectorConfig::Http { url, .. } => {
                            e.connector_auth_headers(&app.id, url, &mut registry)?
                        }
                        _ => HashMap::new(),
                    };
                    resource_rpc(
                        &client,
                        &cfg,
                        &e.config.data_dir,
                        &extra,
                        "resources/read",
                        params,
                    )
                    .await?
                };
                if result.to_string().len() > 4 * 1024 * 1024 {
                    return Err("UI resource too large".into());
                }
                for item in result["contents"]
                    .as_array_mut()
                    .ok_or("Invalid UI resource")?
                {
                    if item["mimeType"] != "text/html;profile=mcp-app" || item["uri"] != uri {
                        return Err("Unexpected UI resource".into());
                    }
                    item["uri"] = json!(public);
                }
                return Ok(result);
            }
            list.push(
                json!({"uri":public,"name":tool.name,"mimeType":"text/html;profile=mcp-app"}),
            );
        }
    }
    if wanted.is_some() {
        Err("Unknown UI resource".into())
    } else {
        Ok(Value::Array(list))
    }
}
