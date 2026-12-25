#[path = "decisions.rs"]
mod decisions;
#[path = "review.rs"]
mod review;
use crate::builtin::builtin_tools;
use crate::builtin::skills::builtin_skills;
use crate::config::{ApprovalMode, Config};
use crate::connectors::{
    GraphQlConnectorConfig, McpConnectorConfig, OpenApiConnectorConfig,
    graphql::{call_graphql_tool, discover_graphql_tools},
    mcp_proxy::{discover_mcp_tools, resource_rpc},
    openapi::{call_openapi_tool, extract_openapi_operations, parse_openapi_spec},
};
use crate::crypto::{SecretHandleRegistry, Vault};
use crate::db::{
    AccountRecord, AppRecord, CommitRecord, Database, DeploymentRecord, ScheduleRecord, SourceFile,
    ToolCallRecord,
};
use crate::ids::{
    new_account_id, new_app_id, new_approval_id, new_call_id, new_commit_hash, new_deployment_id,
    new_elicitation_id, sha256_hex, slugify, validate_slug,
};
use crate::runtime::{
    AppManifest, AppToolContext, CodeModeBridge, DiscoveredProvider, DiscoveredRouter,
    DiscoveredTool, RecordedToolCall, ToolExecOutcome, evaluate_app_source, execute_app_tool,
    execute_code_mode,
};
use crate::schema::{
    first_line_summary, render_search_input, render_tool_signature, validate_and_apply_defaults,
};
use chrono::Utc;
pub(crate) use review::review_input;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};
use tokio::sync::{RwLock, mpsc, oneshot};

const APPROVAL_TTL_SECS: i64 = 15 * 60;
const SEARCH_PAGE_BYTE_BUDGET: usize = 25_000;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ResumeResponse {
    pub action: String, // "accept" | "decline" | "cancel"
    #[serde(default)]
    pub content: Option<Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PendingSummary {
    #[serde(default)]
    pub input: Value,
    #[serde(default)]
    pub schema: Value,
    #[serde(default)]
    pub target: String,
    pub request_id: String,
    pub status: String, // "approval-required" | "input-required"
    pub app: String,
    pub tool: String,
    pub message: String,
    pub expires_at: i64,
}

#[derive(Serialize, Deserialize)]
enum PendingKind {
    DirectCall {
        app_id: String,
        tool_name: String,
        input: Value,
        is_approval: bool,
        approved: bool,
        answers: Vec<Value>,
        deployment: Option<String>,
    },
    #[serde(skip)]
    CodeMode {
        deployment: Option<String>,
        answer_tx: oneshot::Sender<(ResumeResponse, Option<String>)>,
        next_rx: mpsc::Receiver<CodeModeStep>,
    },
}

impl PendingKind {
    fn deployment(&self) -> Option<&str> {
        match self {
            Self::DirectCall { deployment, .. } | Self::CodeMode { deployment, .. } => {
                deployment.as_deref()
            }
        }
    }
}

impl ResumeResponse {
    fn into_elicitation(self) -> Value {
        let content = if self.action == "accept" {
            self.content
        } else {
            None
        };
        json!({"action":self.action, "content":content.unwrap_or_else(|| json!({}))})
    }
}

#[derive(Serialize, Deserialize)]
struct PendingRequest {
    #[serde(default)]
    trace: String,
    #[serde(default)]
    profile: String,
    summary: PendingSummary,
    kind: PendingKind,
    busy: bool,
}

enum CodeModeStep {
    Paused {
        input: Value,
        request_id: String,
        status: String,
        app: String,
        tool: String,
        message: String,
        requested_schema: Value,
        deployment: Option<String>,
        answer_tx: oneshot::Sender<(ResumeResponse, Option<String>)>,
    },
    Completed(Value),
}

#[derive(Default)]
struct Finished(std::collections::VecDeque<(String, String)>);
impl Finished {
    fn insert(&mut self, id: String, reason: String) {
        if self.0.len() >= 1000 {
            self.0.pop_front();
        }
        self.0.push_back((id, reason));
    }
    fn get(&self, id: &str) -> Option<&String> {
        self.0.iter().rev().find(|(k, _)| k == id).map(|(_, v)| v)
    }
}

fn preview(mut v: Value) -> Value {
    review::mask_input(&mut v, "[REDACTED]");
    v
}

/// Keep argument names and types useful for diagnosis without retaining
/// credentials, URLs, source code or arbitrary argument values.
fn activity_input(input: &Value) -> String {
    let Some(fields) = input.as_object() else {
        return json!({"input":"[REDACTED]"}).to_string();
    };
    let mut summary = Map::new();
    for (name, value) in fields.iter().take(24) {
        if name.len() > 48
            || name.contains("__link_secret")
            || !name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'$'))
        {
            summary.insert("_hiddenField".into(), json!(true));
            continue;
        }
        let key = name.to_ascii_lowercase();
        let label = if [
            "password",
            "token",
            "secret",
            "authorization",
            "api_key",
            "apikey",
            "credential",
            "cookie",
            "key",
            "header",
        ]
        .iter()
        .any(|k| key.contains(k))
        {
            "[REDACTED]"
        } else {
            match value {
                Value::String(s) if s.contains("__link_secret") => "[REDACTED]",
                Value::String(_) => "string",
                Value::Bool(_) => "boolean",
                Value::Number(_) => "number",
                Value::Null => "null",
                Value::Object(_) => "object",
                Value::Array(_) => "array",
            }
        };
        summary.insert(name.clone(), json!(label));
    }
    if fields.len() > 24 {
        summary.insert("_omitted".into(), json!(fields.len() - 24));
    }
    Value::Object(summary).to_string()
}

// Upstream errors and JavaScript exceptions can contain arbitrary secret
// values. Record an actionable explanation from a fixed vocabulary.
fn activity_failure(error: &str) -> &'static str {
    match error.split(':').next().unwrap_or_default() {
        "UnknownTool" => "UnknownTool: check the path against the active catalog",
        "InvalidToolInput" => "InvalidToolInput: verify field names and types with describe",
        "AccountRequired" => "AccountRequired: link the required account",
        "RequirementMismatch" => "RequirementMismatch: check the linked provider",
        "AccountChoiceUnsupported" => "AccountChoiceUnsupported: use the linked account",
        _ if error.contains("NetworkRefused") => {
            "NetworkRefused: verify the account and provider host lists"
        }
        _ if error.contains("stack overflow") => "ExecutionFailure: script stack limit exceeded",
        _ if error.contains("timed out") => "ExecutionFailure: request timed out",
        _ if error.contains("read-only") || error.contains("readonly") => {
            "ExecutionFailure: write attempted in a read-only context"
        }
        _ if error.contains("blocked") || error.contains("denied") => {
            "AccessDenied: check the tool access policy"
        }
        _ => "ToolFailure: execution failed, see the original call response",
    }
}

#[derive(Clone)]
struct CachedAppCatalog {
    manifest: AppManifest,
    loaded_at: Instant,
}

#[derive(Clone)]
pub struct LinkEngine {
    pub(crate) deadline: crate::limits::Deadline,
    pub(crate) activity: Option<Arc<std::fs::File>>,
    pub(crate) cancelled: Arc<std::sync::atomic::AtomicBool>,
    pub(crate) scope: Option<crate::profiles::Scope>,
    pub(crate) actor: Option<crate::workspace::Actor>,
    pub(crate) audit: crate::audit::Context,
    pub(crate) operation_hosts: Option<std::collections::BTreeSet<String>>,
    pub(crate) pinned_deployment: Option<String>,
    pub config: Config,
    pub gateway: Arc<crate::gateway::Gateway>,
    pub db: Database,
    pub vault: Vault,
    workers: Arc<tokio::sync::Semaphore>,
    http_client: Arc<OnceLock<reqwest::Client>>,
    catalog_cache: Arc<RwLock<HashMap<String, CachedAppCatalog>>>,
    pending: Arc<Mutex<HashMap<String, PendingRequest>>>,
    finished_requests: Arc<Mutex<Finished>>, // request_id -> reason ("answered"|"expired"|"ended")
}

impl LinkEngine {
    /// Lazily construct the outbound HTTP/TLS client only when an outbound request is actually made.
    /// Avoids loading Mozilla WebPKI root certificates (~2-3 MB heap) at idle!
    pub(crate) async fn checked_http(&self, url: &str) -> Result<reqwest::Client, String> {
        crate::outbound::client(url, &self.config.private_hosts).await
    }
    pub(crate) async fn mcp_http(
        &self,
        cfg: &McpConnectorConfig,
    ) -> Result<reqwest::Client, String> {
        match cfg {
            McpConnectorConfig::Http { url, .. } => self.checked_http(url).await,
            McpConnectorConfig::Stdio { .. } if self.requires_isolated_stdio() => {
                Err("shared_stdio_requires_isolation".into())
            }
            McpConnectorConfig::Stdio { .. } => Ok(self.http().clone()),
        }
    }

    pub fn http(&self) -> &reqwest::Client {
        self.http_client.get_or_init(Self::outbound_client)
    }

