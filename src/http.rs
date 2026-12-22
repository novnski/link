use crate::connectors::McpConnectorConfig;
use crate::db::SourceFile;
use crate::engine::{LinkEngine, ResumeResponse};
use crate::mcp::protocol::handle_mcp_payload;
use crate::scheduler::spawn_scheduler;
use axum::{
    Json, Router,
    body::Bytes,
    extract::{Path, Query, State},
    http::{HeaderMap, HeaderValue, StatusCode},
    response::{IntoResponse, Response},
    routing::{delete, get, post},
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::net::SocketAddr;
use tokio::net::TcpListener;

pub fn build_router(engine: LinkEngine) -> Router {
    Router::new()
        .route("/api/gateway/bridge", get(crate::mcp::combine::describe))
        .route("/v1/device", post(crate::workspace::device_action))
        .route(
            "/v1/library",
            post(
                |State(e): State<LinkEngine>, Json(v): Json<Value>| async move {
                    to_api_response(e.library_action(&v).await)
                },
            ),
        )
        .route(
            "/client/v1/library",
            post(
                |State(e): State<LinkEngine>,
                 axum::Extension(a): axum::Extension<crate::workspace::Actor>,
                 Json(v): Json<Value>| async move {
                    let Ok(scoped) = e.acting(a) else {
                        return StatusCode::FORBIDDEN.into_response();
                    };
                    to_api_response(scoped.library_action(&v).await)
                },
            ),
        )
        .route("/client/v1/tui", get(client_tui))
        .route("/client/v1/apps/{id}", get(client_tools))
        .route("/client/v1/tools/{op}", post(client_call))
        .route(
            "/v1/proposals",
            post(
                |State(e): State<LinkEngine>, Json(v): Json<Value>| async move {
                    to_api_response(e.propose(v).await)
                },
            ),
        )
        .route("/v1/browser-login", post(crate::browser::issue))
        .route("/v1/audit", get(crate::audit::handler))
        .route("/v1/limits", post(crate::limits::api))
        .route(
            "/v1/packages",
            post(crate::packages::api).layer(axum::extract::DefaultBodyLimit::max(
                crate::skill_registry::HTTP_LIMIT,
            )),
        )
        .route(
            "/v1/bindings",
            post(
                |State(e): State<LinkEngine>, Json(input): Json<Value>| async move {
                    to_api_response(e.binding_control(input).await)
                },
            ),
        )
        .route(
            "/v1/policy",
            post(
                |State(e): State<LinkEngine>, Json(cmd): Json<crate::policy::Command>| async move {
                    to_api_response(e.policy_control(cmd).await)
                },
            ),
        )
        .route(
            "/v1/directory",
            post(
                |State(e): State<LinkEngine>, Json(input): Json<Value>| async move {
                    to_api_response(e.directory_control(input))
                },
            ),
        )
        .route(
            "/v1/events",
            post(
                |State(e): State<LinkEngine>, Json(v): Json<Value>| async move {
                    to_api_response(e.events_control(v))
                },
            ),
        )
        .route(
            "/v1/workflows",
            post(
                |State(e): State<LinkEngine>, Json(input): Json<Value>| async move {
                    to_api_response(e.workflow_control(input))
                },
            ),
        )
        .route("/v1/workspace", post(crate::workspace::manage))
        .route("/v1/pair", post(crate::workspace::pair))
        .route("/v1/me", get(crate::workspace::me))
        .route("/health", get(health_handler))
        .route(
            "/v1/desk",
            get(|State(e): State<LinkEngine>| async move { to_api_response(e.desk()) }),
        )
        .route(
            "/v1/diagnostics",
            get(|State(e): State<LinkEngine>| async move { to_api_response(e.diagnostics()) }),
        )
        .route(
            "/v1/approvals/grants",
            post(
                |State(e): State<LinkEngine>, Json(v): Json<Value>| async move {
                    to_api_response(e.grant_list(v["clear"].as_str().unwrap_or("")))
                },
            ),
        )
        .route(
            "/api/gateway/subscriptions",
            get(crate::mcp::subscriptions::stats),
        )
        .route(
            "/mcp/{profile}",
            post(profile_mcp)
                .get(crate::mcp::subscriptions::companion)
                .delete(crate::mcp::subscriptions::companion),
        )
        .route(
            "/mcp",
            post(mcp_post_handler)
                .get(crate::mcp::subscriptions::companion)
                .delete(crate::mcp::subscriptions::companion),
        )
        // Same authenticated service as /mcp.
        .route("/v1/status", get(status_handler))
        .route(
            "/v1/skills/registry",
            post(registry_handler).layer(axum::extract::DefaultBodyLimit::max(
                crate::skill_registry::HTTP_LIMIT,
            )),
        )
        .route(
            "/v1/skills/publish",
            post(crate::skill_author::publish).layer(axum::extract::DefaultBodyLimit::max(
                crate::skill_registry::HTTP_LIMIT,
            )),
        )
        .route("/v1/skills/history", get(crate::skill_author::history))
        .route("/v1/skills/manifest", get(crate::skill_catalog::manifest))
        .route("/v1/skills/content", get(crate::skill_catalog::content))
        .route("/v1/skills/diff", post(crate::skill_catalog::diff))
        .route("/v1/skills", get(skills_handler).post(skills_post_handler))
        .route("/v1/tools/search", post(tools_search_handler))
        .route("/v1/tools/describe", post(tools_describe_handler))
        .route("/v1/tools/call", post(tools_call_handler))
        .route("/v1/tools/execute", post(tools_execute_handler))
        .route("/v1/tools/resume", post(tools_resume_handler))
        .route("/v1/apps", get(apps_list_handler).post(apps_create_handler))
        .route(
            "/v1/apps/{app}",
            get(apps_get_handler).delete(apps_delete_handler),
        )
        .route("/v1/apps/{app}/source", get(apps_source_handler))
        .route("/v1/apps/{app}/commits", post(apps_commit_handler))
        .route("/v1/apps/{app}/deploy", post(apps_deploy_handler))
        .route("/v1/apps/{app}/rollback", post(apps_rollback_handler))
        .route("/v1/apps/{app}/history", get(apps_history_handler))
        .route("/v1/apps/{app}/copy", post(apps_copy_handler))
        .route("/v1/apps/import/mcp", post(apps_import_mcp_handler))
        .route("/v1/apps/import/openapi", post(apps_import_openapi_handler))
        .route("/v1/apps/import/graphql", post(apps_import_graphql_handler))
        .route(
            "/v1/accounts",
            get(accounts_list_handler).post(accounts_add_handler),
        )
        .route("/v1/accounts/{account}", delete(accounts_delete_handler))
        .route("/v1/accounts/link", post(accounts_link_handler))
        .route("/v1/accounts/unlink", post(accounts_unlink_handler))
        .route("/v1/approvals", get(approvals_list_handler))
        .route("/v1/approvals/{request_id}", post(approvals_decide_handler))
        .route("/v1/activity", get(activity_list_handler))
        .route("/v1/schedules", get(schedules_list_handler))
        .merge(crate::gateway::routes::routes())
        .layer(axum::middleware::from_fn_with_state(
            engine.clone(),
            crate::gateway::access::guard,
        ))
        .with_state(engine)
}

pub async fn serve(mut engine: LinkEngine) -> Result<(), String> {
    let addr: SocketAddr = format!("{}:{}", engine.config.host, engine.config.port)
        .parse()
        .map_err(|e| format!("Invalid bind address: {e}"))?;

    let listener = TcpListener::bind(addr)
        .await
        .map_err(|e| format!("Failed to bind {addr}: {e}"))?;

    crate::directory::startup(&engine)?;
    let _registration = crate::cli::daemon::publish(&engine.config)?;
    // A daemon holds the shared snapshot lock only while processing work.
    engine.activity.take();
    crate::workflows::start(engine.clone())?;
    crate::events::start(engine.clone())?;
    spawn_scheduler(engine.clone());
    let cleanup = engine.clone();
    tokio::spawn(async move {
        loop {
            tokio::time::sleep(std::time::Duration::from_secs(60)).await;
            let Ok(_activity) = crate::backup::activity(&cleanup.config.data_dir) else {
                continue;
            };
            cleanup.list_pending_approvals();
            let _ = crate::browser::prune(&cleanup.db.lock());
        }
    });

    let gateway = engine.gateway.clone();
    let app = build_router(engine);
    axum::serve(
        listener,
        app.into_make_service_with_connect_info::<SocketAddr>(),
    )
    .with_graceful_shutdown(async move {
        shutdown_signal().await;
        gateway.stopping.send_replace(true);
    })
    .await
    .map_err(|e| format!("HTTP server error: {e}"))
}

async fn shutdown_signal() {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };
    #[cfg(unix)]
    let terminate = async {
        if let Ok(mut sig) =
            tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        {
            sig.recv().await;
        }
    };
    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();

    tokio::select! {
        _ = ctrl_c => {},
        _ = terminate => {},
    }
}

