use super::protocol::{dispatch_action, format_mcp_tool_success, tool_error_result};
use crate::engine::LinkEngine;
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

const OWNER_LIMIT: usize = 16;
const GLOBAL_LIMIT: usize = 128;
#[derive(Default)]
pub(crate) struct Tasks(Mutex<HashMap<String, Job>>);
struct Job {
    owner: String,
    created: String,
    updated: String,
    status: &'static str,
    batch: bool,
    pending: Option<Value>,
    result: Option<Value>,
    abort: tokio::task::AbortHandle,
    stop: Arc<AtomicBool>,
    until: Instant,
}
// Only a call batch has server-generated pause envelopes in execution.value.
// Never treat an arbitrary array returned by user code as pending requests.
fn pauses(value: &Value, batch: bool) -> impl Iterator<Item = &Value> {
    let items = if batch {
        value["execution"]["value"]
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or_default()
    } else {
        std::slice::from_ref(value)
    };
    items.iter().filter(|item| {
        matches!(
            item["status"].as_str(),
            Some("input-required" | "approval-required")
        ) && item["requestId"].is_string()
    })
}
impl Job {
    fn terminal(&self) -> bool {
        matches!(self.status, "completed" | "failed" | "cancelled")
    }
    fn pause(&self) -> Option<&Value> {
        if self.status != "input_required" {
            return None;
        }
        pauses(self.pending.as_ref()?, self.batch).next()
    }
    fn data(&self, id: &str) -> Value {
        let mut data = json!({"taskId":id,"status":self.status,"createdAt":self.created,"lastUpdatedAt":self.updated,"ttl":600000,"pollInterval":250});
        if let Some(pending) = self.pause() {
            let key = pending["requestId"].as_str().unwrap_or_default();
            data["requestId"] = json!(key);
            data["inputRequests"] =
                json!({(key):{"method":"elicitation/create","params":pending["elicitation"]}});
        }
        data
    }
    fn finish(&mut self, outcome: Result<Value, String>, limit: usize) {
        self.updated = chrono::Utc::now().to_rfc3339();
        // Surface one outstanding request at a time. Resume only that slot,
        // without replaying its siblings or formatting away pending IDs.
        let outcome = if self.batch
            && let Some(mut batch) = self.pending.take()
        {
            if let Some(index) = batch["execution"]["value"].as_array().and_then(|items| {
                items
                    .iter()
                    .position(|item| pauses(item, false).next().is_some())
            }) {
                batch["execution"]["value"][index] = match outcome {
                    Ok(mut v) if v["status"] == "completed" && v["execution"]["ok"] == true => {
                        v["execution"]["value"].take()
                    }
                    Ok(v) if pauses(&v, false).next().is_some() => v,
                    Ok(v) => json!({"ok":false,"error":v["execution"]["error"]}),
                    Err(reason) => json!({"ok":false,"error":reason}),
                };
            }
            Ok(batch)
        } else {
            outcome
        };
        self.pending = None;
        match outcome {
            Ok(value) if pauses(&value, self.batch).next().is_some() => {
                self.pending = Some(value);
                self.status = "input_required";
            }
            Ok(value) => {
                self.status =
                    if value["execution"]["ok"] == false || value["status"] == "unavailable" {
                        "failed"
                    } else {
                        "completed"
                    };
                self.result = Some(format_mcp_tool_success(value, limit));
            }
            Err(reason) => {
                self.status = "failed";
                self.result = Some(tool_error_result(&reason));
            }
        }
    }
    fn cancel(&mut self, engine: &LinkEngine) {
        self.stop.store(true, Ordering::Release);
        self.abort.abort();
        if let Some(value) = self.pending.take() {
            for item in pauses(&value, self.batch) {
                engine.discard_task_pause(item["requestId"].as_str().unwrap());
            }
        }
        self.result = None;
        self.status = "cancelled";
        self.updated = chrono::Utc::now().to_rfc3339();
    }
}
impl Tasks {
    fn spawn(
        engine: &LinkEngine,
        id: String,
        owner: String,
        stop: Arc<AtomicBool>,
        name: &str,
        args: Value,
    ) -> Result<tokio::task::AbortHandle, String> {
        let mut worker = engine.clone();
        worker.activity = Some(Arc::new(crate::backup::activity(&worker.config.data_dir)?));
        worker.cancelled = stop;
        let tool = name.to_owned();
        let batch = name == "call" && args["calls"].is_array();
        Ok(tokio::spawn(async move {
            let valid = || super::subscriptions::identity(&worker).is_ok_and(|key| key == owner);
            let result = if valid() {
                dispatch_action(&worker, &tool, args).await
            } else {
                Err("Access changed".into())
            };
            let current = valid();
            let mut jobs = worker.gateway.tasks.0.lock().unwrap();
            if let Some(job) = jobs.get_mut(&id)
                && job.status == "working"
                && current
                && job.until > Instant::now()
            {
                job.finish(result, worker.config.max_result_bytes);
            } else {
                if let Ok(value) = result {
                    for item in pauses(&value, batch) {
                        worker.discard_task_pause(item["requestId"].as_str().unwrap());
                    }
                }
                if !current {
                    jobs.remove(&id);
                }
            }
        })
        .abort_handle())
    }
    pub fn start(&self, engine: &LinkEngine, name: &str, args: Value) -> Result<Value, String> {
        let owner = super::subscriptions::identity(engine)?;
        let mut map = self.0.lock().unwrap();
        map.retain(|_, job| {
            if job.until > Instant::now() {
                return true;
            }
            if !job.terminal() {
                job.cancel(engine)
            }
            false
        });
        let full = map.values().filter(|j| j.owner == owner).count() >= OWNER_LIMIT;
        if full || map.len() >= GLOBAL_LIMIT {
            let victim = map
                .iter()
                .filter(|(_, job)| job.terminal() && (!full || job.owner == owner))
                .min_by_key(|(_, job)| job.until)
                .map(|(id, _)| id.clone())
                .ok_or("Task capacity reached")?;
            map.remove(&victim);
        }
        let id = crate::ids::new_call_id();
        let stop = Arc::new(AtomicBool::new(false));
        let batch = name == "call" && args["calls"].is_array();
        let abort = Self::spawn(engine, id.clone(), owner.clone(), stop.clone(), name, args)?;
        let now = chrono::Utc::now().to_rfc3339();
        let job = Job {
            owner,
            created: now.clone(),
            updated: now,
            status: "working",
            batch,
            pending: None,
            result: None,
            abort,
            stop,
            until: Instant::now() + Duration::from_secs(600),
        };
        let reply = json!({"task":job.data(&id)});
        map.insert(id, job);
        Ok(reply)
    }
    pub fn action(
        &self,
        engine: &LinkEngine,
        method: &str,
        params: &Value,
    ) -> Result<Value, String> {
        let owner = super::subscriptions::identity(engine)?;
        let id = params["taskId"].as_str().ok_or("Missing taskId")?;
        let mut map = self.0.lock().unwrap();
        let job = map
            .get_mut(id)
            .filter(|j| j.owner == owner && j.until > Instant::now())
            .ok_or("Unknown task")?;
        if let Some(pause) = job.pause()
            && engine.actor.is_some()
            && pause["status"] == "approval-required"
        {
            if let Some(done) =
                engine.browser_result(pause["requestId"].as_str().ok_or("Invalid pause")?)
            {
                job.finish(Ok(done), engine.config.max_result_bytes);
            } else if method == "tasks/update" {
                return Err("Complete this approval in a separate reviewer session".into());
            }
        }
        match method {
            "tasks/cancel" if !job.terminal() => job.cancel(engine),
            "tasks/update" => {
                let responses = params["inputResponses"]
                    .as_object()
                    .ok_or("Missing inputResponses")?;
                if let Some(request) = job.pause().and_then(|p| p["requestId"].as_str())
                    && let Some(answer) = responses.get(request)
                {
                    if !matches!(
                        answer["action"].as_str(),
                        Some("accept" | "decline" | "cancel")
                    ) || answer.get("content").is_some_and(|v| !v.is_object())
                    {
                        return Err("Invalid elicitation answer".into());
                    }
                    let args = json!({"requestId":request,"response":answer});
                    job.abort =
                        Self::spawn(engine, id.into(), owner, job.stop.clone(), "resume", args)?;
                    job.status = "working";
                    job.updated = chrono::Utc::now().to_rfc3339();
                }
                return Ok(json!({}));
            }
            "tasks/result" => {
                if !job.terminal() {
                    return Err("Task has no completed result".into());
                }
                return job
                    .result
                    .clone()
                    .ok_or("Task has no completed result".into());
            }
            _ => {}
        }
        let mut data = job.data(id);
        if engine.actor.is_some()
            && job
                .pause()
                .is_some_and(|v| v["status"] == "approval-required")
        {
            data.as_object_mut().unwrap().remove("inputRequests");
            data["statusMessage"] = json!("Awaiting independent review");
        }
        Ok(data)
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
        let tools = if app.kind == "saved-mcp" && e.actor.is_none() {
            let Ok(tools) = e.saved_ui_tools(&app.id) else {
                continue;
            };
            tools
        } else {
            let Ok(m) = e.load_app_manifest(&app).await else {
                continue;
            };
            m.tools
        };
        for tool in tools {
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
                    e.connector_rpc(&app, "resources/read", params).await?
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

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn owner_capacity_recycles_only_terminal_tasks() {
        let dir = tempfile::tempdir().unwrap();
        let engine =
            LinkEngine::open_in_memory(crate::config::Config::load().with_data_dir(dir.path()))
                .unwrap();
        let tasks = &engine.gateway.tasks;
        let mut first = Value::Null;
        for i in 0..OWNER_LIMIT {
            let started = tasks
                .start(&engine, "execute", json!({"code":"return 1"}))
                .unwrap();
            if i == 0 {
                first = started["task"].clone();
            }
        }
        assert!(tasks.start(&engine, "execute", json!({})).is_err());
        tasks.action(&engine, "tasks/cancel", &first).unwrap();
        assert!(
            tasks
                .start(&engine, "execute", json!({"code":"return 2"}))
                .is_ok()
        );
        assert!(tasks.action(&engine, "tasks/get", &first).is_err());
    }
}