    pub(crate) fn outbound_client() -> reqwest::Client {
        reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(60))
            .pool_max_idle_per_host(0)
            .user_agent(format!("link/{}", env!("CARGO_PKG_VERSION")))
            .build()
            .expect("failed to build reqwest client")
    }

    pub fn open(config: Config) -> Result<Self, String> {
        config
            .ensure_dirs()
            .map_err(|e| format!("Failed to create data directory: {e}"))?;
        let activity = Some(Arc::new(crate::backup::activity(&config.data_dir)?));
        let db = Database::open(&config.db_path()).map_err(|e| e.to_string())?;
        let (vault, _) = crate::keys::load(&config)?;

        let engine = Self {
            activity,
            deadline: Default::default(),
            audit: Default::default(),
            pinned_deployment: None,
            operation_hosts: None,
            actor: None,
            scope: None,
            cancelled: Default::default(),
            gateway: Arc::new(crate::gateway::Gateway {
                directory: crate::directory::load(&config)?,
                inbound: crate::gateway::inbound::load(&config)?,
                access: crate::gateway::access::read_token(&config)?,
                ..Default::default()
            }),
            config,
            db,
            vault,
            workers: Arc::new(tokio::sync::Semaphore::new(16)),
            http_client: Arc::new(OnceLock::new()),
            catalog_cache: Arc::new(RwLock::new(HashMap::new())),
            pending: Arc::new(Mutex::new(HashMap::new())),
            finished_requests: Default::default(),
        };
        engine.migrate_connectors()?;
        engine.init_profiles()?;
        engine.restore_decisions()?;
        engine.ensure_builtin_app()?;
        engine.init_search()?;
        engine.db.shrink_memory();
        crate::runtime::reclaim_allocator_memory();
        Ok(engine)
    }

    pub fn open_in_memory(config: Config) -> Result<Self, String> {
        config
            .ensure_dirs()
            .map_err(|e| format!("Failed to create data directory: {e}"))?;
        let db = Database::open_in_memory().map_err(|e| e.to_string())?;
        let (vault, _) = crate::keys::load(&config)?;

        let engine = Self {
            activity: None,
            deadline: Default::default(),
            audit: Default::default(),
            pinned_deployment: None,
            operation_hosts: None,
            actor: None,
            scope: None,
            cancelled: Default::default(),
            gateway: Arc::new(crate::gateway::Gateway {
                access: crate::gateway::access::read_token(&config)?,
                ..Default::default()
            }),
            config,
            db,
            vault,
            workers: Arc::new(tokio::sync::Semaphore::new(16)),
            http_client: Arc::new(OnceLock::new()),
            catalog_cache: Arc::new(RwLock::new(HashMap::new())),
            pending: Arc::new(Mutex::new(HashMap::new())),
            finished_requests: Default::default(),
        };
        engine.migrate_connectors()?;
        engine.init_profiles()?;
        engine.restore_decisions()?;
        engine.ensure_builtin_app()?;
        engine.init_search()?;
        engine.db.shrink_memory();
        crate::runtime::reclaim_allocator_memory();
        Ok(engine)
    }

    fn seal_config(&self, id: &str, raw: &str) -> Result<String, String> {
        let sealed = self
            .vault
            .encrypt(&format!("connector:{id}"), raw.as_bytes())
            .map_err(|_| "Cannot protect connector configuration")?;
        Ok(json!({"sealedV1":hex::encode(sealed)}).to_string())
    }

    pub(crate) fn connector_config<T: serde::de::DeserializeOwned>(
        &self,
        app: &AppRecord,
    ) -> Result<T, String> {
        let fail = "Cannot unlock connector configuration. Restore the matching profile key.";
        let envelope: Value = serde_json::from_str(&app.config_json).map_err(|_| fail)?;
        let bytes = hex::decode(envelope["sealedV1"].as_str().ok_or(fail)?).map_err(|_| fail)?;
        let plain = self
            .vault
            .decrypt(&format!("connector:{}", app.id), &bytes)
            .map_err(|_| fail)?;
        if self.actor.is_some() {
            let mut config: Value = serde_json::from_slice(&plain).map_err(|_| fail)?;
            if config["transport"] == "stdio" {
                return Err("A personal process cannot be used as a shared connector".into());
            }
            for field in ["headers", "defaultHeaders"] {
                if config[field].as_object().is_some_and(|h| !h.is_empty()) {
                    if self.resolved_links(&app.id)?.is_empty() {
                        return Err("AccountRequired: replace the private connector headers".into());
                    }
                    config[field] = json!({});
                }
            }
            return serde_json::from_value(config).map_err(|_| fail.to_string());
        }
        serde_json::from_slice(&plain).map_err(|_| fail.to_string())
    }

    fn migrate_connectors(&self) -> Result<(), String> {
        let apps = self.db.list_apps().map_err(|e| e.to_string())?;
        let mut changes = Vec::new();
        for app in apps
            .iter()
            .filter(|a| matches!(a.kind.as_str(), "graphql" | "mcp" | "openapi"))
        {
            let config: Value = serde_json::from_str(&app.config_json)
                .map_err(|_| "Invalid legacy connector, restore the profile backup")?;
            if config.get("sealedV1").is_some() {
                continue;
            }
            let valid = match app.kind.as_str() {
                "mcp" => serde_json::from_value::<McpConnectorConfig>(config).is_ok(),
                "graphql" => serde_json::from_value::<GraphQlConnectorConfig>(config).is_ok(),
                _ => serde_json::from_value::<OpenApiConnectorConfig>(config).is_ok(),
            };
            if !valid {
                return Err("Invalid legacy connector. Profile left unchanged.".into());
            }
            changes.push((app, self.seal_config(&app.id, &app.config_json)?));
        }
        if changes.is_empty() {
            return Ok(());
        }
        let mut db = self.db.lock();
        db.execute_batch("PRAGMA secure_delete=ON")
            .map_err(|e| e.to_string())?;
        let tx = db.transaction().map_err(|e| e.to_string())?;
        for (app, sealed) in changes {
            if tx
                .execute(
                    "UPDATE apps SET config_json=? WHERE id=? AND config_json=?",
                    rusqlite::params![sealed, app.id, app.config_json],
                )
                .map_err(|e| e.to_string())?
                != 1
            {
                return Err("Connector changed during migration".into());
            }
        }
        tx.commit().map_err(|e| e.to_string())?;
        db.execute_batch("PRAGMA wal_checkpoint(TRUNCATE)")
            .map_err(|e| e.to_string())?;
        Ok(())
    }
    fn ensure_builtin_app(&self) -> Result<(), String> {
        if self
            .db
            .get_app("link")
            .map_err(|e| e.to_string())?
            .is_some()
        {
            return Ok(());
        }
        let now = Utc::now().to_rfc3339();
        let app = AppRecord {
            id: "app_link_builtin".to_string(),
            slug: "link".to_string(),
            name: "Link".to_string(),
            kind: "builtin".to_string(),
            active_deployment: Some("dpl_link_builtin".to_string()),
            head_commit: None,
            config_json: "{}".to_string(),
            requirements_json: "{}".to_string(),
            created_at: now.clone(),
            updated_at: now,
        };
        self.db.insert_app(&app).map_err(|e| e.to_string())?;
        Ok(())
    }

    pub async fn invalidate_app_cache(&self, app_id: &str) {
        self.catalog_cache.write().await.remove(app_id);
    }

    // ==================== APP LIFECYCLE ====================

    pub async fn create_app(
        &self,
        name: &str,
        slug_opt: Option<&str>,
        files: Vec<SourceFile>,
        deploy_now: bool,
    ) -> Result<Value, String> {
        if name.trim().is_empty() {
            return Err("App name cannot be empty".to_string());
        }
        if !files.iter().any(|f| {
            matches!(
                f.path.trim_start_matches("./"),
                "index.ts" | "index.js" | "src/index.ts" | "src/index.js"
            )
        }) {
            return Err("App source must include a root index.ts or index.js".to_string());
        }

        let slug = self.allocate_unique_slug(slug_opt.unwrap_or(name))?;
        let app_id = new_app_id();
        let now = Utc::now().to_rfc3339();

        let file_pairs: Vec<(String, String)> = files
            .iter()
            .map(|f| (f.path.clone(), f.content.clone()))
            .collect();
        let commit_hash = new_commit_hash(&file_pairs, None, "Initial commit");

        let app = AppRecord {
            id: app_id.clone(),
            slug: slug.clone(),
            name: name.trim().to_string(),
            kind: "script".to_string(),
            active_deployment: None,
            head_commit: Some(commit_hash.clone()),
            config_json: "{}".to_string(),
            requirements_json: "{}".to_string(),
            created_at: now.clone(),
            updated_at: now.clone(),
        };
        self.db.insert_app(&app).map_err(|e| e.to_string())?;

        let commit = CommitRecord {
            hash: commit_hash.clone(),
            app_id: app_id.clone(),
            parent: None,
            message: "Initial commit".to_string(),
            files_json: serde_json::to_string(&files).map_err(|e| e.to_string())?,
            created_at: now,
        };
        self.db.insert_commit(&commit).map_err(|e| e.to_string())?;

        if deploy_now {
            match self
                .deploy_app(&app_id, Some(&commit_hash), None, None)
                .await
            {
                Ok(dep) => return Ok(dep),
                Err(e) => {
                    return Err(format!(
                        "App {app_id} created (commit {commit_hash}), but initial deploy failed: {e}"
                    ));
                }
            }
        }

        Ok(json!({
            "id": app_id,
            "slug": slug,
            "name": name.trim(),
            "kind": "script",
            "headCommit": commit_hash,
            "activeDeployment": Value::Null,
        }))
    }

    pub async fn commit_app(
        &self,
        id_or_slug: &str,
        files: Vec<SourceFile>,
        message: &str,
        expected_head: Option<&str>,
    ) -> Result<Value, String> {
        let app = self
            .db
            .get_app(id_or_slug)
            .map_err(|e| e.to_string())?
            .ok_or_else(|| format!("App '{id_or_slug}' not found"))?;
        crate::packages::enforce_immutable(&app)?;
        if app.kind != "script" {
            return Err(format!(
                "App '{}' is of kind '{}' and does not support source commits",
                app.slug, app.kind
            ));
        }
        if let Some(exp) = expected_head
            && app.head_commit.as_deref() != Some(exp)
        {
            return Err(format!(
                "Conflict: expected head commit '{exp}', but current head is '{:?}'",
                app.head_commit
            ));
        }
        let prev_files = self.db.get_active_source_files(&app).unwrap_or_default();
        let new_paths: HashSet<&str> = files.iter().map(|f| f.path.as_str()).collect();
        let removed: Vec<String> = prev_files
            .iter()
            .filter(|f| !new_paths.contains(f.path.as_str()))
            .map(|f| f.path.clone())
            .collect();

        let pairs: Vec<(String, String)> = files
            .iter()
            .map(|f| (f.path.clone(), f.content.clone()))
            .collect();
        let commit_hash = new_commit_hash(&pairs, app.head_commit.as_deref(), message);
        let now = Utc::now().to_rfc3339();

        let commit = CommitRecord {
            hash: commit_hash.clone(),
            app_id: app.id.clone(),
            parent: app.head_commit.clone(),
            message: message.to_string(),
            files_json: serde_json::to_string(&files).map_err(|e| e.to_string())?,
            created_at: now,
        };
        self.db.insert_commit(&commit).map_err(|e| e.to_string())?;
        self.db
            .update_app_state(&app.id, Some(&commit_hash), None, None, None)
            .map_err(|e| e.to_string())?;

        Ok(json!({
            "app": app.id,
            "commit": commit_hash,
            "removedCount": removed.len(),
            "removed": removed.into_iter().take(100).collect::<Vec<_>>(),
        }))
    }

    pub async fn deploy_app(
        &self,
        id_or_slug: &str,
        commit_opt: Option<&str>,
        files_opt: Option<Vec<SourceFile>>,
        message_opt: Option<&str>,
    ) -> Result<Value, String> {
        let app = self
            .db
            .get_app(id_or_slug)
            .map_err(|e| e.to_string())?
            .ok_or_else(|| format!("App '{id_or_slug}' not found"))?;
        crate::packages::enforce_immutable(&app)?;
        if app.kind != "script" {
            return Err(format!(
                "App '{}' is of kind '{}' and does not require script deploy",
                app.slug, app.kind
            ));
        }

        let target_commit = if let Some(files) = files_opt {
            let committed = self
                .commit_app(&app.id, files, message_opt.unwrap_or("Deploy"), None)
                .await?;
            committed["commit"].as_str().unwrap_or_default().to_string()
        } else if let Some(c) = commit_opt {
            c.to_string()
        } else {
            app.head_commit
                .clone()
                .ok_or_else(|| "App has no commits to deploy".to_string())?
        };

        let commit = self
            .db
            .get_commit(&app.id, &target_commit)
            .map_err(|e| e.to_string())?
            .ok_or_else(|| format!("Commit '{target_commit}' not found for app '{}'", app.id))?;
        let files: Vec<SourceFile> =
            serde_json::from_str(&commit.files_json).map_err(|e| e.to_string())?;

        let mem_limit = self.config.js_memory_limit_bytes;
        let files_clone = files.clone();
        let eval_res =
            tokio::task::spawn_blocking(move || evaluate_app_source(&files_clone, mem_limit))
                .await
                .map_err(|e| format!("Build task panicked: {e}"))?;

        let dep_id = new_deployment_id();
        let now = Utc::now().to_rfc3339();

        let manifest = match eval_res.and_then(|m| {
            crate::skill_catalog::manifest_entries(&app.slug, &m)?;
            Ok(m)
        }) {
            Ok(m) => m,
            Err(err_msg) => {
                let _ = self.db.insert_deployment(&DeploymentRecord {
                    id: dep_id,
                    app_id: app.id.clone(),
                    commit_hash: target_commit,
                    status: "failed".to_string(),
                    error: Some(err_msg.clone()),
                    created_at: now,
                });
                return Err(format!(
                    "Deploy build failed (active version unchanged): {err_msg}"
                ));
            }
        };

        self.db
            .activate_deployment(
                &DeploymentRecord {
                    id: dep_id.clone(),
                    app_id: app.id.clone(),
                    commit_hash: target_commit.clone(),
                    status: "active".to_owned(),
                    error: None,
                    created_at: now,
                },
                &manifest,
                true,
            )
            .map_err(|e| e.to_string())?;

        self.publish_catalog(&app.id, &manifest.tools)?;
        self.catalog_cache.write().await.insert(
            app.id.clone(),
            CachedAppCatalog {
                manifest: manifest.clone(),
                loaded_at: Instant::now(),
            },
        );

        Ok(json!({
            "id": app.id,
            "slug": app.slug,
            "name": app.name,
            "deployment": dep_id,
            "commit": target_commit,
            "toolsCount": manifest.tools.len(),
            "providersCount": manifest.providers.len(),
            "skillsCount": manifest.skills.len(),
            "schedulesCount": manifest.schedules.len(),
        }))
    }

    pub async fn rollback_app(&self, id_or_slug: &str, dep_id: &str) -> Result<Value, String> {
        let app = self
            .db
            .get_app(id_or_slug)
            .map_err(|e| e.to_string())?
            .ok_or_else(|| format!("App '{id_or_slug}' not found"))?;
        crate::packages::enforce_immutable(&app)?;
        let dep = self
            .db
            .get_deployment(dep_id)
            .map_err(|e| e.to_string())?
            .ok_or_else(|| format!("Deployment '{dep_id}' not found"))?;
        if dep.app_id != app.id {
            return Err(format!(
                "Deployment '{dep_id}' does not belong to app '{}'",
                app.id
            ));
        }
        if dep.status == "failed" {
            return Err("Cannot activate a failed deployment".to_string());
        }
        let commit = self
            .db
            .get_commit(&app.id, &dep.commit_hash)
            .map_err(|e| e.to_string())?
            .ok_or("Missing deployment source")?;
        let files: Vec<SourceFile> =
            serde_json::from_str(&commit.files_json).map_err(|e| e.to_string())?;
        let limit = self.config.js_memory_limit_bytes;
        let manifest = tokio::task::spawn_blocking(move || evaluate_app_source(&files, limit))
            .await
            .map_err(|e| format!("Rollback build failed: {e}"))??;
        crate::skill_catalog::manifest_entries(&app.slug, &manifest)?;
        self.db
            .activate_deployment(&dep, &manifest, false)
            .map_err(|e| e.to_string())?;
        self.publish_catalog(&app.id, &manifest.tools)?;
        self.catalog_cache.write().await.insert(
            app.id.clone(),
            CachedAppCatalog {
                manifest,
                loaded_at: Instant::now(),
            },
        );
        Ok(json!({
            "id": app.id,
            "slug": app.slug,
            "activeDeployment": dep.id,
            "commit": dep.commit_hash,
        }))
    }

    pub async fn copy_app(&self, id_or_slug: &str, new_name: &str) -> Result<Value, String> {
        let app = self
            .db
            .get_app(id_or_slug)
            .map_err(|e| e.to_string())?
            .ok_or_else(|| format!("App '{id_or_slug}' not found"))?;
        crate::packages::enforce_immutable(&app)?;
        let files = self
            .db
            .get_head_source_files(&app)
            .map_err(|e| e.to_string())?;
        if files.is_empty() {
            return Err("Source app has no source files to copy".to_string());
        }
        self.create_app(new_name, None, files, true).await
    }

    pub async fn delete_app(&self, id_or_slug: &str) -> Result<Value, String> {
        let app = self
            .db
            .get_app(id_or_slug)
            .map_err(|e| e.to_string())?
            .ok_or_else(|| format!("App '{id_or_slug}' not found"))?;
        crate::packages::enforce_immutable(&app)?;
        if app.kind == "builtin" {
            return Err("Cannot delete the built-in Link app".to_string());
        }
        self.db.delete_app(&app.id).map_err(|e| e.to_string())?;
        self.gateway.auth.changed();
        self.invalidate_app_cache(&app.id).await;
        // Each member or collection has a separate SHA-256 state ID. Match
        // only SQLite files for this app, including sidecars left after a crash.
        let prefix = format!("{}.", app.id);
        let entries = std::fs::read_dir(self.config.app_db_dir())
            .map_err(|e| format!("App deleted, cannot list its databases: {e}"))?;
        for entry in entries {
            let entry = entry.map_err(|e| format!("App deleted, database cleanup failed: {e}"))?;
            let name = entry.file_name();
            let Some(rest) = name.to_str().and_then(|s| s.strip_prefix(&prefix)) else {
                continue;
            };
            let db = rest
                .strip_suffix("-wal")
                .or_else(|| rest.strip_suffix("-shm"))
                .unwrap_or(rest);
            if db == "db"
                || db.strip_suffix(".db").is_some_and(|hash| {
                    hash.len() == 64 && hash.bytes().all(|b| b.is_ascii_hexdigit())
                })
            {
                match std::fs::remove_file(entry.path()) {
                    Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                        return Err(format!("App deleted, database cleanup failed: {e}"));
                    }
                    _ => {}
                }
            }
        }
        Ok(json!({ "deleted": app.id, "slug": app.slug }))
    }

    fn publish_catalog(&self, id: &str, tools: &[DiscoveredTool]) -> Result<(), String> {
        let serialized = self.seal_config(
            id,
            &serde_json::to_string(tools).map_err(|e| e.to_string())?,
        )?;
        let app = self
            .db
            .get_app(id)
            .map_err(|e| e.to_string())?
            .ok_or("Unknown app")?;
        let labels = self.account_labels_for_app(id).join(" ");
        let mut db = self.db.lock();
        let tx = db.transaction().map_err(|e| e.to_string())?;
        tx.execute(
            "INSERT OR REPLACE INTO native_catalog(app_id,tools) VALUES(?,?)",
            rusqlite::params![id, serialized],
        )
        .map_err(|e| e.to_string())?;
        crate::search_index::replace(&tx, &app.slug, &app.name, &labels, tools)
            .map_err(|e| e.to_string())?;
        tx.commit().map_err(|e| e.to_string())?;
        self.gateway.auth.changed();
        Ok(())
    }
    pub(crate) fn native_tools(
        &self,
        app: &AppRecord,
    ) -> Result<Option<Vec<DiscoveredTool>>, String> {
        use rusqlite::OptionalExtension;
        let saved = self
            .db
            .lock()
            .query_row(
                "SELECT tools FROM native_catalog WHERE app_id=?",
                [&app.id],
                |r| r.get::<_, String>(0),
            )
            .optional()
            .map_err(|e| e.to_string())?;
        saved
            .map(|config_json| {
                self.connector_config(&AppRecord {
                    config_json,
                    ..app.clone()
                })
            })
            .transpose()
    }
    pub(crate) async fn refresh_native(&self, app: &AppRecord) -> Result<Value, String> {
        let tools = match app.kind.as_str() {
            "mcp" => {
                let cfg = self.connector_config(app)?;
                discover_mcp_tools(
                    &self.mcp_http(&cfg).await?,
                    &cfg,
                    &self.config.data_dir,
                    &HashMap::new(),
                )
                .await?
            }
            "graphql" => {
                let cfg: GraphQlConnectorConfig = self.connector_config(app)?;
                discover_graphql_tools(
                    &self.checked_http(&cfg.endpoint).await?,
                    &cfg.endpoint,
                    &cfg.headers,
                )
                .await?
            }
            _ => self.load_app_manifest(app).await?.tools,
        };
        if tools.is_empty() && self.native_tools(app)?.is_some_and(|t| !t.is_empty()) {
            return Err("empty_catalog_previous_preserved".into());
        }
        self.publish_catalog(&app.id, &tools)?;
        self.invalidate_app_cache(&app.id).await;
        Ok(json!({"address":format!("tools.{}",app.slug),"toolCount":tools.len()}))
    }
    // ==================== CONNECTOR IMPORTS ====================

    pub async fn import_mcp_app(
        &self,
        name: &str,
        slug_opt: Option<&str>,
        cfg: McpConnectorConfig,
    ) -> Result<Value, String> {
        // Verify connectivity & discover tools immediately
        let discovered = discover_mcp_tools(
            &self.mcp_http(&cfg).await?,
            &cfg,
            &self.config.data_dir,
            &HashMap::new(),
        )
        .await?;
        let slug = self.allocate_unique_slug(slug_opt.unwrap_or(name))?;
        let app_id = new_app_id();
        let dep_id = new_deployment_id();
        let now = Utc::now().to_rfc3339();
        let config_json = self.seal_config(
            &app_id,
            &serde_json::to_string(&cfg).map_err(|e| e.to_string())?,
        )?;

        let app = AppRecord {
            id: app_id.clone(),
            slug: slug.clone(),
            name: name.trim().to_string(),
            kind: "mcp".to_string(),
            active_deployment: Some(dep_id.clone()),
            head_commit: None,
            config_json,
            requirements_json: "[]".to_string(),
            created_at: now.clone(),
            updated_at: now,
        };
        self.db.insert_app(&app).map_err(|e| e.to_string())?;

        self.publish_catalog(&app_id, &discovered)?;
        self.catalog_cache.write().await.insert(
            app_id.clone(),
            CachedAppCatalog {
                manifest: AppManifest {
                    tools: discovered.clone(),
                    ..Default::default()
                },
                loaded_at: Instant::now(),
            },
        );

        Ok(json!({
            "id": app_id,
            "slug": slug,
            "name": name.trim(),
            "kind": "mcp",
            "toolsCount": discovered.len(),
            "tools": discovered.iter().map(|t| t.name.clone()).collect::<Vec<_>>(),
        }))
    }

    pub async fn import_openapi_app(
        &self,
        name: &str,
        slug_opt: Option<&str>,
        spec_raw: &str,
        base_url_override: Option<&str>,
        default_headers: HashMap<String, String>,
    ) -> Result<Value, String> {
        self.import_openapi_with_auth(
            name,
            slug_opt,
            spec_raw,
            base_url_override,
            default_headers,
            Default::default(),
        )
        .await
    }

    pub(crate) async fn import_openapi_with_auth(
        &self,
        name: &str,
        slug_opt: Option<&str>,
        spec_raw: &str,
        base_url_override: Option<&str>,
        default_headers: HashMap<String, String>,
        auth: crate::connectors::openapi::OpenApiAuth,
    ) -> Result<Value, String> {
        auth.validate()?;
        let (base_url, spec_json) = parse_openapi_spec(spec_raw, base_url_override)?;
        self.checked_http(&base_url).await?;
        let ops = extract_openapi_operations(&spec_json)?;
        let tools: Vec<DiscoveredTool> = ops.into_iter().map(|o| o.tool).collect();

        let slug = self.allocate_unique_slug(slug_opt.unwrap_or(name))?;
        let app_id = new_app_id();
        let dep_id = new_deployment_id();
        let now = Utc::now().to_rfc3339();

        let cfg = OpenApiConnectorConfig {
            base_url: base_url.clone(),
            spec_json,
            default_headers,
            auth_header: auth.auth_header,
            auth_prefix: auth.auth_prefix,
        };
        let app = AppRecord {
            id: app_id.clone(),
            slug: slug.clone(),
            name: name.trim().to_string(),
            kind: "openapi".to_string(),
            active_deployment: Some(dep_id),
            head_commit: None,
            config_json: self.seal_config(
                &app_id,
                &serde_json::to_string(&cfg).map_err(|e| e.to_string())?,
            )?,
            requirements_json: "[]".to_string(),
            created_at: now.clone(),
            updated_at: now,
        };
        self.db.insert_app(&app).map_err(|e| e.to_string())?;

        self.publish_catalog(&app_id, &tools)?;
        self.catalog_cache.write().await.insert(
            app_id.clone(),
            CachedAppCatalog {
                manifest: AppManifest {
                    tools: tools.clone(),
                    ..Default::default()
                },
                loaded_at: Instant::now(),
            },
        );

        Ok(json!({
            "id": app_id,
            "slug": slug,
            "name": name.trim(),
            "kind": "openapi",
            "baseUrl": url::Url::parse(&base_url).ok().map(|u|u.origin().ascii_serialization()),
            "toolsCount": tools.len(),
        }))
    }

    pub async fn import_graphql_app(
        &self,
        name: &str,
        slug_opt: Option<&str>,
        endpoint: &str,
        headers: HashMap<String, String>,
    ) -> Result<Value, String> {
        let tools =
            discover_graphql_tools(&self.checked_http(endpoint).await?, endpoint, &headers).await?;
        let slug = self.allocate_unique_slug(slug_opt.unwrap_or(name))?;
        let app_id = new_app_id();
        let dep_id = new_deployment_id();
        let now = Utc::now().to_rfc3339();

        let cfg = GraphQlConnectorConfig {
            endpoint: endpoint.to_string(),
            headers,
            cached_tools: tools.clone(),
        };
        let app = AppRecord {
            id: app_id.clone(),
            slug: slug.clone(),
            name: name.trim().to_string(),
            kind: "graphql".to_string(),
            active_deployment: Some(dep_id),
            head_commit: None,
            config_json: self.seal_config(
                &app_id,
                &serde_json::to_string(&cfg).map_err(|e| e.to_string())?,
            )?,
            requirements_json: "[]".to_string(),
            created_at: now.clone(),
            updated_at: now,
        };
        self.db.insert_app(&app).map_err(|e| e.to_string())?;

        self.publish_catalog(&app_id, &tools)?;
        self.catalog_cache.write().await.insert(
            app_id.clone(),
            CachedAppCatalog {
                manifest: AppManifest {
                    tools: tools.clone(),
                    ..Default::default()
                },
                loaded_at: Instant::now(),
            },
        );

        Ok(json!({
            "id": app_id,
            "slug": slug,
            "name": name.trim(),
            "kind": "graphql",
            "endpoint": url::Url::parse(endpoint).ok().map(|u|u.origin().ascii_serialization()),
            "toolsCount": tools.len(),
        }))
    }

    // ==================== ACCOUNTS & CREDENTIALS ====================

    pub async fn add_account(
        &self,
        provider_id: &str,
        method: &str,
        label: &str,
        fields: Value,
        hosts: Option<Vec<String>>,
    ) -> Result<Value, String> {
        let acc_id = new_account_id();
        let now = Utc::now().to_rfc3339();
        let resolved_hosts = hosts.unwrap_or_else(|| {
            self.db
                .get_provider(provider_id)
                .ok()
                .flatten()
                .and_then(|p| serde_json::from_str::<Vec<String>>(&p.hosts_json).ok())
                .unwrap_or_default()
        });
        let plaintext = serde_json::to_vec(&fields).map_err(|e| e.to_string())?;
        let encrypted = self
            .vault
            .encrypt(&acc_id, &plaintext)
            .map_err(|e| e.to_string())?;

        let rec = AccountRecord {
            id: acc_id.clone(),
            provider_id: provider_id.to_string(),
            method: method.to_string(),
            label: label.to_string(),
            hosts_json: serde_json::to_string(&resolved_hosts).unwrap_or_else(|_| "[]".to_string()),
            encrypted_credentials: encrypted,
            created_at: now.clone(),
            updated_at: now,
        };
        self.db.insert_account(&rec).map_err(|e| e.to_string())?;
        Ok(json!({
            "id": acc_id,
            "provider": provider_id,
            "method": method,
            "label": label,
            "hosts": resolved_hosts,
        }))
    }

    pub async fn link_account_to_app(
        &self,
        app_id_or_slug: &str,
        scope: &str,
        requirement: &str,
        account_id: &str,
    ) -> Result<Value, String> {
        let app = self
            .db
            .get_app(app_id_or_slug)
            .map_err(|e| e.to_string())?
            .ok_or_else(|| format!("App '{app_id_or_slug}' not found"))?;
        let acc = self
            .db
            .get_account(account_id)
            .map_err(|e| e.to_string())?
            .ok_or_else(|| format!("Account '{account_id}' not found"))?;
        let providers: Vec<DiscoveredProvider> =
            serde_json::from_str(&app.requirements_json).unwrap_or_default();
        let req_slot = providers
            .iter()
            .find(|p| p.requirement == requirement && p.scope == scope);
        if let Some(slot) = req_slot
            && slot.provider_id != acc.provider_id
        {
            return Err(format!(
                "RequirementMismatch: slot '{scope}.{requirement}' expects provider '{}', but account '{}' belongs to '{}'",
                slot.provider_id, acc.id, acc.provider_id
            ));
        }
        if self
            .db
            .lock()
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM account_custody WHERE account=? AND kind<>'shared')",
                [account_id],
                |r| r.get::<_, bool>(0),
            )
            .map_err(|_| "Account unavailable")?
        {
            return Err("Use a dedicated owner account".into());
        }
        let many = req_slot.map(|p| p.many).unwrap_or(false);

        self.db
            .link_account(&app.id, scope, requirement, account_id, many)
            .map_err(|e| e.to_string())?;
        if let Some(tools) = self.native_tools(&app)? {
            self.publish_catalog(&app.id, &tools)?;
        }
        self.invalidate_app_cache(&app.id).await;
        Ok(json!({
            "app": app.id,
            "scope": scope,
            "requirement": requirement,
            "account": account_id,
        }))
    }

    pub async fn unlink_account_from_app(
        &self,
        app_id_or_slug: &str,
        scope: &str,
        requirement: &str,
        account_id: &str,
    ) -> Result<Value, String> {
        let app = self
            .db
            .get_app(app_id_or_slug)
            .map_err(|e| e.to_string())?
            .ok_or_else(|| format!("App '{app_id_or_slug}' not found"))?;
        self.db
            .unlink_account(&app.id, scope, requirement, account_id)
            .map_err(|e| e.to_string())?;
        if let Some(tools) = self.native_tools(&app)? {
            self.publish_catalog(&app.id, &tools)?;
        }
        self.invalidate_app_cache(&app.id).await;
        Ok(json!({ "unlinked": true }))
    }

    pub async fn delete_account(&self, account_id: &str) -> Result<Value, String> {
        let affected_apps = self
            .db
            .list_apps_linked_to_account(account_id)
            .unwrap_or_default();
        self.db
            .delete_account(account_id)
            .map_err(|e| e.to_string())?;
        for app_id in affected_apps {
            if let Some(app) = self.db.get_app(&app_id).map_err(|e| e.to_string())?
                && let Some(tools) = self.native_tools(&app)?
            {
                self.publish_catalog(&app.id, &tools)?;
            }
            self.invalidate_app_cache(&app_id).await;
        }
        Ok(json!({ "deleted": account_id }))
    }

    pub fn list_accounts_redacted(
        &self,
        provider_filter: Option<&str>,
    ) -> Result<Vec<Value>, String> {
        let accs = self
            .db
            .list_accounts(provider_filter)
            .map_err(|e| e.to_string())?;
        Ok(accs
            .into_iter()
            .map(|a| {
                let hosts: Vec<String> = serde_json::from_str(&a.hosts_json).unwrap_or_default();
                json!({
                    "id": a.id,
                    "provider": a.provider_id,
                    "method": a.method,
                    "label": a.label,
                    "hosts": hosts,
                    "createdAt": a.created_at,
                })
            })
            .collect())
    }

    // ==================== CATALOG & MANIFEST LOADING ====================

    pub async fn load_app_manifest(&self, app: &AppRecord) -> Result<AppManifest, String> {
        self.load_app_manifest_opts(app, true).await
    }

    pub async fn load_app_manifest_opts(
        &self,
        app: &AppRecord,
        offload_blocking: bool,
    ) -> Result<AppManifest, String> {
        if app.kind == "saved-mcp" {
            return Ok(AppManifest {
                tools: if self.actor.is_some() {
                    self.member_tools(app).await?
                } else {
                    self.saved_tools(&app.id, true)?
                },
                ..Default::default()
            });
        }
        if app.kind == "builtin" {
            return Ok(AppManifest {
                tools: builtin_tools()
                    .into_iter()
                    .chain(crate::gateway::builtins())
                    .collect(),
                routers: vec![
                    DiscoveredRouter {
                        path: "apps".into(),
                        title: Some("Apps".into()),
                        description: Some(
                            "Create, deploy, inspect, rollback, and import apps.".into(),
                        ),
                        instructions: None,
                    },
                    DiscoveredRouter {
                        path: "accounts".into(),
                        title: Some("Accounts".into()),
                        description: Some(
                            "Inspect and link saved downstream service accounts.".into(),
                        ),
                        instructions: None,
                    },
                ],
                providers: Vec::new(),
                skills: builtin_skills(),
                schedules: Vec::new(),
            });
        }

        if let Some(cached) = self.catalog_cache.read().await.get(&app.id)
            && cached.loaded_at.elapsed() < Duration::from_secs(300)
        {
            return Ok(cached.manifest.clone());
        }

        if matches!(app.kind.as_str(), "mcp" | "graphql" | "openapi")
            && let Some(tools) = self.native_tools(app)?
        {
            let manifest = AppManifest {
                tools,
                ..Default::default()
            };
            self.catalog_cache.write().await.insert(
                app.id.clone(),
                CachedAppCatalog {
                    manifest: manifest.clone(),
                    loaded_at: Instant::now(),
                },
            );
            return Ok(manifest);
        }
        let manifest = match app.kind.as_str() {
            "script" => {
                let files = self
                    .db
                    .get_active_source_files(app)
                    .map_err(|e| e.to_string())?;
                if files.is_empty() {
                    return Err("App has no deployed source".to_string());
                }
                let mem = self.config.js_memory_limit_bytes;
                if offload_blocking {
                    tokio::task::spawn_blocking(move || evaluate_app_source(&files, mem))
                        .await
                        .map_err(|e| e.to_string())??
                } else {
                    evaluate_app_source(&files, mem)?
                }
            }
            "mcp" => {
                let cfg: McpConnectorConfig = self.connector_config(app)?;
                let tools = discover_mcp_tools(
                    &self.mcp_http(&cfg).await?,
                    &cfg,
                    &self.config.data_dir,
                    &HashMap::new(),
                )
                .await?;
                AppManifest {
                    tools,
                    ..Default::default()
                }
            }
            "openapi" => {
                let cfg: OpenApiConnectorConfig = self.connector_config(app)?;
                let ops = extract_openapi_operations(&cfg.spec_json)?;
                AppManifest {
                    tools: ops.into_iter().map(|o| o.tool).collect(),
                    ..Default::default()
                }
            }
            "graphql" => {
                let cfg: GraphQlConnectorConfig = self.connector_config(app)?;
                let tools = if cfg.has_argument_types() {
                    cfg.cached_tools
                } else {
                    discover_graphql_tools(
                        &self.checked_http(&cfg.endpoint).await?,
                        &cfg.endpoint,
                        &cfg.headers,
                    )
                    .await?
                };
                AppManifest {
                    tools,
                    ..Default::default()
                }
            }
            other => return Err(format!("Unknown app kind '{other}'")),
        };

        if self.native_tools(app)?.is_none() {
            self.publish_catalog(&app.id, &manifest.tools)?;
        }
        self.catalog_cache.write().await.insert(
            app.id.clone(),
            CachedAppCatalog {
                manifest: manifest.clone(),
                loaded_at: Instant::now(),
            },
        );
        Ok(manifest)
    }

    // ==================== MCP TOOL 1: SKILLS ====================

    pub(crate) async fn app_skill_data(&self, args: Value) -> Result<Value, String> {
        let mut args = args;
        if args.get("name").and_then(Value::as_str) == Some("execute") && args.get("app").is_none()
        {
            args["app"] = json!("link");
            args["name"] = json!("code-mode");
        }
        let app_filter = args.get("app").and_then(|v| v.as_str());
        let name_filter = args.get("name").and_then(|v| v.as_str());
        let file_filter = args.get("file").and_then(|v| v.as_str());

        let apps = self
            .db
            .list_apps()
            .map_err(|e| e.to_string())?
            .into_iter()
            .filter(|a| self.app_skills(a))
            .collect::<Vec<_>>();

        // Read single skill or file
        if let Some(skill_name) = name_filter {
            let app_slug = app_filter
                .ok_or_else(|| "skills: 'app' is required when 'name' is specified".to_string())?;
            let normalized_slug = if app_slug == "executor" {
                "link"
            } else {
                app_slug
            };
            if !self.skill_allowed(normalized_slug, skill_name) {
                return Err("Skill not found".into());
            }
            let app = apps
                .iter()
                .find(|a| a.slug == normalized_slug)
                .ok_or_else(|| format!("App '{app_slug}' not found"))?;
            if app.kind == "saved-mcp" {
                return Err(format!(
                    "Skill '{skill_name}' not found in app '{app_slug}'"
                ));
            }
            let manifest = self.load_app_manifest(app).await?;
            let version = app
                .active_deployment
                .clone()
                .unwrap_or_else(|| "dpl_builtin".to_string());

            // Legacy app reads use a raw SHA-256; the combined catalog pins
            // the whole bundle, including resources and frontmatter.
            let check_revision = |legacy: &str| -> Result<(), String> {
                if let Some(expected) = args["revision"].as_str()
                    && expected != legacy
                    && !crate::skill_catalog::manifest_entries(&app.slug, &manifest)?
                        .iter()
                        .any(|(entry, _)| entry.name == skill_name && entry.revision == expected)
                {
                    return Err("Stale skill revision. List skills again.".into());
                }
                Ok(())
            };
            if let Some(skill) = manifest.skills.iter().find(|s| s.name == skill_name) {
                let mut file_list: Vec<String> = skill.files.keys().cloned().collect();
                file_list.sort();

                let (selected_file, content) = if let Some(fname) = file_filter {
                    if fname == "SKILL.md" {
                        ("SKILL.md".to_string(), skill.content.clone())
                    } else {
                        let c = skill.files.get(fname).ok_or_else(|| {
                            format!("File '{fname}' not found in skill '{skill_name}'")
                        })?;
                        (fname.to_string(), c.clone())
                    }
                } else {
                    ("SKILL.md".to_string(), skill.content.clone())
                };

                let revision = sha256_hex(skill.content.as_bytes());
                check_revision(&revision)?;
                return Ok(json!({
                    "app": { "id": app.id, "name": app.name, "slug": app.slug },
                    "name": skill.name,
                    "description": skill.description,
                    "file": selected_file,
                    "files": file_list,
                    "content": content,
                    "revision": revision,
                    "version": version,
                    "deployment": version,
                }));
            }

            // Also resolve router instruction skills (`tools` or `tools-<path>`)
            for r in &manifest.routers {
                if let Some(instr) = &r.instructions {
                    let rname = crate::skill_catalog::router_name(&r.path);
                    if rname == skill_name {
                        if file_filter.is_some_and(|path| path != "SKILL.md") {
                            return Err("Skill file not found".into());
                        }
                        let revision = sha256_hex(instr.as_bytes());
                        check_revision(&revision)?;
                        return Ok(json!({
                            "app": { "id": app.id, "name": app.name, "slug": app.slug },
                            "name": rname,
                            "description": r.description.clone().unwrap_or_else(|| format!("Instructions for {}", r.path)),
                            "file": "SKILL.md",
                            "files": [],
                            "content": instr,
                            "revision": revision,
                            "version": version,
                            "deployment": version,
                        }));
                    }
                }
            }

            return Err(format!(
                "Skill '{skill_name}' not found in app '{app_slug}'"
            ));
        }

        // List skills (all apps or one app)
        let mut out_skills = Vec::new();
        let mut unavailable = Vec::new();

        for app in &apps {
            if app.kind == "saved-mcp" {
                continue;
            }
            if let Some(filter) = app_filter {
                let norm = if filter == "executor" { "link" } else { filter };
                if app.slug != norm {
                    continue;
                }
            }
            match self.load_app_manifest(app).await {
                Ok(manifest) => {
                    let version = app
                        .active_deployment
                        .clone()
                        .unwrap_or_else(|| "dpl_builtin".to_string());
                    for s in &manifest.skills {
                        if !self.skill_allowed(&app.slug, &s.name) {
                            continue;
                        }
                        out_skills.push(json!({
                            "app": { "id": app.id, "name": app.name, "slug": app.slug },
                            "name": s.name,
                            "description": s.description,
                            "revision": sha256_hex(s.content.as_bytes()),
                            "version": version,
                        }));
                    }
                    // Router instructions also surface as skills (matching Executor)
                    for r in &manifest.routers {
                        if let Some(instr) = &r.instructions {
                            let rname = crate::skill_catalog::router_name(&r.path);
                            if !self.skill_allowed(&app.slug, &rname) {
                                continue;
                            }
                            out_skills.push(json!({
                                "app": { "id": app.id, "name": app.name, "slug": app.slug },
                                "name": rname,
                                "description": r.description.clone().unwrap_or_else(|| format!("Instructions for {}", r.path)),
                                "revision": sha256_hex(instr.as_bytes()),
                                "version": version,
                            }));
                        }
                    }
                }
                Err(reason) => {
                    unavailable.push(json!({
                        "app": app.id,
                        "name": app.name,
                        "reason": reason,
                    }));
                }
            }
        }

        Ok(json!({
            "skills": out_skills,
            "unavailableApps": unavailable,
        }))
    }

    // ==================== MCP TOOL 2: SEARCH ====================

    pub async fn mcp_search(&self, args: Value) -> Result<Value, String> {
        let query_str = args
            .get("query")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let namespace = args
            .get("namespace")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let limit = args
            .get("limit")
            .and_then(|v| v.as_u64())
            .map(|n| (n as usize).clamp(1, 100))
            .unwrap_or(10);
        let offset = args.get("offset").and_then(|v| v.as_u64()).unwrap_or(0) as usize;

        let apps = self
            .db
            .list_apps()
            .map_err(|e| e.to_string())?
            .into_iter()
            .filter(|a| self.includes(a, None))
            .collect::<Vec<_>>();
        let mut unavailable_apps = Vec::new();
        let mut candidates: Vec<(f64, String, String, DiscoveredTool)> = Vec::new();
        let mut app_ns_map: HashMap<String, Value> = HashMap::new();

        let ns_norm = namespace.map(|n| {
            let trimmed = n.strip_prefix("tools.").unwrap_or(n);
            if trimmed == "executor" {
                "link".to_string()
            } else if let Some(rest) = trimmed.strip_prefix("executor.") {
                format!("link.{rest}")
            } else {
                trimmed.to_string()
            }
        });

        let ranked = query_str.map(|q| self.ranks(q)).transpose()?;
        for app in &apps {
            if let Some(ref ns) = ns_norm
                && app.slug != *ns
                && !ns.starts_with(&format!("{}.", app.slug))
            {
                continue;
            }

            let loaded = if app.kind == "saved-mcp" && self.actor.is_none() {
                self.search_saved(&app.id)
            } else {
                self.load_app_manifest(app).await.map(|m| Arc::new(m.tools))
            };
            let search_rows = match loaded {
                Ok(m) => m,
                Err(reason) => {
                    unavailable_apps.push(json!({
                        "app": app.id,
                        "name": app.name,
                        "reason": reason,
                    }));
                    continue;
                }
            };

            let linked_labels = self.account_labels_for_app(&app.id);
            let mut ns_entry = json!({
                "app": app.name,
                "path": format!("tools.{}", app.slug),
            });
            if !linked_labels.is_empty() {
                ns_entry["accounts"] = Value::String(linked_labels.join(", "));
            }
            app_ns_map.insert(app.slug.clone(), ns_entry);

            for tool in search_rows.iter() {
                if crate::mcp::extensions::app_only(&tool.annotations)
                    || !self.permitted_tool(app, tool)
                {
                    continue;
                }
                let full_path = format!("tools.{}.{}", app.slug, tool.name);
                if let Some(ref ns) = ns_norm
                    && let Some(sub) = ns.strip_prefix(&format!("{}.", app.slug))
                    && tool.name != sub
                    && !tool.name.starts_with(&format!("{sub}."))
                {
                    continue;
                }

                let score = if query_str.is_some_and(|q| {
                    q.eq_ignore_ascii_case(&full_path)
                        || q.eq_ignore_ascii_case(crate::ids::tool_target(&full_path))
                }) {
                    1000000.0
                } else if query_str.is_some_and(|q| {
                    q.eq_ignore_ascii_case(tool.name.rsplit('.').next().unwrap_or_default())
                }) {
                    100000.0
                } else if let Some(ranks) = &ranked {
                    ranks.get(&full_path).copied().unwrap_or_default()
                } else {
                    1.0
                };
                if score > 0.0 {
                    candidates.push((score, full_path, app.slug.clone(), tool.clone()));
                }
            }
        }

        // Sort descending by score, then alphabetically by path for deterministic paging
        candidates.sort_by(|a, b| {
            b.0.partial_cmp(&a.0)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| a.1.cmp(&b.1))
        });

        let total = candidates.len();
        let mut items = Vec::new();
        let mut used_slugs = HashSet::new();
        let mut byte_count = 0usize;

        for (_, path, slug, tool) in candidates.iter().skip(offset) {
            if items.len() >= limit {
                break;
            }
            let input_schema = tool
                .input_schema
                .is_null()
                .then(|| self.saved_input(path))
                .flatten();
            let (input_ts, truncated) =
                render_search_input(input_schema.as_ref().unwrap_or(&tool.input_schema), 1000);
            let desc = first_line_summary(&tool.description, 200);
            let mut item = json!({
                "path": path,
                "description": desc,
                "input": input_ts,
            });
            if truncated {
                item["inputTruncated"] = Value::Bool(true);
            }
            let item_bytes = item.to_string().len();
            if !items.is_empty() && byte_count + item_bytes > SEARCH_PAGE_BYTE_BUDGET {
                break;
            }
            byte_count += item_bytes;
            used_slugs.insert(slug.clone());
            items.push(item);
        }

        let returned = items.len();
        let remaining = total.saturating_sub(offset + returned);
        let next = if remaining > 0 {
            let mut nxt = json!({ "offset": offset + returned, "limit": limit });
            if let Some(q) = query_str {
                nxt["query"] = Value::String(q.to_string());
            }
            if let Some(ns) = namespace {
                nxt["namespace"] = Value::String(ns.to_string());
            }
            nxt
        } else {
            Value::Null
        };

        let mut namespaces: Vec<Value> = used_slugs
            .into_iter()
            .filter_map(|s| app_ns_map.remove(&s))
            .collect();
        namespaces.sort_by(|a, b| {
            a["path"]
                .as_str()
                .unwrap_or("")
                .cmp(b["path"].as_str().unwrap_or(""))
        });

        Ok(json!({
            "items": items,
            "namespaces": namespaces,
            "remaining": remaining,
            "next": next,
            "unavailableApps": unavailable_apps,
        }))
    }

    // ==================== MCP TOOL 3: DESCRIBE ====================

    pub async fn mcp_describe(&self, paths: Vec<String>) -> Result<Value, String> {
        if paths.is_empty() {
            return Err("describe requires at least 1 path".to_string());
        }
        if paths.len() > 20 {
            return Err("describe accepts at most 20 paths at once".to_string());
        }

        let apps = self
            .db
            .list_apps()
            .map_err(|e| e.to_string())?
            .into_iter()
            .filter(|a| self.includes(a, None))
            .collect::<Vec<_>>();
        let mut all_paths: Vec<String> = Vec::new();
        let mut tool_index: HashMap<String, (AppRecord, DiscoveredTool)> = HashMap::new();

        let canonical_paths: Vec<String> =
            paths.iter().map(|p| canonicalize_tool_path(p)).collect();
        let slugs: HashSet<_> = canonical_paths
            .iter()
            .filter_map(|path| {
                path.strip_prefix("tools.")?
                    .split_once('.')
                    .map(|(slug, _)| slug.to_owned())
            })
            .collect();
        // Keep exact requests on the per-namespace fast path. A misspelled
        // namespace needs the full set of candidate paths, even for mixed lists.
        let unknown = slugs
            .iter()
            .any(|slug| !apps.iter().any(|a| a.slug == *slug));
        let mut need_candidates = unknown;
        let mut saved_apps_for_candidates: Vec<&AppRecord> = Vec::new();
        for app in &apps {
            if !unknown && !slugs.contains(&app.slug) {
                continue;
            }
            if app.kind == "saved-mcp" && self.actor.is_none() {
                saved_apps_for_candidates.push(app);
                let prefix = format!("tools.{}.", app.slug);
                for canonical in &canonical_paths {
                    if !canonical.starts_with(&prefix) || tool_index.contains_key(canonical) {
                        continue;
                    }
                    if let Ok(Some(t)) = self.saved_tool(&app.id, canonical, true)
                        && !crate::mcp::extensions::app_only(&t.annotations)
                        && self.permitted_tool(app, &t)
                    {
                        tool_index.insert(canonical.clone(), (app.clone(), t));
                    } else {
                        need_candidates = true;
                    }
                }
                continue;
            }
            if let Ok(manifest) = self.load_app_manifest(app).await {
                for t in manifest.tools {
                    if crate::mcp::extensions::app_only(&t.annotations)
                        || !self.permitted_tool(app, &t)
                    {
                        continue;
                    }
                    let full = format!("tools.{}.{}", app.slug, t.name);
                    all_paths.push(full.clone());
                    tool_index.insert(full, (app.clone(), t));
                }
            }
        }
        if !need_candidates && canonical_paths.iter().any(|c| !tool_index.contains_key(c)) {
            need_candidates = true;
        }
        if need_candidates {
            let read_only = self.scope.as_ref().is_some_and(|p| p.read_only);
            for app in saved_apps_for_candidates {
                if let Ok(rows) = self.saved_tool_paths(&app.id) {
                    for (name, kind, annotations) in rows {
                        if crate::mcp::extensions::app_only(&annotations)
                            || !self.includes(app, Some(&name))
                            || (read_only
                                && (kind != "query" || annotations["destructiveHint"] == true))
                        {
                            continue;
                        }
                        all_paths.push(format!("tools.{}.{name}", app.slug));
                    }
                }
            }
        }

        let mut items = Vec::new();
        let mut missing = Vec::new();
        let mut ns_seen = HashSet::new();
        let mut namespaces = Vec::new();

        for (raw_path, canonical) in paths.into_iter().zip(canonical_paths) {
            if let Some((app, tool)) = tool_index.get(&canonical) {
                let sig = render_tool_signature(
                    &canonical,
                    &tool.input_schema,
                    tool.output_schema.as_ref(),
                );
                items.push(json!({
                    "path": canonical,
                    "description": tool.description,
                    "signature": sig,
                    "inputTypeScript": crate::schema::render_ts_type(&tool.input_schema),
                    "outputTypeScript": tool.output_schema.as_ref().map(crate::schema::render_ts_type).unwrap_or_else(||"unknown".into()),
                    "kind": tool.kind,
                    "inputSchema": tool.input_schema,
                    "hasApproval": tool.has_approval,
                }));
                if ns_seen.insert(app.slug.clone()) {
                    let labels = self.account_labels_for_app(&app.id);
                    let mut ns = json!({
                        "app": app.name,
                        "path": format!("tools.{}", app.slug),
                    });
                    if !labels.is_empty() {
                        ns["accounts"] = Value::String(labels.join(", "));
                    }
                    namespaces.push(ns);
                }
            } else {
                let closest = nearest_paths(&canonical, &all_paths, 5);
                missing.push(json!({
                    "path": raw_path,
                    "matches": closest,
                }));
            }
        }

        Ok(json!({
            "items": items,
            "missing": missing,
            "namespaces": namespaces,
        }))
    }

    // ==================== MCP TOOL 4: CALL ====================

    pub async fn mcp_call(&self, args: Value) -> Result<Value, String> {
        self.traced().call_traced(args).await
    }
    async fn call_traced(&self, args: Value) -> Result<Value, String> {
        let calls_val = args
            .get("calls")
            .ok_or_else(|| "InvalidToolInput: missing 'calls' argument".to_string())?;

        let (is_single, call_list): (bool, Vec<Value>) =
            match calls_val {
                Value::Object(_) => (true, vec![calls_val.clone()]),
                Value::Array(arr) if !arr.is_empty() => (false, arr.clone()),
                _ => return Err(
                    "InvalidToolInput: 'calls' must be a { path, input } object or non-empty array"
                        .to_string(),
                ),
            };

        if call_list.len() > self.config.max_tool_calls {
            return Err("Tool call limit exceeded".into());
        }
        // Validate the entire shape before allowing any item to have side effects.
        let calls = call_list
            .into_iter()
            .map(|mut item| {
                let path = item
                    .get("path")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                    .ok_or("InvalidToolInput: call item missing 'path'")?
                    .to_owned();
                let input = item
                    .get_mut("input")
                    .map(Value::take)
                    .unwrap_or_else(|| json!({}));
                Ok::<_, String>((path, input))
            })
            .collect::<Result<Vec<_>, _>>()?;
        // An operation uses the existing code-mode pause/resume channel.
        // The outer call only exposes its bounded result. Inner provider
        // responses and logs never become part of the client's reply.
        for (path, input) in &calls {
            if path.contains("pkg-") && path.ends_with(".run") {
                match self.operation_at(path) {
                    Ok(Some(_)) => {
                        if !is_single {
                            return Err(
                                "Use one promoted operation per call or invoke it in execute"
                                    .into(),
                            );
                        }
                        let slug = crate::ids::tool_target(path).trim_end_matches(".run");
                        let program = format!(
                            "return {{ok:true,value:await tools[{}].run(JSON.parse({}))}}",
                            json!(slug),
                            json!(input.to_string())
                        );
                        return self.execute_traced(program).await;
                    }
                    Err(message) => {
                        return Ok(
                            json!({"status":"completed","execution":{"ok":true,"value":{"ok":false,"error":message},"toolCalls":[]}}),
                        );
                    }
                    Ok(None) => {}
                }
            }
        }
        let mut output = Vec::with_capacity(calls.len());
        if is_single {
            let (path, input) = calls.into_iter().next().expect("single object");
            let (result, record) = self.direct_call(path, input).await;
            if result.get("requestId").is_some() {
                return Ok(result);
            }
            output.push((0, result, record));
        } else {
            // Keep at most four independent invocations in flight. A pause
            // completes its own slot immediately and keeps its own resume ID.
            let mut tasks = tokio::task::JoinSet::new();
            let mut queue = calls.into_iter().enumerate();
            loop {
                while tasks.len() < 4 {
                    let Some((index, (path, input))) = queue.next() else {
                        break;
                    };
                    let engine = self.clone();
                    tasks.spawn(async move {
                        let (result, record) = engine.direct_call(path, input).await;
                        (index, result, record)
                    });
                }
                let Some(item) = tasks.join_next().await else {
                    break;
                };
                output.push(item.map_err(|_| "Batch worker stopped")?);
            }
            output.sort_by_key(|(index, _, _)| *index);
        }
        let (mut results, recorded_calls): (Vec<_>, Vec<_>) =
            output.into_iter().map(|(_, v, r)| (v, r)).unzip();
        let value = if is_single {
            results.remove(0)
        } else {
            Value::Array(results)
        };
        Ok(json!({
            "status": "completed",
            "execution": {"ok": true,"value": value,"toolCalls": recorded_calls},
            "unavailableApps": [],
        }))
    }

    async fn direct_call(&self, path: String, input: Value) -> (Value, RecordedToolCall) {
        let start = Instant::now();
        let result = self
            .start_direct(&path, input)
            .await
            .unwrap_or_else(|error| json!({"ok":false,"error":error}));
        let reference = result
            .get("requestId")
            .and_then(Value::as_str)
            .map(str::to_owned);
        let outcome = if reference.is_some() {
            "awaiting-approval"
        } else if result["ok"] == false
            || result["value"]["isError"] == true
            || result["value"]["error"]["code"] == "policy_denied"
        {
            "failure"
        } else {
            "success"
        };
        let record = RecordedToolCall {
            name: path,
            outcome: outcome.to_owned(),
            duration_ms: Some(start.elapsed().as_millis() as u64),
            reference,
        };
        (result, record)
    }

    async fn start_direct(&self, path: &str, input: Value) -> Result<Value, String> {
        let (app, tool) = self.resolve_target(path)?;
        match self
            .invoke_resolved(&app, &tool, input.clone(), false, None, true)
            .await?
        {
            ToolExecOutcome::Completed(value) => Ok(json!({"ok":true,"value":value})),
            ToolExecOutcome::ApprovalRequired { message } => {
                self.pause_direct((app, tool), input, message, None, false, vec![])
            }
            ToolExecOutcome::InputRequired {
                message,
                requested_schema,
            } => self.pause_direct(
                (app, tool),
                input,
                message,
                Some(requested_schema),
                false,
                vec![],
            ),
        }
    }

    fn pause_direct(
        &self,
        (app, tool_name): (AppRecord, String),
        input: Value,
        message: String,
        schema: Option<Value>,
        approved: bool,
        answers: Vec<Value>,
    ) -> Result<Value, String> {
        let path = format!("tools.{}.{tool_name}", app.slug);
        let app_id = app.id;
        let deployment = app.active_deployment;
        let is_approval = schema.is_none();
        let (req_id, status) = if is_approval {
            (new_approval_id(), "approval-required")
        } else {
            (new_elicitation_id(), "input-required")
        };
        let expires_at = (Utc::now().timestamp() + APPROVAL_TTL_SECS) * 1000;
        let summary = PendingSummary {
            input: preview(input.clone()),
            schema: schema.clone().unwrap_or(Value::Null),
            target: path,
            request_id: req_id.clone(),
            status: status.into(),
            app: app_id.clone(),
            tool: tool_name.clone(),
            message: message.clone(),
            expires_at,
        };
        let mut reply = json!({
            "status":status,"requestId":req_id,"expiresAt":expires_at,
            "elicitation":{"mode":"form","message":message,"requestedSchema":schema.unwrap_or_else(||json!({"type":"object","properties":{}}))}
        });
        if is_approval {
            reply["invocation"] = json!({"app":app_id,"tool":tool_name,"input":preview(input.clone()),"owner":"local","accounts":{"app":{},"user":{}}});
        } else {
            reply["tool"] = json!({"app":app_id,"tool":tool_name});
        }
        if is_approval && let Some(a) = &self.actor {
            reply["invocation"]["owner"] = json!(a.subject);
            reply["invocation"]["accounts"] = json!(self.aliases(&app_id));
        }
        self.remember(
            req_id,
            PendingRequest {
                trace: self.audit.trace.clone(),
                profile: self.scope_id().to_string(),
                summary,
                kind: PendingKind::DirectCall {
                    app_id,
                    tool_name,
                    input,
                    is_approval,
                    approved,
                    answers,
                    deployment,
                },
                busy: false,
            },
        )?;
        Ok(reply)
    }

    // ==================== MCP TOOL 5: EXECUTE (CODE MODE) ====================

    pub async fn mcp_execute(&self, code: String) -> Result<Value, String> {
        self.traced().execute_traced(code).await
    }
    async fn execute_traced(&self, code: String) -> Result<Value, String> {
        if code.len() > 65536 {
            return Err("Code exceeds the 64 KiB limit".into());
        }
        let (step_tx, step_rx) = mpsc::channel::<CodeModeStep>(4);
        let mut engine = self.clone();
        engine.activity = Some(Arc::new(crate::backup::activity(&engine.config.data_dir)?));
        let handle = tokio::runtime::Handle::current();
        let max_calls = self.config.max_tool_calls;
        let mem_limit = self.config.js_memory_limit_bytes;
        let (actor_slot, timeout_ms) = self.worker_slot()?;

        let bridge = Arc::new(EngineCodeModeBridge {
            engine: engine.clone(),
            handle,
            step_tx: step_tx.clone(),
            end: Instant::now() + Duration::from_millis(timeout_ms),
            waited: Default::default(),
        });

        let permit = self
            .workers
            .clone()
            .try_acquire_owned()
            .map_err(|_| "Code mode capacity reached. Resolve pending requests and retry.")?;
        let runtime = tokio::runtime::Handle::current();
        std::thread::Builder::new()
            .name("link-execute".into())
            .stack_size(2 * 1024 * 1024)
            .spawn(move || {
                let _permit = permit;
                let _actor_slot = actor_slot;
                let _entered = runtime.enter();
                let code = crate::ts_strip::strip_typescript(&code);
                let res = execute_code_mode(&code, bridge, max_calls, mem_limit, timeout_ms);
                let payload = json!({
                    "status": "completed",
                    "execution": res,
                    "unavailableApps": [],
                });
                let _ = step_tx.blocking_send(CodeModeStep::Completed(payload));
            })
            .map_err(|e| e.to_string())?;

        self.code_step(step_rx, timeout_ms, None).await
    }

    async fn code_step(
        &self,
        mut step_rx: mpsc::Receiver<CodeModeStep>,
        timeout_ms: u64,
        resumed: Option<&str>,
    ) -> Result<Value, String> {
        match tokio::time::timeout(Duration::from_millis(timeout_ms), step_rx.recv()).await {
            Ok(Some(CodeModeStep::Completed(payload))) => Ok(payload),
            Ok(Some(CodeModeStep::Paused {
                input,
                request_id,
                status,
                app,
                tool,
                message,
                requested_schema,
                deployment,
                answer_tx,
            })) => {
                let expires_at = (Utc::now().timestamp() + APPROVAL_TTL_SECS) * 1000;
                let summary = PendingSummary {
                    input: preview(input.clone()),
                    schema: requested_schema.clone(),
                    target: format!("{}.{}", app, tool),
                    request_id: request_id.clone(),
                    status: status.clone(),
                    app: app.clone(),
                    tool: tool.clone(),
                    message: message.clone(),
                    expires_at,
                };
                self.remember(
                    request_id.clone(),
                    PendingRequest {
                        trace: self.audit.trace.clone(),
                        profile: self.scope_id().to_string(),
                        summary,
                        kind: PendingKind::CodeMode {
                            deployment,
                            answer_tx,
                            next_rx: step_rx,
                        },
                        busy: false,
                    },
                )?;
                let mut reply = format_pause_payload(
                    &status,
                    &request_id,
                    expires_at,
                    &app,
                    &tool,
                    &message,
                    requested_schema,
                    input,
                );
                if status == "approval-required"
                    && let Some(actor) = &self.actor
                {
                    reply["invocation"]["owner"] = json!(actor.subject);
                    reply["invocation"]["accounts"] = json!(self.aliases(&app));
                }
                Ok(reply)
            }
            Ok(None) if resumed.is_some() => Ok(json!({
                "status": "unavailable", "requestId": resumed, "reason":"ended",
                "message": "Program ended before returning a result",
                "pending": self.list_pending_approvals(),
            })),
            Ok(None) => Ok(json!({
                "status": "completed",
                "execution": {
                    "ok": false,
                    "error": { "kind": "ExecutionFailure", "message": "Program terminated unexpectedly" },
                    "toolCalls": [],
                },
                "unavailableApps": []
            })),
            Err(_) => Ok(json!({
                "status": "completed",
                "execution": {
                    "ok": false,
                    "error": { "kind": "TimeoutExceeded", "message": format!("Execution timed out after {timeout_ms}ms") },
                    "toolCalls": [],
                },
                "unavailableApps": []
            })),
        }
    }

    // ==================== MCP TOOL 6: RESUME ====================

    pub async fn mcp_resume(
        &self,
        request_id: &str,
        response: ResumeResponse,
    ) -> Result<Value, String> {
        let mut instance = self.traced();
        let prior = self
            .pending
            .lock()
            .unwrap()
            .get(request_id)
            .filter(|p| p.profile == self.scope_id())
            .map(|p| p.trace.clone());
        if let Some(trace) = prior
            && !trace.is_empty()
        {
            instance.audit.trace = trace
        }
        instance.resume_traced(request_id, response).await
    }

    async fn resume_traced(
        &self,
        request_id: &str,
        response: ResumeResponse,
    ) -> Result<Value, String> {
        self.revalidate()?;
        if self.actor.is_some()
            && response.action == "accept"
            && self.audit.reviewer.is_none()
            && (self.actor.as_ref().is_some_and(|a| a.role == "service")
                || self
                    .pending
                    .lock()
                    .unwrap()
                    .get(request_id)
                    .is_some_and(|p| p.summary.status == "approval-required"))
        {
            return Err("Complete this approval in a separate reviewer session".into());
        }
        if !matches!(response.action.as_str(), "accept" | "decline" | "cancel")
            || response.content.as_ref().is_some_and(|v| !v.is_object())
        {
            return Err(
                "InvalidToolInput: expected accept, decline or cancel with optional object content"
                    .into(),
            );
        }
        self.prune_expired_pending();

        let extracted = {
            let mut map = self.pending.lock().unwrap();
            if let Some(existing) = map.get_mut(request_id) {
                if existing.profile != self.scope_id() {
                    return Err("Forbidden: request belongs to a different profile".into());
                }
                self.record("approval", "attempted", None, Some(request_id), None)?;
                if !self.claim_decision(request_id)? {
                    map.remove(request_id);
                    return Ok(
                        json!({"status":"unavailable","reason":"answered","requestId":request_id}),
                    );
                }
                self.waited(request_id);
                if existing.busy {
                    return Ok(json!({
                        "status": "busy",
                        "requestId": request_id,
                    }));
                }
                existing.busy = true;
            }
            map.remove(request_id)
        };

        let Some(pending) = extracted else {
            let reason = self
                .finished_requests
                .lock()
                .unwrap()
                .get(request_id)
                .cloned()
                .unwrap_or_else(|| "not-found".to_string());
            return Ok(json!({
                "status": "unavailable",
                "requestId": request_id,
                "reason": reason,
                "message": format!("Pending request '{request_id}' is unavailable ({reason})"),
                "pending": self.list_pending_approvals(),
            }));
        };

        self.finished_requests
            .lock()
            .unwrap()
            .insert(request_id.to_string(), "answered".to_string());

        let decision = match response.action.as_str() {
            "accept" => "approved",
            "cancel" => "cancelled",
            _ => "declined",
        };
        let selected = self
            .db
            .get_app(&pending.summary.app)
            .map_err(|e| e.to_string())?;
        let Some(app) = selected.filter(|app| {
            app.id == pending.summary.app
                && app.active_deployment.as_deref() == pending.kind.deployment()
        }) else {
            return Ok(
                json!({"status":"unavailable","reason":"deployment-changed","requestId":request_id}),
            );
        };
        self.record("approval", decision, Some(&app), Some(request_id), None)?;
        match pending.kind {
            PendingKind::DirectCall {
                app_id,
                tool_name,
                input,
                is_approval,
                approved,
                mut answers,
                deployment,
            } => {
                if is_approval && response.action != "accept" {
                    return Ok(json!({
                        "status": "completed",
                        "execution": {
                            "ok": false,
                            "error": {
                                "kind": "ToolFailure",
                                "message": format!("User {}ed the request", response.action),
                            },
                            "toolCalls": [{
                                "name": format!("{app_id}.{tool_name}"),
                                "outcome": "failure"
                            }]
                        },
                        "unavailableApps": []
                    }));
                }
                let path = format!("tools.{}.{}", app.slug, tool_name);
                let approved = approved || is_approval;
                if is_approval {
                    // The approval callback is skipped on replay. Its answers are not handler input.
                    answers.clear();
                } else {
                    answers.push(response.into_elicitation());
                }
                let mut runner = self.clone();
                runner.pinned_deployment = deployment;
                match runner
                    .invoke_tool_path(
                        &path,
                        input.clone(),
                        approved,
                        Some(Value::Array(answers.clone())),
                    )
                    .await
                {
                    Ok(ToolExecOutcome::Completed(val)) => Ok(json!({
                        "status": "completed",
                        "execution": {
                            "ok": true,
                            "value": { "ok": true, "value": val },
                            "toolCalls": [{ "name": path, "outcome": "success" }]
                        },
                        "unavailableApps": []
                    })),
                    Ok(ToolExecOutcome::InputRequired {
                        message,
                        requested_schema,
                    }) => runner.pause_direct(
                        (app, tool_name),
                        input,
                        message,
                        Some(requested_schema),
                        approved,
                        answers,
                    ),
                    Ok(ToolExecOutcome::ApprovalRequired { message }) if !approved => {
                        runner.pause_direct((app, tool_name), input, message, None, false, answers)
                    }
                    Ok(ToolExecOutcome::ApprovalRequired { message }) => Ok(json!({
                        "status": "completed",
                        "execution": {
                            "ok": false,
                            "error": { "kind": "ToolFailure", "message": message },
                            "toolCalls": []
                        },
                        "unavailableApps": []
                    })),
                    Err(e) => Ok(json!({
                        "status": "completed",
                        "execution": {
                            "ok": false,
                            "error": { "kind": "ToolFailure", "message": e },
                            "toolCalls": [{ "name": path, "outcome": "failure" }]
                        },
                        "unavailableApps": []
                    })),
                }
            }
            PendingKind::CodeMode {
                answer_tx, next_rx, ..
            } => {
                let _ = answer_tx.send((response, self.audit.reviewer.clone()));
                self.code_step(next_rx, self.config.timeout_ms, Some(request_id))
                    .await
            }
        }
    }

    // Only called with a server-generated pending id retained by the task.
    pub(crate) fn discard_task_pause(&self, id: &str) {
        let mut pending = self.pending.lock().unwrap();
        if pending.contains_key(id) && self.claim_decision(id).is_ok() {
            pending.remove(id);
        }
    }
    pub(crate) fn cancel_connection_requests(&self, app: &str, prefix: &str) {
        let mut pending = self.pending.lock().unwrap();
        pending.retain(|id, request| {
            if request.summary.app == app && request.summary.tool.starts_with(prefix) {
                let _ = self.claim_decision(id);
                self.finished_requests
                    .lock()
                    .unwrap()
                    .insert(id.clone(), "ended".into());
                false
            } else {
                true
            }
        });
    }
    pub fn list_pending_approvals(&self) -> Vec<PendingSummary> {
        self.prune_expired_pending();
        self.pending
            .lock()
            .unwrap()
            .values()
            .filter(|p| self.scope.is_none() || p.profile == self.scope_id())
            .map(|p| p.summary.clone())
            .collect()
    }

    /// Resolve the original caller for the private operator view. A pending
    /// request stores a policy binding, which must never become a display name.
    pub(crate) fn approval_context(&self, id: &str) -> Value {
        let Some((binding, app)) = self
            .pending
            .lock()
            .unwrap()
            .get(id)
            .map(|p| (p.profile.clone(), p.summary.app.clone()))
        else {
            return Value::Null;
        };
        let Ok(owner) = self.request_owner(&binding) else {
            return Value::Null;
        };
        json!({
            "subject":owner.actor.as_ref().map(|a|a.subject.as_str()),
            "device":owner.actor.as_ref().map(|a|a.device.as_str()),
            "profile":owner.scope.as_ref().map(|s|s.slug.as_str()),
            "accounts":owner.aliases(&app)
        })
    }

    fn prune_expired_pending(&self) {
        let now_ms = Utc::now().timestamp_millis();
        let _ = self
            .db
            .lock()
            .execute("DELETE FROM pending_decisions WHERE expires<=?", [now_ms]);
        let mut map = self.pending.lock().unwrap();
        let mut expired_ids = Vec::new();
        for (id, req) in map.iter() {
            if req.summary.expires_at <= now_ms {
                expired_ids.push(id.clone());
            }
        }
        let mut fin = self.finished_requests.lock().unwrap();
        for id in expired_ids {
            map.remove(&id);
            fin.insert(id, "expired".to_string());
        }
    }

    // ==================== CORE TOOL DISPATCH ====================

    pub fn resolve_path_ids(&self, raw_path: &str) -> Result<(String, String), String> {
        self.resolve_target(raw_path)
            .map(|(app, name)| (app.id, name))
    }

    fn resolve_target(&self, raw_path: &str) -> Result<(AppRecord, String), String> {
        let canonical = canonicalize_tool_path(raw_path);
        let rest = canonical
            .strip_prefix("tools.")
            .ok_or_else(|| format!("UnknownTool: path must start with 'tools.': {raw_path}"))?;
        let (slug, tool_name) = rest.split_once('.').ok_or_else(|| {
            format!("UnknownTool: path must be 'tools.<slug>.<tool>': {raw_path}")
        })?;
        let app = self
            .db
            .get_app(slug)
            .map_err(|e| e.to_string())?
            .ok_or_else(|| format!("UnknownTool: app '{slug}' not found"))?;
        Ok((app, tool_name.to_string()))
    }

    pub async fn invoke_tool_path(
        &self,
        raw_path: &str,
        input: Value,
        approval_approved: bool,
        elicitation_answer: Option<Value>,
    ) -> Result<ToolExecOutcome, String> {
        let (app, tool) = self.resolve_target(raw_path)?;
        self.invoke_resolved(
            &app,
            &tool,
            input,
            approval_approved,
            elicitation_answer,
            true,
        )
        .await
    }

    // Use the same app snapshot for the permission checks, execution and any resulting pause.
    async fn invoke_resolved(
        &self,
        app: &AppRecord,
        tool_name: &str,
        input: Value,
        approval_approved: bool,
        elicitation_answer: Option<Value>,
        offload_blocking: bool,
    ) -> Result<ToolExecOutcome, String> {
        // Check `$accounts` forbidden in Executor spec
        if self.cancelled.load(std::sync::atomic::Ordering::Acquire) {
            return Err("Execution cancelled".into());
        }
        let allowed = self.check_profile(app, tool_name, offload_blocking).await;
        self.before_tool(app, tool_name, allowed.is_ok())?;
        allowed?;
        if input.get("$accounts").is_some() {
            return Err("AccountChoiceUnsupported: calls cannot pass $accounts; link accounts to the app instead".to_string());
        }

        let start = Instant::now();
        let approved = approval_approved
            || self.config.approval_mode == ApprovalMode::Automatic
            || self.remembered(app, tool_name);
        let permit = self.admit(
            app,
            tool_name,
            &input,
            approval_approved || elicitation_answer.is_some(),
            false,
        )?;
        let outcome = permit
            .run(async {
                match app.kind.as_str() {
                    "saved-mcp" => {
                        self.invoke_saved(
                            &app.slug,
                            tool_name,
                            input.clone(),
                            approved,
                            approval_approved,
                        )
                        .await
                    }
                    "builtin" => self
                        .invoke_builtin_tool(tool_name, input.clone())
                        .await
                        .map(ToolExecOutcome::Completed),
                    "script" => {
                        permit
                            .bind(self)
                            .invoke_script_tool(
                                app,
                                tool_name,
                                input.clone(),
                                approved,
                                elicitation_answer,
                                offload_blocking,
                            )
                            .await
                    }
                    "mcp" | "openapi" | "graphql" => {
                        self.invoke_connector(app, tool_name, input.clone(), approved)
                            .await
                    }
                    other => Err(format!("Unsupported app kind '{other}'")),
                }
            })
            .await;

        self.record_activity(app, tool_name, &input, &outcome, start);
        self.after_tool(app, tool_name, &outcome, start.elapsed().as_millis() as u64)?;
        outcome
    }

    pub(crate) async fn connector_rpc(
        &self,
        app: &AppRecord,
        method: &str,
        params: Value,
    ) -> Result<Value, String> {
        let cfg: McpConnectorConfig = self.connector_config(app)?;
        let mut secrets = cfg.static_secrets();
        let headers = match &cfg {
            McpConnectorConfig::Http { url, .. } => {
                self.connector_auth_headers(&app.id, url, &mut secrets)?
            }
            McpConnectorConfig::Stdio { .. } => HashMap::new(),
        };
        let mut result = resource_rpc(
            &self.mcp_http(&cfg).await?,
            &cfg,
            &self.config.data_dir,
            &headers,
            method,
            params,
        )
        .await
        .map_err(|e| secrets.scrub_output(&e))?;
        secrets.scrub_value(&mut result);
        Ok(result)
    }

    async fn invoke_connector(
        &self,
        app: &AppRecord,
        tool_name: &str,
        input: Value,
        approved: bool,
    ) -> Result<ToolExecOutcome, String> {
        let manifest = self.load_app_manifest(app).await?;
        let tool = manifest
            .tools
            .iter()
            .find(|t| t.name == tool_name)
            .ok_or_else(|| format!("UnknownTool: {}.{tool_name}", app.slug))?;
        let path = format!("tools.{}.{tool_name}", app.slug);
        let needs = tool.kind != "query"
            || tool.has_approval
            || tool.annotations["destructiveHint"] == true;
        match crate::gateway::store::policy_for(&self.policies()?, &path, needs) {
            "block" => {
                return Ok(ToolExecOutcome::Completed(crate::gateway::failure(
                    "policy_denied",
                )));
            }
            "ask" if !approved => {
                return Ok(ToolExecOutcome::ApprovalRequired {
                    message: format!("Run {path}?"),
                });
            }
            _ => {}
        }
        let mut secrets = SecretHandleRegistry::new();
        let mut result = match app.kind.as_str() {
            "mcp" => {
                return self
                    .connector_rpc(
                        app,
                        "tools/call",
                        json!({"name":tool_name,"arguments":input}),
                    )
                    .await
                    .map(ToolExecOutcome::Completed);
            }
            "openapi" => {
                let cfg: OpenApiConnectorConfig = self.connector_config(app)?;
                secrets.protect_headers(&cfg.default_headers);
                let extra_headers =
                    self.connector_auth_headers(&app.id, &cfg.base_url, &mut secrets)?;
                call_openapi_tool(
                    &self.checked_http(&cfg.base_url).await?,
                    &cfg,
                    &extra_headers,
                    tool_name,
                    input,
                )
                .await
                .map(ToolExecOutcome::Completed)
            }
            "graphql" => {
                let mut cfg: GraphQlConnectorConfig = self.connector_config(app)?;
                secrets.protect_headers(&cfg.headers);
                let extra_headers =
                    self.connector_auth_headers(&app.id, &cfg.endpoint, &mut secrets)?;
                cfg.cached_tools = manifest.tools;
                call_graphql_tool(
                    &self.checked_http(&cfg.endpoint).await?,
                    &cfg,
                    &extra_headers,
                    tool_name,
                    input,
                )
                .await
                .map(ToolExecOutcome::Completed)
            }
            _ => Err("Unsupported connector".into()),
        };
        match &mut result {
            Ok(ToolExecOutcome::Completed(v)) => secrets.scrub_value(v),
            Err(message) => *message = secrets.scrub_output(message),
            _ => {}
        }
        result
    }

    /// Variant called from inside an already-blocking code-mode thread so we never spawn a 2nd OS thread.
    pub async fn invoke_tool_path_inline(
        &self,
        raw_path: &str,
        input: Value,
        approval_approved: bool,
        elicitation_answer: Option<Value>,
    ) -> Result<ToolExecOutcome, String> {
        let (app, tool) = self.resolve_target(raw_path)?;
        self.invoke_resolved(
            &app,
            &tool,
            input,
            approval_approved,
            elicitation_answer,
            false,
        )
        .await
    }

    fn record_activity(
        &self,
        app: &AppRecord,
        tool: &str,
        input: &Value,
        outcome: &Result<ToolExecOutcome, String>,
        start: Instant,
    ) {
        if std::env::var("LINK_ACTIVITY").as_deref() == Ok("off") {
            return;
        }
        let (status, error) = match outcome {
            Ok(ToolExecOutcome::Completed(v)) if v["error"]["code"] == "policy_denied" => {
                ("failure", Some("AccessDenied: blocked by tool policy"))
            }
            Ok(ToolExecOutcome::Completed(v))
                if v["isError"] == true || (v["ok"] == false && v.get("error").is_some()) =>
            {
                ("failure", Some("Upstream tool reported an error"))
            }
            Ok(ToolExecOutcome::Completed(_)) => ("success", None),
            Ok(
                ToolExecOutcome::ApprovalRequired { .. } | ToolExecOutcome::InputRequired { .. },
            ) => ("awaiting-approval", None),
            Err(e) => ("failure", Some(activity_failure(e))),
        };
        let _ = self.db.record_tool_call(&ToolCallRecord {
            id: new_call_id(),
            app_id: app.id.clone(),
            app_slug: app.slug.clone(),
            tool: tool.to_string(),
            input_json: activity_input(input),
            outcome: status.into(),
            duration_ms: start.elapsed().as_millis() as i64,
            error_message: error.map(str::to_owned),
            created_at: Utc::now().to_rfc3339(),
        });
        self.db.shrink_memory();
    }

    async fn invoke_script_tool(
        &self,
        app: &AppRecord,
        tool_name: &str,
        input: Value,
        approval_approved: bool,
        elicitation_answer: Option<Value>,
        offload_blocking: bool,
    ) -> Result<ToolExecOutcome, String> {
        let manifest = self.load_app_manifest_opts(app, offload_blocking).await?;
        let tool_def = manifest
            .tools
            .iter()
            .find(|t| t.name == tool_name)
            .ok_or_else(|| {
                format!(
                    "UnknownTool: tool '{tool_name}' not found in app '{}'",
                    app.slug
                )
            })?;

        let validated_input = validate_and_apply_defaults(&tool_def.input_schema, &input)
            .map_err(|e| format!("InvalidToolInput: {e}"))?;

        let (secrets, app_accounts_json, user_accounts_json) =
            self.build_account_context(app, &manifest.providers).await?;
        // Static manifest decisions need no app execution. Dynamic callbacks
        // still run in the read-only preparation phase in execute_app_tool.
        if !approval_approved && let Some(decision) = &tool_def.approval_static {
            let prompt = match decision {
                Value::Bool(true) => Some(None),
                Value::String(message) if !message.is_empty() => Some(Some(message.as_str())),
                Value::Object(_)
                    if decision["required"] != false && decision["approved"] != true =>
                {
                    Some(
                        decision["message"]
                            .as_str()
                            .or_else(|| decision["reason"].as_str()),
                    )
                }
                _ => None,
            };
            if let Some(message) = prompt {
                let message = message
                    .map(str::to_owned)
                    .unwrap_or_else(|| format!("Approve call to {tool_name}?"));
                return Ok(ToolExecOutcome::ApprovalRequired {
                    message: secrets.scrub_output(&message),
                });
            }
        }

        let files = self
            .db
            .get_active_source_files(app)
            .map_err(|e| e.to_string())?;
        let app_ctx = Arc::new(AppToolContext {
            destinations: self
                .operation_hosts
                .clone()
                .or_else(|| crate::packages::destinations(app)),
            metering: crate::limits::Network::new(self, app, tool_name),
            app_id: self.state_id(&app.id)?,
            access: self.actor.as_ref().map(|_| self.clone()),
            db: self.db.clone(),
            app_db_dir: self.config.app_db_dir(),
            private_hosts: self.config.private_hosts.clone(),
            tokio_handle: tokio::runtime::Handle::current(),
            secrets,
            app_accounts_json,
            user_accounts_json,
            mutation: tool_def.kind == "mutation",
            approval_approved,
            elicitation_answer,
        });
        let tool_name_owned = tool_name.to_string();
        let mem = self.config.js_memory_limit_bytes;

        if offload_blocking {
            tokio::task::spawn_blocking(move || {
                execute_app_tool(
                    &files,
                    &tool_name_owned,
                    validated_input,
                    false,
                    app_ctx,
                    mem,
                )
            })
            .await
            .map_err(|e| format!("Tool execution task panicked: {e}"))?
        } else {
            execute_app_tool(
                &files,
                &tool_name_owned,
                validated_input,
                false,
                app_ctx,
                mem,
            )
        }
    }

    pub async fn run_schedule(&self, schedule: &ScheduleRecord) -> Result<Value, String> {
        let runner = self.service_for(schedule)?;
        runner.execute_schedule(schedule).await
    }
    pub(crate) async fn execute_schedule(
        &self,
        schedule: &ScheduleRecord,
    ) -> Result<Value, String> {
        let engine = self.traced();
        let started = Instant::now();
        let app = engine
            .db
            .get_app(&schedule.app_id)
            .map_err(|e| e.to_string())?;
        engine.record("schedule", "attempted", app.as_ref(), None, None)?;
        let permit = engine.admit(
            app.as_ref().ok_or("Schedule target unavailable")?,
            &format!("schedule.{}", schedule.name),
            &Value::Null,
            false,
            false,
        )?;
        let result = permit
            .run(async {
                permit
                    .bind(&engine)
                    .run_bound_schedule(schedule)
                    .await
                    .map(ToolExecOutcome::Completed)
            })
            .await
            .map(|v| match v {
                ToolExecOutcome::Completed(v) => v,
                _ => Value::Null,
            });
        engine.record(
            "schedule",
            if result.is_ok() {
                "completed"
            } else {
                "unknown"
            },
            app.as_ref(),
            None,
            Some(started.elapsed().as_millis() as u64),
        )?;
        result
    }
    async fn run_bound_schedule(&self, schedule: &ScheduleRecord) -> Result<Value, String> {
        self.revalidate()?;
        let app = self
            .db
            .get_app(&schedule.app_id)
            .map_err(|e| e.to_string())?
            .ok_or_else(|| format!("App '{}' not found", schedule.app_id))?;
        if self.pinned_deployment.is_some() && self.pinned_deployment != app.active_deployment {
            return Err("Schedule paused: deployment changed".into());
        }
        let manifest = self.load_app_manifest(&app).await?;
        let (secrets, app_accounts_json, user_accounts_json) = self
            .build_account_context(&app, &manifest.providers)
            .await?;
        let files = self
            .db
            .get_active_source_files(&app)
            .map_err(|e| e.to_string())?;
        let app_ctx = Arc::new(AppToolContext {
            destinations: crate::packages::destinations(&app),
            metering: crate::limits::Network::new(
                self,
                &app,
                &format!("schedule.{}", schedule.name),
            ),
            app_id: self.state_id(&app.id)?,
            access: self.actor.as_ref().map(|_| self.clone()),
            db: self.db.clone(),
            app_db_dir: self.config.app_db_dir(),
            private_hosts: self.config.private_hosts.clone(),
            tokio_handle: tokio::runtime::Handle::current(),
            secrets,
            app_accounts_json,
            user_accounts_json,
            mutation: true,
            approval_approved: true,
            elicitation_answer: None,
        });
        let sch_name = schedule.name.clone();
        let mem = self.config.js_memory_limit_bytes;

        let res = tokio::task::spawn_blocking(move || {
            execute_app_tool(&files, &sch_name, json!({}), true, app_ctx, mem)
        })
        .await
        .map_err(|e| e.to_string())??;

        match res {
            ToolExecOutcome::Completed(v) => Ok(v),
            _ => Ok(json!({ "ok": true })),
        }
    }

    async fn build_account_context(
        &self,
        app: &AppRecord,
        providers: &[DiscoveredProvider],
    ) -> Result<(SecretHandleRegistry, Value, Value), String> {
        let links = self.resolved_links(&app.id)?;
        let mut secrets = SecretHandleRegistry::new();
        let mut app_map = Map::new();
        let mut user_map = Map::new();

        for prov in providers {
            let matching_links: Vec<_> = links
                .iter()
                .filter(|l| l.scope == prov.scope && l.requirement == prov.requirement)
                .collect();

            if matching_links.is_empty()
                && let Some((method, options)) = prov
                    .methods
                    .as_object()
                    .and_then(|methods| methods.iter().find(|(_, v)| v["_kind"] == "oauth2"))
                && let Some(c) = self.script_provider(&app.slug, &prov.requirement)?
            {
                if self
                    .actor
                    .as_ref()
                    .is_some_and(|a| !a.policy.allows("account", &format!("saved/{}", c.address)))
                {
                    return Err("AccountRequired: connect an authorized account".into());
                }
                let live = self.ensure_token(&c).await?;
                let private = self.secret_for(&live)?;
                let grant = private
                    .grant
                    .ok_or("Sign in to the linked OAuth connection")?;
                if options["tokenUrl"] != grant.token
                    || options["authorizationUrl"] != grant.authorize
                {
                    return Err("OAuth provider binding changed".into());
                }
                let endpoint =
                    url::Url::parse(grant.resource.as_deref().ok_or("Missing resource")?)
                        .map_err(|_| "Invalid resource")?;
                let host = endpoint.host_str().ok_or("Invalid resource host")?;
                if !crate::crypto::host_matches_any(host, &prov.hosts) {
                    return Err("NetworkRefused: OAuth host mismatch".into());
                }
                let handle = secrets.register(
                    private
                        .values
                        .get("token")
                        .ok_or("Sign in required")?
                        .clone(),
                    prov.name.clone(),
                    vec![host.into()],
                );
                let mut fields = json!({"access_token":handle});
                secrets.bind(&mut fields, &options["placements"])?;
                let account = json!({"id":c.address,"label":if self.actor.is_some(){"Linked account"}else{&c.label},"method":method,"provider":prov.provider_id,"fields":fields});
                let map = if prov.scope == "app" {
                    &mut app_map
                } else {
                    &mut user_map
                };
                map.insert(prov.requirement.clone(), account);
                continue;
            }
            if matching_links.is_empty() && !prov.many {
                return Err(format!(
                    "AccountRequired: app '{}' requires a linked {} account for '{}'. Link one via `mlink accounts add` + `mlink accounts link`.",
                    app.slug, prov.scope, prov.requirement
                ));
            }

            let mut built_accounts = Vec::new();
            for link in matching_links {
                let Some(acc) = self
                    .db
                    .get_account(&link.account_id)
                    .map_err(|e| e.to_string())?
                else {
                    continue;
                };
                if acc.provider_id != prov.provider_id {
                    return Err(
                        "RequirementMismatch: relink the account for this deployment".into(),
                    );
                }
                let pt = self
                    .vault
                    .decrypt(&acc.id, &acc.encrypted_credentials)
                    .map_err(|e| format!("Failed to decrypt account '{}': {e}", acc.id))?;
                let mut exposed_fields: Value =
                    serde_json::from_slice(&pt).map_err(|_| "Invalid credential record")?;
                let hosts: Vec<String> =
                    serde_json::from_str(&acc.hosts_json).map_err(|_| "Invalid account hosts")?;
                // Only account owners can authorize raw exposure. No such consent
                // is stored today, so even nested fields always become handles.
                fn wrap(
                    v: &mut Value,
                    secrets: &mut SecretHandleRegistry,
                    prov: &DiscoveredProvider,
                    hosts: &[String],
                ) {
                    match v {
                        Value::String(value) => {
                            *value = secrets.register_scoped(
                                std::mem::take(value),
                                prov.name.clone(),
                                hosts.to_vec(),
                                prov.hosts.clone(),
                            )
                        }
                        Value::Array(items) => items
                            .iter_mut()
                            .for_each(|item| wrap(item, secrets, prov, hosts)),
                        Value::Object(items) => items
                            .values_mut()
                            .for_each(|item| wrap(item, secrets, prov, hosts)),
                        _ => {}
                    }
                }
                wrap(&mut exposed_fields, &mut secrets, prov, &hosts);
                secrets.bind(
                    &mut exposed_fields,
                    &prov.methods[&acc.method]["placements"],
                )?;

                built_accounts.push(json!({
                    "id": acc.id,
                    "provider": acc.provider_id,
                    "method": acc.method,
                    "label": if self.actor.is_some(){"Linked account"}else{&acc.label},
                    "fields": exposed_fields,
                }));
            }

            let slot_val = if prov.many {
                Value::Array(built_accounts)
            } else {
                built_accounts.into_iter().next().unwrap_or(Value::Null)
            };

            if prov.scope == "app" {
                app_map.insert(prov.requirement.clone(), slot_val);
            } else {
                user_map.insert(prov.requirement.clone(), slot_val);
            }
        }

        Ok((secrets, Value::Object(app_map), Value::Object(user_map)))
    }

    pub(crate) fn connector_auth_headers(
        &self,
        app_id: &str,
        endpoint: &str,
        registry: &mut SecretHandleRegistry,
    ) -> Result<HashMap<String, String>, String> {
        let mut out = HashMap::new();
        let links = self.resolved_links(app_id)?;
        if links.is_empty() {
            if self.actor.is_some()
                && !self
                    .db
                    .list_account_links(app_id)
                    .map_err(|e| e.to_string())?
                    .is_empty()
            {
                return Err("AccountRequired: choose a personal connector account".into());
            }
            return Ok(out);
        }
        let url = url::Url::parse(endpoint).map_err(|_| "Invalid connector URL")?;
        let host = url.host_str().ok_or("Missing connector host")?;
        for link in links {
            let acc = self
                .db
                .get_account(&link.account_id)
                .map_err(|e| e.to_string())?
                .ok_or("AccountRequired: linked account unavailable")?;
            let allowed: Vec<String> =
                serde_json::from_str(&acc.hosts_json).map_err(|_| "Invalid account hosts")?;
            if !crate::gateway::access::safe_endpoint(&url)
                || !crate::crypto::host_matches_any(host, &allowed)
            {
                return Err(
                    "NetworkRefused: linked account does not allow this connector endpoint".into(),
                );
            }
            let pt = self
                .vault
                .decrypt(&acc.id, &acc.encrypted_credentials)
                .map_err(|_| "Cannot read linked account")?;
            let map: Map<String, Value> =
                serde_json::from_slice(&pt).map_err(|_| "Invalid linked credentials")?;
            let mut resolve = |name: &str, value: &str| -> Result<String, String> {
                let mut fields = json!({"credential":registry.register(value.to_owned(),acc.provider_id.clone(),allowed.clone())});
                registry.bind(
                    &mut fields,
                    &json!([{"kind":"header","name":name,"template":"{{credential}}"}]),
                )?;
                registry
                    .at_location(
                        "POST",
                        host,
                        false,
                        name,
                        fields["credential"].as_str().unwrap_or_default(),
                    )
                    .map(|(value, _)| value)
            };
            if let Some(tok) = map
                .get("token")
                .or_else(|| map.get("apiKey"))
                .or_else(|| map.get("access_token"))
                .and_then(|v| v.as_str())
            {
                out.insert(
                    "Authorization".to_string(),
                    format!("Bearer {}", resolve("Authorization", tok)?),
                );
            }
            if let Some(h) = map.get("headers").and_then(|v| v.as_object()) {
                for (k, v) in h {
                    if let Some(vs) = v.as_str() {
                        out.insert(k.clone(), resolve(k, vs)?);
                    }
                }
            }
        }
        Ok(out)
    }

    async fn invoke_builtin_tool(&self, tool_name: &str, input: Value) -> Result<Value, String> {
        if self.shared()
            && (tool_name.starts_with("apps.import")
                || tool_name == "coreTools.connections.refresh")
        {
            return Err("Use the private operator CLI or a reviewed connection proposal".into());
        }
        if tool_name.starts_with("coreTools.") || tool_name == "mcp.getServer" {
            return Ok(self
                .gateway_call(tool_name, input)
                .await
                .unwrap_or_else(|e| crate::gateway::failure(&e)));
        }
        match tool_name {
            "accounts.createConnectLink" => self.connect_link(&input),
            "apps.list" => {
                let apps = self.db.list_apps().map_err(|e| e.to_string())?;
                Ok(json!({ "apps": apps }))
            }
            "apps.get" => {
                let id = input["app"]
                    .as_str()
                    .ok_or_else(|| "InvalidToolInput: missing 'app'".to_string())?;
                let app = self
                    .db
                    .get_app(id)
                    .map_err(|e| e.to_string())?
                    .ok_or_else(|| format!("App '{id}' not found"))?;
                let links = self
                    .db
                    .list_account_links(&app.id)
                    .map_err(|e| e.to_string())?;
                let manifest = self.load_app_manifest(&app).await.ok();
                Ok(json!({
                    "app": app,
                    "links": links,
                    "toolsCount": manifest.as_ref().map(|m| m.tools.len()).unwrap_or(0),
                    "providers": manifest.as_ref().map(|m| &m.providers),
                }))
            }
            "apps.create" => {
                let name = input["name"]
                    .as_str()
                    .ok_or_else(|| "InvalidToolInput: missing 'name'".to_string())?;
                let slug = input.get("slug").and_then(|v| v.as_str());
                let files: Vec<SourceFile> = serde_json::from_value(input["files"].clone())
                    .map_err(|e| format!("InvalidToolInput: invalid 'files': {e}"))?;
                let deploy = input
                    .get("deploy")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(true);
                self.create_app(name, slug, files, deploy).await
            }
            "apps.source" => {
                let id = input["app"]
                    .as_str()
                    .ok_or_else(|| "InvalidToolInput: missing 'app'".to_string())?;
                let app = self
                    .db
                    .get_app(id)
                    .map_err(|e| e.to_string())?
                    .ok_or_else(|| format!("App '{id}' not found"))?;
                let files = self
                    .db
                    .get_head_source_files(&app)
                    .map_err(|e| e.to_string())?;
                Ok(json!({
                    "app": app.id,
                    "commit": app.head_commit,
                    "files": files,
                }))
            }
            "apps.commit" => {
                let id = input["app"]
                    .as_str()
                    .ok_or_else(|| "InvalidToolInput: missing 'app'".to_string())?;
                let files: Vec<SourceFile> = serde_json::from_value(input["files"].clone())
                    .map_err(|e| format!("InvalidToolInput: invalid 'files': {e}"))?;
                let message = input
                    .get("message")
                    .and_then(|v| v.as_str())
                    .unwrap_or("Update source");
                let expected = input.get("expected").and_then(|v| v.as_str());
                self.commit_app(id, files, message, expected).await
            }
            "apps.deploy" => {
                let id = input["app"]
                    .as_str()
                    .ok_or_else(|| "InvalidToolInput: missing 'app'".to_string())?;
                let commit = input.get("commit").and_then(|v| v.as_str());
                let files = input
                    .get("files")
                    .map(|v| serde_json::from_value::<Vec<SourceFile>>(v.clone()))
                    .transpose()
                    .map_err(|e| format!("InvalidToolInput: invalid 'files': {e}"))?;
                let message = input.get("message").and_then(|v| v.as_str());
                self.deploy_app(id, commit, files, message).await
            }
            "apps.history" => {
                let id = input["app"]
                    .as_str()
                    .ok_or_else(|| "InvalidToolInput: missing 'app'".to_string())?;
                let app = self
                    .db
                    .get_app(id)
                    .map_err(|e| e.to_string())?
                    .ok_or_else(|| format!("App '{id}' not found"))?;
                let limit = input.get("limit").and_then(|v| v.as_u64()).unwrap_or(20) as usize;
                let commits = self
                    .db
                    .list_commits(&app.id, limit)
                    .map_err(|e| e.to_string())?;
                let deployments = self
                    .db
                    .list_deployments(&app.id)
                    .map_err(|e| e.to_string())?;
                Ok(json!({
                    "app": app.id,
                    "activeDeployment": app.active_deployment,
                    "commits": commits.into_iter().map(|c| json!({
                        "hash": c.hash,
                        "parent": c.parent,
                        "message": c.message,
                        "createdAt": c.created_at,
                    })).collect::<Vec<_>>(),
                    "deployments": deployments,
                }))
            }
            "apps.rollback" => {
                let id = input["app"]
                    .as_str()
                    .ok_or_else(|| "InvalidToolInput: missing 'app'".to_string())?;
                let dep = input["deployment"]
                    .as_str()
                    .ok_or_else(|| "InvalidToolInput: missing 'deployment'".to_string())?;
                self.rollback_app(id, dep).await
            }
            "apps.copy" => {
                let id = input["app"]
                    .as_str()
                    .ok_or_else(|| "InvalidToolInput: missing 'app'".to_string())?;
                let name = input["name"]
                    .as_str()
                    .ok_or_else(|| "InvalidToolInput: missing 'name'".to_string())?;
                self.copy_app(id, name).await
            }
            "apps.delete" => {
                let id = input["app"]
                    .as_str()
                    .ok_or_else(|| "InvalidToolInput: missing 'app'".to_string())?;
                self.delete_app(id).await
            }
            "apps.importMcp" => {
                let name = input["name"]
                    .as_str()
                    .ok_or_else(|| "InvalidToolInput: missing 'name'".to_string())?;
                let slug = input.get("slug").and_then(|v| v.as_str());
                let headers: HashMap<String, String> = input
                    .get("headers")
                    .and_then(|v| serde_json::from_value(v.clone()).ok())
                    .unwrap_or_default();
                if input.get("command").is_some() || input.get("args").is_some() {
                    return Err(
                        "InvalidToolInput: register local stdio providers through the trusted CLI"
                            .into(),
                    );
                }
                let url = input["url"]
                    .as_str()
                    .ok_or("InvalidToolInput: missing url")?;
                let cfg = McpConnectorConfig::Http {
                    url: url.to_string(),
                    headers,
                    auth_account_requirement: None,
                };
                self.import_mcp_app(name, slug, cfg).await
            }
            "apps.importOpenApi" => {
                let name = input["name"]
                    .as_str()
                    .ok_or_else(|| "InvalidToolInput: missing 'name'".to_string())?;
                let slug = input.get("slug").and_then(|v| v.as_str());
                let base_url = input.get("baseUrl").and_then(|v| v.as_str());
                let headers: HashMap<String, String> = input
                    .get("headers")
                    .and_then(|v| serde_json::from_value(v.clone()).ok())
                    .unwrap_or_default();
                let auth = serde_json::from_value::<crate::connectors::openapi::OpenApiAuth>(
                    input.clone(),
                )
                .map_err(|_| "Invalid OpenAPI credential settings")?;
                let spec_raw = if let Some(s) = input.get("spec").and_then(|v| v.as_str()) {
                    s.to_string()
                } else if let Some(url) = input.get("specUrl").and_then(|v| v.as_str()) {
                    crate::connectors::openapi::fetch_spec(self, url, &headers, base_url).await?
                } else {
                    return Err("InvalidToolInput: provide either 'spec' or 'specUrl'".to_string());
                };
                self.import_openapi_with_auth(name, slug, &spec_raw, base_url, headers, auth)
                    .await
            }
            "apps.importGraphQl" => {
                let name = input["name"]
                    .as_str()
                    .ok_or_else(|| "InvalidToolInput: missing 'name'".to_string())?;
                let slug = input.get("slug").and_then(|v| v.as_str());
                let endpoint = input["endpoint"]
                    .as_str()
                    .ok_or_else(|| "InvalidToolInput: missing 'endpoint'".to_string())?;
                let headers: HashMap<String, String> = input
                    .get("headers")
                    .and_then(|v| serde_json::from_value(v.clone()).ok())
                    .unwrap_or_default();
                self.import_graphql_app(name, slug, endpoint, headers).await
            }
            "accounts.list" => {
                let provider = input.get("provider").and_then(|v| v.as_str());
                Ok(json!({ "accounts": self.list_accounts_redacted(provider)? }))
            }
            "accounts.link" => {
                let app = input["app"].as_str().ok_or("missing 'app'")?;
                let scope = input
                    .get("scope")
                    .and_then(|v| v.as_str())
                    .unwrap_or("user");
                let req = input["requirement"]
                    .as_str()
                    .ok_or("missing 'requirement'")?;
                let acc = input["account"].as_str().ok_or("missing 'account'")?;
                self.link_account_to_app(app, scope, req, acc).await
            }
            "accounts.unlink" => {
                let app = input["app"].as_str().ok_or("missing 'app'")?;
                let scope = input
                    .get("scope")
                    .and_then(|v| v.as_str())
                    .unwrap_or("user");
                let req = input["requirement"]
                    .as_str()
                    .ok_or("missing 'requirement'")?;
                let acc = input["account"].as_str().ok_or("missing 'account'")?;
                self.unlink_account_from_app(app, scope, req, acc).await
            }
            "activity.list" => {
                let limit = input.get("limit").and_then(|v| v.as_u64()).unwrap_or(30) as usize;
                let calls = self.db.list_tool_calls(limit).map_err(|e| e.to_string())?;
                Ok(json!({ "calls": calls }))
            }
            "schedules.list" => {
                let app = input.get("app").and_then(|v| v.as_str());
                let schedules = self.db.list_schedules(app).map_err(|e| e.to_string())?;
                Ok(json!({ "schedules": schedules }))
            }
            "status.get" => Ok(self.status_snapshot().await),
            other => Err(format!(
                "UnknownTool: builtin tool 'link.{other}' not found"
            )),
        }
    }

    pub async fn status_snapshot(&self) -> Value {
        let apps = self.db.list_apps().unwrap_or_default();
        // Count published rows without inflating every schema just to sample memory.
        let total_tools = self
            .db
            .lock()
            .query_row("SELECT count(*) FROM tool_search_fts", [], |r| {
                r.get::<_, i64>(0)
            })
            .unwrap_or_default();
        self.db.shrink_memory();
        crate::runtime::reclaim_allocator_memory();
        let accounts = self.db.list_accounts(None).unwrap_or_default().len();
        let pending = self.list_pending_approvals().len();
        let rss_kb = current_rss_kb();
        let footprint_kb = current_phys_footprint_kb().unwrap_or(rss_kb);
        json!({
            "name": "link",
            "version": env!("CARGO_PKG_VERSION"),
            "pid": std::process::id(),
            "rssKb": rss_kb,
            "rssMb": ((rss_kb as f64 / 1024.0) * 100.0).round() / 100.0,
            "physFootprintKb": footprint_kb,
            "physFootprintMb": ((footprint_kb as f64 / 1024.0) * 100.0).round() / 100.0,
            "appsCount": apps.len(),
            "toolsCount": total_tools,
            "accountsCount": accounts,
            "pendingApprovals": pending,
            "approvalMode": self.config.approval_mode,
            "dataDir": self.config.data_dir,
        })
    }

    fn allocate_unique_slug(&self, seed: &str) -> Result<String, String> {
        let base = if validate_slug(seed) {
            seed.to_string()
        } else {
            slugify(seed)
        };
        if self.db.get_app(&base).map_err(|e| e.to_string())?.is_none() && base != "executor" {
            return Ok(base);
        }
        for n in 2..1000 {
            let candidate = format!("{base}-{n}");
            if self
                .db
                .get_app(&candidate)
                .map_err(|e| e.to_string())?
                .is_none()
            {
                return Ok(candidate);
            }
        }
        Err("Unable to allocate unique app slug".to_string())
    }

    pub(crate) fn account_labels_for_app(&self, app_id: &str) -> Vec<String> {
        if self.actor.is_some() {
            return vec![];
        }
        let Ok(links) = self.db.list_account_links(app_id) else {
            return Vec::new();
        };
        let mut labels = Vec::new();
        for l in links {
            if let Ok(Some(acc)) = self.db.get_account(&l.account_id) {
                labels.push(format!("{}: {}", l.requirement, acc.label));
            }
        }
        labels
    }
}