async fn health_handler() -> impl IntoResponse {
    crate::gateway::routes::service().await
}

async fn status_handler(State(engine): State<LinkEngine>) -> impl IntoResponse {
    Json(engine.status_snapshot().await)
}

async fn profile_mcp(
    State(e): State<LinkEngine>,
    Path(slug): Path<String>,
    actor: Option<axum::Extension<crate::workspace::Actor>>,
    q: Query<HashMap<String, String>>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let Ok(scope) = e.profile(&slug, None) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    mcp_post_handler(State(e.scoped(scope)), actor, q, headers, body)
        .await
        .into_response()
}

async fn mcp_post_handler(
    State(mut engine): State<LinkEngine>,
    actor: Option<axum::Extension<crate::workspace::Actor>>,
    Query(options): Query<HashMap<String, String>>,
    headers: HeaderMap,
    body: Bytes,
) -> impl IntoResponse {
    let route = engine
        .scope
        .as_ref()
        .map_or_else(|| "/mcp".to_owned(), |s| format!("/mcp/{}", s.slug));
    if let Some(axum::Extension(a)) = actor {
        let Ok(scoped) = engine.acting(a) else {
            return StatusCode::UNAUTHORIZED.into_response();
        };
        engine = scoped;
    }
    if let Some(mode) = options.get("tool_mode") {
        if !matches!(mode.as_str(), "codemode" | "direct" | "per-app") {
            return StatusCode::BAD_REQUEST.into_response();
        }
        engine.config.tool_mode = Some(mode.clone());
    }
    let payload: Value = match serde_json::from_slice(&body) {
        Ok(v) => v,
        Err(e) => {
            return (
                StatusCode::OK,
                Json(json!({
                    "jsonrpc": "2.0",
                    "id": Value::Null,
                    "error": { "code": -32700, "message": format!("Parse error: {e}") }
                })),
            )
                .into_response();
        }
    };
    let seen = crate::library::clients::Observation::http(&engine, &route, &headers, &payload);
    let response = mcp_dispatch(engine.clone(), route.clone(), options, headers, payload).await;
    if response.status().is_success()
        && let Some(seen) = seen
    {
        seen.finish_http(&engine, &route, response.headers());
    }
    response
}

