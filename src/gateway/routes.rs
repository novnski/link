use super::*;
use axum::{
    Json, Router,
    extract::{Query, State},
    http::HeaderMap,
    response::{IntoResponse, Redirect, Response},
    routing::{get, post},
};
use std::time::Duration;
pub fn routes() -> Router<LinkEngine> {
    Router::new()
 .route("/.well-known/oauth-client.json",get(super::discovery::metadata))
 .route("/.well-known/oauth-client/{issuer}",get(super::discovery::metadata))
 .route("/api/service",get(service))
 .route("/api/gateway/profiles",post(profiles))
 .route("/mcp/whoami",get(||async{Json(json!({"organization":null,"access":{"kind":"all"},"mode":"model","toolMode":"legacy"}))}))
 .route("/v1/tui",get(tui))
 .route("/api/gateway/catalog",get(catalog))
 .route("/api/gateway/manage",post(manage))
 .route("/api/gateway/access",post(access_rule))
 .route("/api/gateway/refresh",post(discover))
 .route("/api/gateway/auth/status",get(status))
 .route("/client/api/gateway/auth/status",get(status))
 .route("/api/gateway/auth/refresh",post(refresh))
 .route("/api/gateway/auth/cancel",post(cancel))
 .route("/api/oauth/callback",get(callback))
 .route("/api/oauth/callback/{issuer}",get(callback))
 .route("/api/oauth/connected",get(||async{"Connected. You can close this tab and return to Link."}))
 .route("/api/oauth/failed",get(||async{"Sign-in did not complete. Return to Link to try again."}))
}
pub async fn service() -> Json<Value> {
    Json(
        json!({"name":"link","profile":"local-mcp","version":env!("CARGO_PKG_VERSION"),"pid":std::process::id(),"status":"ready"}),
    )
}
async fn tui(State(e): State<LinkEngine>) -> Response {
    match crate::tui::backend::Snapshot::read(&e) {
        Ok(snapshot) => Json(snapshot).into_response(),
        Err(_) => axum::http::StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    }
}
async fn catalog(State(e): State<LinkEngine>) -> Response {
    match e.saved_catalog(&Value::Null,true){
    Ok(servers)=>Json(json!({"version":env!("CARGO_PKG_VERSION"),"revision":e.gateway.auth.revision.borrow().clone(),"servers":servers})).into_response(),
    Err(_)=>(axum::http::StatusCode::INTERNAL_SERVER_ERROR,Json(failure("catalog_unavailable"))).into_response()
 }
}
fn respond(result: Result<Value>) -> Json<Value> {
    Json(match result {
        Ok(data) => json!({"ok":true,"data":data}),
        Err(code) => failure(&code),
    })
}
async fn access_rule(State(e): State<LinkEngine>, Json(args): Json<Value>) -> Json<Value> {
    respond(e.set_access(&args))
}
async fn discover(State(e): State<LinkEngine>, Json(args): Json<Value>) -> Json<Value> {
    let result = async {
        if let Some(address) = args["address"].as_str()
            && let Some(app) =
                e.db.get_app(address.trim_start_matches("tools."))
                    .map_err(err)?
            && matches!(app.kind.as_str(), "script" | "graphql" | "mcp" | "openapi")
        {
            return e.refresh_native(&app).await;
        }
        let c = e.selected(&args)?;
        e.refresh_catalog(&c).await
    }
    .await;
    respond(result)
}
async fn status(
    State(e): State<LinkEngine>,
    who: Option<axum::Extension<crate::workspace::Actor>>,
    Query(params): Query<BTreeMap<String, String>>,
) -> Json<Value> {
    let mut rx = e.gateway.auth.revision.subscribe();
    if params
        .get("after")
        .is_some_and(|r| r == &*rx.borrow_and_update())
    {
        tokio::select! {
            _ = tokio::time::timeout(Duration::from_secs(20), rx.changed()) => {},
            _ = e.gateway.shutdown() => {},
        }
    }
    let e = match who {
        None => e,
        Some(axum::Extension(a)) => match e.acting(a) {
            Ok(v) if v.revalidate().is_ok() => v,
            _ => return Json(failure("inactive_identity")),
        },
    };
    let rows = e
        .connections()
        .unwrap_or_default()
        .iter()
        .filter(|c| e.can_refresh(c))
        .map(|c| e.refresh_status(c))
        .collect::<Vec<_>>();
    Json(json!({"revision":rx.borrow().clone(),"connections":rows}))
}
async fn action(
    e: LinkEngine,
    who: Option<axum::Extension<crate::workspace::Actor>>,
    op: &'static str,
    payload: Value,
) -> Json<Value> {
    let e = match who {
        None => e,
        Some(axum::Extension(a)) => match e.acting(a) {
            Ok(v) => v,
            Err(_) => return Json(failure("inactive_identity")),
        },
    };
    let res = tokio::spawn(async move { e.auth_action(op, &payload).await }).await;
    Json(match res {
        Ok(Ok(data)) => json!({"ok":true,"data":data}),
        Ok(Err(code)) => failure(&code),
        Err(_) => failure("refresh_unavailable"),
    })
}
async fn refresh(
    State(e): State<LinkEngine>,
    who: Option<axum::Extension<crate::workspace::Actor>>,
    Json(args): Json<Value>,
) -> Json<Value> {
    action(e, who, "refresh", args).await
}
async fn cancel(
    State(e): State<LinkEngine>,
    who: Option<axum::Extension<crate::workspace::Actor>>,
    Json(args): Json<Value>,
) -> Json<Value> {
    action(e, who, "cancel", args).await
}
async fn callback(
    State(e): State<LinkEngine>,
    headers: HeaderMap,
    uri: axum::http::Uri,
) -> Redirect {
    let host = headers
        .get("host")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_string();
    let args: Vec<(String, String)> =
        url::form_urlencoded::parse(uri.query().unwrap_or_default().as_bytes())
            .into_owned()
            .collect();
    let ok = tokio::spawn(async move {
        if e.config.public_origin.is_some() && headers.get("x-forwarded-proto").is_some() {
            e.remote_callback(&format!("https://{host}{}", uri.path()), &headers, &args)
                .await
                .is_ok()
        } else {
            e.oauth_callback(&host, &args).await.is_ok()
        }
    })
    .await
    .unwrap_or(false);
    Redirect::to(if ok {
        "/api/oauth/connected"
    } else {
        "/api/oauth/failed"
    })
}

async fn manage(State(e): State<LinkEngine>, Json(args): Json<Value>) -> Json<Value> {
    respond(e.manage_connection(&args).await)
}

async fn profiles(State(e): State<LinkEngine>, Json(v): Json<Value>) -> Json<Value> {
    respond(e.profile_control(&v))
}