#[derive(Clone)]
struct EngineCodeModeBridge {
    engine: LinkEngine,
    handle: tokio::runtime::Handle,
    step_tx: mpsc::Sender<CodeModeStep>,
    end: Instant,
    waited: Arc<Mutex<Duration>>,
}

impl CodeModeBridge for EngineCodeModeBridge {
    fn human_wait(&self) -> Duration {
        *self.waited.lock().unwrap()
    }
    fn cancelled(&self) -> bool {
        self.step_tx.is_closed()
            || Instant::now() >= self.end + self.human_wait()
            || self
                .engine
                .cancelled
                .load(std::sync::atomic::Ordering::Acquire)
    }
    fn search(&self, args: Value) -> Result<Value, String> {
        self.dispatch(self.engine.mcp_search(args))
    }

    fn describe(&self, paths: Vec<String>) -> Result<Value, String> {
        self.dispatch(self.engine.mcp_describe(paths))
    }

    fn call_tool(&self, path: &str, input: Value) -> Result<Value, String> {
        if let Some((plan, grant)) = self.engine.operation_at(path)? {
            let parent = self.clone();
            let operation_path = path.to_owned();
            self.engine
                .record("operation.invoke", "attempted", None, None, None)?;
            let result = plan.execute(
                input,
                Arc::new(move |step, input| {
                    let mut worker = parent.clone();
                    worker.engine = parent.engine.operation_executor(grant.as_deref())?;
                    worker.engine.check_operation_step(step)?;
                    worker.engine.operation_hosts = Some(step.destinations.clone());
                    worker.engine.pinned_deployment = Some(step.deployment.clone());
                    let result = worker.trusted_call(&step.path, input, Some(step))?;
                    parent.engine.operation_executor(grant.as_deref())?;
                    Ok(result)
                }),
                self.engine.config.js_memory_limit_bytes,
                self.engine.config.timeout_ms,
                Some(Arc::new(self.clone())),
            );
            self.engine.revalidate()?;
            self.engine.record(
                &operation_path,
                if result.is_ok() {
                    "completed"
                } else {
                    "failed"
                },
                None,
                None,
                None,
            )?;
            return result;
        }
        self.trusted_call(path, input, None)
    }
}