async fn mcp_dispatch(
    engine: LinkEngine,
    route: String,
    options: HashMap<String, String>,
    headers: HeaderMap,
    payload: Value,
) -> Response {
    if let Some(error) = crate::mcp::modern::batch_error(&payload) {
        return (StatusCode::BAD_REQUEST, Json(error)).into_response();
    }
    if crate::mcp::modern::selected(&payload)
        || headers
            .get("mcp-protocol-version")
            .is_some_and(|v| v == crate::mcp::modern::VERSION)
    {
        if let Err(error) = crate::mcp::modern::validate_http(&headers, &payload) {
            return (StatusCode::BAD_REQUEST, Json(error)).into_response();
        }
        if payload["method"] == "subscriptions/listen" {
            return crate::mcp::subscriptions::modern(engine, &headers, &payload).await;
        }
        return match crate::mcp::modern::handle(&engine, payload).await {
            Some(reply) => crate::mcp::modern::http_response(reply),
            None => StatusCode::ACCEPTED.into_response(),
        };
    }
    if headers.get("mcp-protocol-version").is_some_and(|v| {
        !crate::mcp::protocol::SUPPORTED_PROTOCOL_VERSIONS.contains(&v.to_str().unwrap_or(""))
    }) || headers
        .get("mcp-method")
        .is_some_and(|v| v.to_str().ok() != payload["method"].as_str())
        || headers
            .get("mcp-name")
            .is_some_and(|v| v.to_str().ok() != payload["params"]["name"].as_str())
    {
        return StatusCode::BAD_REQUEST.into_response();
    }
    if let Some(r) = crate::mcp::subscriptions::session(&engine, &route, &headers, &payload).await {
        return r;
    }
    if options
        .get("elicitation_mode")
        .is_some_and(|s| s == "native")
    {
        return crate::mcp::interactive::native_http(engine, &route, payload, &headers).await;
    }
    let init = payload["method"] == "initialize" && payload["id"] != Value::Null;
    let mut resp = match handle_mcp_payload(&engine, payload).await {
        Some(mut r) => {
            if options
                .get("elicitation_mode")
                .is_some_and(|s| s == "browser")
            {
                engine.browser_prompt(&mut r);
            }
            (StatusCode::OK, Json(r)).into_response()
        }
        None => StatusCode::ACCEPTED.into_response(),
    };
    if init {
        if crate::mcp::subscriptions::attach(&engine, &route, &mut resp).is_err() {
            return StatusCode::SERVICE_UNAVAILABLE.into_response();
        }
    } else if let Some(sid) = headers.get("mcp-session-id")
        && let Ok(val) = HeaderValue::from_bytes(sid.as_bytes())
    {
        resp.headers_mut().insert("mcp-session-id", val);
    }
    resp
}

#[derive(Deserialize)]
struct SkillsQuery {
    app: Option<String>,
    name: Option<String>,
    file: Option<String>,
}

async fn registry_handler(
    State(engine): State<LinkEngine>,
    Json(request): Json<crate::skill_registry::Request>,
) -> Response {
    to_api_response(
        tokio::task::spawn_blocking(move || engine.registry(request))
            .await
            .unwrap_or_else(|_| Err("Skill registry interrupted".into())),
    )
}

async fn skills_handler(
    State(engine): State<LinkEngine>,
    Query(q): Query<SkillsQuery>,
) -> impl IntoResponse {
    let mut args = json!({});
    if let Some(a) = q.app {
        args["app"] = Value::String(a);
    }
    if let Some(n) = q.name {
        args["name"] = Value::String(n);
    }
    if let Some(f) = q.file {
        args["file"] = Value::String(f);
    }
    to_api_response(engine.mcp_skills(args).await)
}

async fn skills_post_handler(
    State(engine): State<LinkEngine>,
    Json(args): Json<Value>,
) -> impl IntoResponse {
    to_api_response(engine.mcp_skills(args).await)
}

async fn tools_search_handler(
    State(engine): State<LinkEngine>,
    Json(args): Json<Value>,
) -> impl IntoResponse {
    to_api_response(engine.mcp_search(args).await)
}

#[derive(Deserialize)]
struct DescribeReq {
    paths: Vec<String>,
}

async fn tools_describe_handler(
    State(engine): State<LinkEngine>,
    Json(req): Json<DescribeReq>,
) -> impl IntoResponse {
    to_api_response(engine.mcp_describe(req.paths).await)
}

async fn tools_call_handler(
    State(engine): State<LinkEngine>,
    Json(args): Json<Value>,
) -> impl IntoResponse {
    to_api_response(engine.mcp_call(args).await)
}

#[derive(Deserialize)]
struct ExecuteReq {
    code: String,
}