impl EngineCodeModeBridge {
    // The receiver lives in the pending request during human waits. Its drop
    // cancels just this program, without setting the parent's shared flag.
    fn bind_worker(&self, runner: &mut LinkEngine) -> Result<(), String> {
        if self.cancelled() {
            return Err("Execution interrupted".into());
        }
        let tx = self.step_tx.clone();
        let parent = self.engine.cancelled.clone();
        runner.deadline =
            crate::limits::Deadline::worker(self.end + self.human_wait(), move || {
                tx.is_closed() || parent.load(std::sync::atomic::Ordering::Acquire)
            });
        Ok(())
    }
    fn dispatch<T>(
        &self,
        call: impl std::future::Future<Output = Result<T, String>>,
    ) -> Result<T, String> {
        self.handle.block_on(async {
            tokio::select! {
                biased;
                _ = self.step_tx.closed() => Err("Execution cancelled".into()),
                _ = tokio::time::sleep_until((self.end + self.human_wait()).into()) => Err("Execution interrupted".into()),
                result = call => result,
            }
        })
    }
    fn trusted_call(
        &self,
        path: &str,
        input: Value,
        step: Option<&crate::packages::operation::Step>,
    ) -> Result<Value, String> {
        // Pin the target before evaluating it, not after a reviewer has answered.
        // Keep both the pin and the reviewer local to this call in the program.
        let (app, tool) = self.engine.resolve_target(path)?;
        let mut runner = self.engine.clone();
        self.bind_worker(&mut runner)?;
        if runner.pinned_deployment.is_none() {
            runner.pinned_deployment = app.active_deployment.clone();
        }
        let delegated =
            step.is_some() && runner.actor.as_ref().is_some_and(|a| a.role == "service");
        let mut approved = false;
        let mut answers = Vec::new();
        let mut outcome = if step.is_some_and(|s| s.effect == "write") {
            ToolExecOutcome::ApprovalRequired {
                message: format!("Allow this reviewed operation to call {path} once?"),
            }
        } else {
            self.dispatch(runner.invoke_resolved(&app, &tool, input.clone(), false, None, false))?
        };
        loop {
            let (request_id, status, message, requested_schema) = match outcome {
                ToolExecOutcome::Completed(value) => return Ok(value),
                _ if delegated => {
                    return Err("Delegated read cannot prompt for more authority".into());
                }
                ToolExecOutcome::ApprovalRequired { message } if !approved => (
                    new_approval_id(),
                    "approval-required",
                    message,
                    json!({"type":"object","properties":{}}),
                ),
                ToolExecOutcome::ApprovalRequired { message } => return Err(message),
                ToolExecOutcome::InputRequired {
                    message,
                    requested_schema,
                } => (
                    new_elicitation_id(),
                    "input-required",
                    message,
                    requested_schema,
                ),
            };
            let (answer_tx, answer_rx) = oneshot::channel();
            self.step_tx
                .blocking_send(CodeModeStep::Paused {
                    input: input.clone(),
                    request_id,
                    status: status.into(),
                    app: app.id.clone(),
                    tool: tool.clone(),
                    message,
                    requested_schema,
                    deployment: app.active_deployment.clone(),
                    answer_tx,
                })
                .map_err(|_| "Execution cancelled")?;
            let waiting = Instant::now();
            let (answer, reviewer) = self
                .handle
                .block_on(async move {
                    tokio::time::timeout(Duration::from_secs(APPROVAL_TTL_SECS as u64), answer_rx)
                        .await
                })
                .map_err(|_| "Request expired")?
                .map_err(|_| "Request cancelled")?;
            *self.waited.lock().unwrap() += waiting.elapsed();
            self.bind_worker(&mut runner)?;
            if status == "approval-required" {
                if answer.action != "accept" {
                    return Err(format!("Tool call {}ed by user", answer.action));
                }
                approved = true;
                runner.audit.reviewer = reviewer;
                answers.clear();
            } else {
                answers.push(answer.into_elicitation());
            }
            if let Some(step) = step {
                runner.check_operation_step(step)?;
            }
            // Re-resolve on every resume so check_profile compares the live deployment to the pin.
            outcome = self.dispatch(runner.invoke_tool_path_inline(
                path,
                input.clone(),
                approved,
                (!answers.is_empty()).then(|| Value::Array(answers.clone())),
            ))?;
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn format_pause_payload(
    status: &str,
    request_id: &str,
    expires_at: i64,
    app_id: &str,
    tool_name: &str,
    message: &str,
    requested_schema: Value,
    input: Value,
) -> Value {
    if status == "approval-required" {
        json!({
            "status": "approval-required",
            "requestId": request_id,
            "expiresAt": expires_at,
            "elicitation": {
                "mode": "form",
                "message": message,
                "requestedSchema": { "type": "object", "properties": {} }
            },
            "invocation": {
                "app": app_id,
                "tool": tool_name,
                "input": preview(input),
                "owner": "local",
                "accounts": { "app": {}, "user": {} }
            }
        })
    } else {
        json!({
            "status": "input-required",
            "requestId": request_id,
            "expiresAt": expires_at,
            "elicitation": {
                "mode": "form",
                "message": message,
                "requestedSchema": requested_schema,
            },
            "tool": { "app": app_id, "tool": tool_name }
        })
    }
}

pub fn canonicalize_tool_path(raw: &str) -> String {
    let trimmed = raw.trim();
    let with_prefix = if trimmed.starts_with("tools.") {
        trimmed.to_string()
    } else {
        format!("tools.{trimmed}")
    };
    if let Some(rest) = with_prefix.strip_prefix("tools.executor.") {
        format!("tools.link.{rest}")
    } else {
        with_prefix
    }
}

fn nearest_paths(target: &str, candidates: &[String], max_results: usize) -> Vec<String> {
    let mut scored: Vec<(usize, &String)> = candidates
        .iter()
        .map(|c| (levenshtein(target, c), c))
        .collect();
    scored.sort_by_key(|(d, _)| *d);
    scored
        .into_iter()
        .take(max_results)
        .map(|(_, s)| s.clone())
        .collect()
}

fn levenshtein(a: &str, b: &str) -> usize {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    let mut curr = vec![0; b.len() + 1];
    for (i, ca) in a.iter().enumerate() {
        curr[0] = i + 1;
        for (j, cb) in b.iter().enumerate() {
            let cost = if ca == cb { 0 } else { 1 };
            curr[j + 1] = (prev[j + 1] + 1).min(curr[j] + 1).min(prev[j] + cost);
        }
        std::mem::swap(&mut prev, &mut curr);
    }
    prev[b.len()]
}

/// Measure current process resident set size (RSS) in KiB (works on macOS and Linux).
pub fn current_rss_kb() -> u64 {
    #[cfg(target_os = "macos")]
    {
        // Query true live resident size via proc_pidinfo(PROC_PIDTASKINFO) (matches `ps -o rss=`)
        let mut info: libc::proc_taskinfo = unsafe { std::mem::zeroed() };
        let size = std::mem::size_of::<libc::proc_taskinfo>() as libc::c_int;
        let ret = unsafe {
            libc::proc_pidinfo(
                libc::getpid(),
                libc::PROC_PIDTASKINFO,
                0,
                (&mut info as *mut libc::proc_taskinfo).cast::<libc::c_void>(),
                size,
            )
        };
        if ret == size {
            return info.pti_resident_size / 1024;
        }
        let mut usage: libc::rusage = unsafe { std::mem::zeroed() };
        if unsafe { libc::getrusage(libc::RUSAGE_SELF, &mut usage) } == 0 {
            return (usage.ru_maxrss as u64) / 1024;
        }
        0
    }
    #[cfg(target_os = "linux")]
    {
        if let Ok(statm) = std::fs::read_to_string("/proc/self/statm") {
            if let Some(pages_str) = statm.split_whitespace().nth(1) {
                if let Ok(pages) = pages_str.parse::<u64>() {
                    let page_size = unsafe { libc::sysconf(libc::_SC_PAGESIZE) } as u64;
                    return (pages * page_size) / 1024;
                }
            }
        }
        0
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    {
        0
    }
}

/// Measure physical dirty footprint in KiB on macOS (`ri_phys_footprint`, matching `footprint` & Activity Monitor).
pub fn current_phys_footprint_kb() -> Option<u64> {
    #[cfg(target_os = "macos")]
    {
        let mut info: libc::rusage_info_v2 = unsafe { std::mem::zeroed() };
        let ret = unsafe {
            libc::proc_pid_rusage(
                libc::getpid(),
                libc::RUSAGE_INFO_V2,
                (&mut info as *mut libc::rusage_info_v2).cast::<*mut libc::c_void>(),
            )
        };
        if ret == 0 && info.ri_phys_footprint > 0 {
            return Some(info.ri_phys_footprint / 1024);
        }
        None
    }
    #[cfg(not(target_os = "macos"))]
    {
        None
    }
}