async fn tools_execute_handler(
    State(engine): State<LinkEngine>,
    Json(req): Json<ExecuteReq>,
) -> impl IntoResponse {
    to_api_response(engine.mcp_execute(req.code).await)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ResumeReq {
    request_id: String,
    response: ResumeResponse,
}

async fn tools_resume_handler(
    State(engine): State<LinkEngine>,
    Json(req): Json<ResumeReq>,
) -> impl IntoResponse {
    to_api_response(engine.mcp_resume(&req.request_id, req.response).await)
}

async fn apps_list_handler(State(engine): State<LinkEngine>) -> impl IntoResponse {
    match engine.db.list_apps() {
        Ok(apps) => (StatusCode::OK, Json(json!({ "apps": apps }))).into_response(),
        Err(e) => err_resp(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()),
    }
}

#[derive(Deserialize)]
struct CreateAppReq {
    name: String,
    slug: Option<String>,
    files: Vec<SourceFile>,
    #[serde(default = "default_true")]
    deploy: bool,
}

fn default_true() -> bool {
    true
}

async fn apps_create_handler(
    State(engine): State<LinkEngine>,
    Json(req): Json<CreateAppReq>,
) -> impl IntoResponse {
    to_api_response(
        engine
            .create_app(&req.name, req.slug.as_deref(), req.files, req.deploy)
            .await,
    )
}

async fn apps_get_handler(
    State(engine): State<LinkEngine>,
    Path(app_id): Path<String>,
) -> impl IntoResponse {
    match engine.db.get_app(&app_id) {
        Ok(Some(app)) => {
            let links = engine.db.list_account_links(&app.id).unwrap_or_default();
            let manifest = engine.load_app_manifest(&app).await.ok();
            (
                StatusCode::OK,
                Json(json!({
                    "app": app,
                    "links": links,
                    "tools": manifest.as_ref().map(|m| &m.tools),
                    "providers": manifest.as_ref().map(|m| &m.providers),
                })),
            )
                .into_response()
        }
        Ok(None) => err_resp(StatusCode::NOT_FOUND, &format!("App '{app_id}' not found")),
        Err(e) => err_resp(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()),
    }
}

async fn apps_delete_handler(
    State(engine): State<LinkEngine>,
    Path(app_id): Path<String>,
) -> impl IntoResponse {
    to_api_response(engine.delete_app(&app_id).await)
}

async fn apps_source_handler(
    State(engine): State<LinkEngine>,
    Path(app_id): Path<String>,
) -> impl IntoResponse {
    match engine.db.get_app(&app_id) {
        Ok(Some(app)) => {
            let files = engine.db.get_head_source_files(&app).unwrap_or_default();
            (
                StatusCode::OK,
                Json(json!({ "app": app.id, "commit": app.head_commit, "files": files })),
            )
                .into_response()
        }
        Ok(None) => err_resp(StatusCode::NOT_FOUND, &format!("App '{app_id}' not found")),
        Err(e) => err_resp(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()),
    }
}

#[derive(Deserialize)]
struct CommitReq {
    files: Vec<SourceFile>,
    #[serde(default = "default_commit_msg")]
    message: String,
    expected: Option<String>,
}

fn default_commit_msg() -> String {
    "Update source".to_string()
}

async fn apps_commit_handler(
    State(engine): State<LinkEngine>,
    Path(app_id): Path<String>,
    Json(req): Json<CommitReq>,
) -> impl IntoResponse {
    to_api_response(
        engine
            .commit_app(&app_id, req.files, &req.message, req.expected.as_deref())
            .await,
    )
}

#[derive(Deserialize)]
struct DeployReq {
    commit: Option<String>,
    files: Option<Vec<SourceFile>>,
    message: Option<String>,
}

async fn apps_deploy_handler(
    State(engine): State<LinkEngine>,
    Path(app_id): Path<String>,
    Json(req): Json<DeployReq>,
) -> impl IntoResponse {
    to_api_response(
        engine
            .deploy_app(
                &app_id,
                req.commit.as_deref(),
                req.files,
                req.message.as_deref(),
            )
            .await,
    )
}

#[derive(Deserialize)]
struct RollbackReq {
    deployment: String,
}

async fn apps_rollback_handler(
    State(engine): State<LinkEngine>,
    Path(app_id): Path<String>,
    Json(req): Json<RollbackReq>,
) -> impl IntoResponse {
    to_api_response(engine.rollback_app(&app_id, &req.deployment).await)
}

async fn apps_history_handler(
    State(engine): State<LinkEngine>,
    Path(app_id): Path<String>,
) -> impl IntoResponse {
    match engine.db.get_app(&app_id) {
        Ok(Some(app)) => {
            let commits = engine.db.list_commits(&app.id, 30).unwrap_or_default();
            let deployments = engine.db.list_deployments(&app.id).unwrap_or_default();
            (
                StatusCode::OK,
                Json(json!({
                    "app": app.id,
                    "activeDeployment": app.active_deployment,
                    "commits": commits,
                    "deployments": deployments,
                })),
            )
                .into_response()
        }
        Ok(None) => err_resp(StatusCode::NOT_FOUND, &format!("App '{app_id}' not found")),
        Err(e) => err_resp(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()),
    }
}

#[derive(Deserialize)]
struct CopyReq {
    name: String,
}

async fn apps_copy_handler(
    State(engine): State<LinkEngine>,
    Path(app_id): Path<String>,
    Json(req): Json<CopyReq>,
) -> impl IntoResponse {
    to_api_response(engine.copy_app(&app_id, &req.name).await)
}

#[derive(Deserialize)]
struct ImportMcpReq {
    #[serde(default, rename = "processScope")]
    process_scope: Value,
    name: String,
    slug: Option<String>,
    url: Option<String>,
    command: Option<String>,
    #[serde(default)]
    args: Vec<String>,
    #[serde(default)]
    headers: HashMap<String, String>,
    #[serde(default)]
    env: HashMap<String, String>,
}

async fn apps_import_mcp_handler(
    State(engine): State<LinkEngine>,
    Json(req): Json<ImportMcpReq>,
) -> impl IntoResponse {
    let cfg = if let Some(url) = req.url {
        McpConnectorConfig::Http {
            url,
            headers: req.headers,
            auth_account_requirement: None,
        }
    } else if let Some(command) = req.command {
        McpConnectorConfig::Stdio {
            command,
            args: req.args,
            env: req.env,
            process_scope: req.process_scope,
        }
    } else {
        return err_resp(StatusCode::BAD_REQUEST, "Specify either 'url' or 'command'");
    };
    to_api_response(
        engine
            .import_mcp_app(&req.name, req.slug.as_deref(), cfg)
            .await,
    )
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ImportOpenApiReq {
    name: String,
    slug: Option<String>,
    spec: Option<String>,
    spec_url: Option<String>,
    base_url: Option<String>,
    #[serde(flatten)]
    auth: crate::connectors::openapi::OpenApiAuth,
    #[serde(default)]
    headers: HashMap<String, String>,
}

async fn apps_import_openapi_handler(
    State(engine): State<LinkEngine>,
    Json(req): Json<ImportOpenApiReq>,
) -> impl IntoResponse {
    let raw = if let Some(s) = req.spec {
        s
    } else if let Some(url) = req.spec_url {
        match crate::connectors::openapi::fetch_spec(
            &engine,
            &url,
            &req.headers,
            req.base_url.as_deref(),
        )
        .await
        {
            Ok(raw) => raw,
            Err(error) => return err_resp(StatusCode::BAD_GATEWAY, &error),
        }
    } else {
        return err_resp(
            StatusCode::BAD_REQUEST,
            "Provide either 'spec' or 'specUrl'",
        );
    };
    to_api_response(
        engine
            .import_openapi_with_auth(
                &req.name,
                req.slug.as_deref(),
                &raw,
                req.base_url.as_deref(),
                req.headers,
                req.auth,
            )
            .await,
    )
}

#[derive(Deserialize)]
struct ImportGraphQlReq {
    name: String,
    slug: Option<String>,
    endpoint: String,
    #[serde(default)]
    headers: HashMap<String, String>,
}

async fn apps_import_graphql_handler(
    State(engine): State<LinkEngine>,
    Json(req): Json<ImportGraphQlReq>,
) -> impl IntoResponse {
    to_api_response(
        engine
            .import_graphql_app(&req.name, req.slug.as_deref(), &req.endpoint, req.headers)
            .await,
    )
}

#[derive(Deserialize)]
struct AccountsQuery {
    provider: Option<String>,
}

async fn accounts_list_handler(
    State(engine): State<LinkEngine>,
    Query(q): Query<AccountsQuery>,
) -> impl IntoResponse {
    match engine.list_accounts_redacted(q.provider.as_deref()) {
        Ok(accounts) => (StatusCode::OK, Json(json!({ "accounts": accounts }))).into_response(),
        Err(e) => err_resp(StatusCode::INTERNAL_SERVER_ERROR, &e),
    }
}

#[derive(Deserialize)]
struct AddAccountReq {
    provider: String,
    #[serde(default = "default_method")]
    method: String,
    label: String,
    fields: Value,
    hosts: Option<Vec<String>>,
}

fn default_method() -> String {
    "apiKey".to_string()
}

async fn accounts_add_handler(
    State(engine): State<LinkEngine>,
    Json(req): Json<AddAccountReq>,
) -> impl IntoResponse {
    to_api_response(
        engine
            .add_account(
                &req.provider,
                &req.method,
                &req.label,
                req.fields,
                req.hosts,
            )
            .await,
    )
}

async fn accounts_delete_handler(
    State(engine): State<LinkEngine>,
    Path(acc_id): Path<String>,
) -> impl IntoResponse {
    to_api_response(engine.delete_account(&acc_id).await)
}

#[derive(Deserialize)]
struct LinkAccountReq {
    app: String,
    #[serde(default = "default_scope")]
    scope: String,
    requirement: String,
    account: String,
}

fn default_scope() -> String {
    "user".to_string()
}

async fn accounts_link_handler(
    State(engine): State<LinkEngine>,
    Json(req): Json<LinkAccountReq>,
) -> impl IntoResponse {
    to_api_response(
        engine
            .link_account_to_app(&req.app, &req.scope, &req.requirement, &req.account)
            .await,
    )
}

async fn accounts_unlink_handler(
    State(engine): State<LinkEngine>,
    Json(req): Json<LinkAccountReq>,
) -> impl IntoResponse {
    to_api_response(
        engine
            .unlink_account_from_app(&req.app, &req.scope, &req.requirement, &req.account)
            .await,
    )
}

async fn approvals_list_handler(State(engine): State<LinkEngine>) -> impl IntoResponse {
    Json(json!({ "pending": engine.list_pending_approvals() }))
}

async fn approvals_decide_handler(
    State(engine): State<LinkEngine>,
    Path(request_id): Path<String>,
    Json(resp): Json<Value>,
) -> impl IntoResponse {
    let Ok(answer) = serde_json::from_value::<ResumeResponse>(resp.clone()) else {
        return err_resp(StatusCode::BAD_REQUEST, "Invalid decision");
    };
    to_api_response(
        engine
            .user_decide(
                &request_id,
                answer,
                resp["scope"].as_str().unwrap_or("once"),
            )
            .await,
    )
}

#[derive(Deserialize)]
struct LimitQuery {
    limit: Option<usize>,
}

async fn activity_list_handler(
    State(engine): State<LinkEngine>,
    Query(q): Query<LimitQuery>,
) -> impl IntoResponse {
    let limit = q.limit.unwrap_or(50).min(500);
    match engine.db.list_tool_calls(limit) {
        Ok(calls) => (StatusCode::OK, Json(json!({ "calls": calls }))).into_response(),
        Err(e) => err_resp(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()),
    }
}

#[derive(Deserialize)]
struct SchedulesQuery {
    app: Option<String>,
}

async fn schedules_list_handler(
    State(engine): State<LinkEngine>,
    Query(q): Query<SchedulesQuery>,
) -> impl IntoResponse {
    let app_id = if let Some(ref a) = q.app {
        engine
            .db
            .get_app(a)
            .ok()
            .flatten()
            .map(|r| r.id)
            .or_else(|| Some(a.clone()))
    } else {
        None
    };
    match engine.db.list_schedules(app_id.as_deref()) {
        Ok(schedules) => (StatusCode::OK, Json(json!({ "schedules": schedules }))).into_response(),
        Err(e) => err_resp(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()),
    }
}

fn to_api_response(res: Result<Value, String>) -> axum::response::Response {
    match res {
        Ok(v) => (StatusCode::OK, Json(v)).into_response(),
        Err(e) => {
            let status = if e == "Forbidden" {
                StatusCode::FORBIDDEN
            } else if e.contains("not found") {
                StatusCode::NOT_FOUND
            } else if e.contains("Conflict") {
                StatusCode::CONFLICT
            } else {
                StatusCode::BAD_REQUEST
            };
            err_resp(status, &e)
        }
    }
}

fn err_resp(status: StatusCode, msg: &str) -> axum::response::Response {
    (status, Json(json!({ "error": { "message": msg } }))).into_response()
}

async fn client_call(
    State(e): State<LinkEngine>,
    axum::Extension(actor): axum::Extension<crate::workspace::Actor>,
    Path(op): Path<String>,
    Json(args): Json<Value>,
) -> Response {
    let Ok(e) = e.acting(actor) else {
        return StatusCode::UNAUTHORIZED.into_response();
    };
    let result = match op.as_str() {
        "search" => e.mcp_search(args).await,
        "describe" => match serde_json::from_value::<DescribeReq>(args) {
            Ok(req) => e.mcp_describe(req.paths).await,
            Err(_) => Err("Missing paths".into()),
        },
        "call" => e.mcp_call(args).await,
        "execute" => match serde_json::from_value::<ExecuteReq>(args) {
            Ok(req) => e.mcp_execute(req.code).await,
            Err(_) => Err("Missing program".into()),
        },
        "resume" => match serde_json::from_value::<ResumeReq>(args) {
            Ok(req) => e.mcp_resume(&req.request_id, req.response).await,
            Err(_) => Err("Missing decision".into()),
        },
        "skills" => e.mcp_skills(args).await,
        _ => return StatusCode::NOT_FOUND.into_response(),
    };
    if e.revalidate().is_err() {
        return StatusCode::FORBIDDEN.into_response();
    }
    to_api_response(result)
}
async fn client_tui(
    State(e): State<LinkEngine>,
    axum::Extension(actor): axum::Extension<crate::workspace::Actor>,
) -> Response {
    let Ok(e) = e.acting(actor.clone()) else {
        return StatusCode::UNAUTHORIZED.into_response();
    };
    let Ok(mut apps) = e.db.list_apps() else {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    };
    apps.retain(|app| e.includes(app, None));
    for app in &mut apps {
        app.requirements_json = "[]".into();
        app.head_commit = None;
    }
    let state = crate::tui::backend::Snapshot {
        identity: json!({"subject":actor.subject,"device":actor.device,"role":actor.role,"profile":actor.profile,
            "workspace":actor.workspace,"deviceId":actor.device_id}),
        requesters: Default::default(),
        library: match e.library_summary() {
            Ok(v) => v,
            Err(_) => return StatusCode::FORBIDDEN.into_response(),
        },
        apps,
        accounts: vec![],
        activity: vec![],
        servers: match e.client_catalog() {
            Ok(servers) => servers,
            Err(_) => return StatusCode::FORBIDDEN.into_response(),
        },
        pending: e.list_pending_approvals(),
        memory: 0,
        revision: e.gateway.auth.revision.borrow().clone(),
    };
    if e.revalidate().is_err() {
        return StatusCode::FORBIDDEN.into_response();
    }
    Json(state).into_response()
}
async fn client_tools(
    State(e): State<LinkEngine>,
    axum::Extension(actor): axum::Extension<crate::workspace::Actor>,
    Path(id): Path<String>,
) -> Response {
    let Ok(e) = e.acting(actor) else {
        return StatusCode::UNAUTHORIZED.into_response();
    };
    let Ok(Some(app)) = e.db.get_app(&id) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    if !e.includes(&app, None) {
        return StatusCode::NOT_FOUND.into_response();
    }
    let Ok(m) = e.load_app_manifest(&app).await else {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    };
    if e.revalidate().is_err() {
        return StatusCode::FORBIDDEN.into_response();
    }
    let tools = m
        .tools
        .into_iter()
        .filter(|t| e.permitted_tool(&app, t) && !crate::mcp::extensions::app_only(&t.annotations))
        .collect::<Vec<_>>();
    Json(json!({"tools":tools})).into_response()
}
