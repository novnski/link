//! Browser-only confirmation pages. Capabilities and sessions live in browser.rs.
use crate::engine::{LinkEngine, ResumeResponse};
use axum::{
    extract::Request,
    http::StatusCode,
    response::{Html, IntoResponse, Response},
};
use serde_json::{Value, json};
use std::collections::HashMap;
fn now() -> i64 {
    chrono::Utc::now().timestamp_millis()
}
pub(crate) fn escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}
impl LinkEngine {
    pub fn connect_link(&self, input: &Value) -> Result<Value, String> {
        let app = self
            .db
            .get_app(input["app"].as_str().ok_or("Missing app")?)
            .map_err(|_| "Unknown app")?
            .ok_or("Unknown app")?;
        let providers: Vec<crate::runtime::DiscoveredProvider> =
            serde_json::from_str(&app.requirements_json).map_err(|_| "Invalid provider")?;
        let provider = providers
            .iter()
            .find(|p| {
                p.requirement == input["requirement"]
                    && p.scope == input["scope"].as_str().unwrap_or("user")
            })
            .ok_or("Unknown requirement")?;
        let method = input["method"]
            .as_str()
            .or_else(|| {
                provider
                    .methods
                    .as_object()?
                    .keys()
                    .next()
                    .map(String::as_str)
            })
            .ok_or("Missing method")?;
        if provider.methods[method]["_kind"] == "oauth2"
            && let Some(c) = self.script_provider(&app.slug, &provider.requirement)?
        {
            let data =
                json!({"target":app.name,"oauth":c.address,"fields":[],"hosts":provider.hosts});
            return Ok(
                json!({"connectUrl":self.capability("connect",data)?,"expiresAt":now()+600000}),
            );
        }
        let fields = provider.methods[method]["fields"]["properties"]
            .as_object()
            .map(|p| p.keys().cloned().collect::<Vec<_>>())
            .unwrap_or_default();
        if fields.is_empty() || provider.hosts.is_empty() {
            return Err("Declare credential fields and allowed hosts first".into());
        }
        let data = json!({"app":app.id,"target":app.name,"scope":provider.scope,"requirement":provider.requirement,"provider":provider.provider_id,"hosts":provider.hosts,"method":method,"fields":fields,"deployment":app.active_deployment});
        Ok(json!({"connectUrl":self.capability("connect",data)?,"expiresAt":now()+600000}))
    }
    pub fn browser_prompt(&self, r: &mut Value) {
        let Some(id) = r["result"]["structuredContent"]["requestId"].as_str() else {
            return;
        };
        let Some(p) = self
            .list_pending_approvals()
            .into_iter()
            .find(|p| p.request_id == id)
        else {
            return;
        };
        if let Ok(link) = self.capability("approve", {
            let mut data = json!(p);
            data["profile"] = json!(self.scope_id());
            data["deployment"] = json!(
                self.db
                    .get_app(&p.app)
                    .ok()
                    .flatten()
                    .and_then(|a| a.active_deployment)
            );
            data["subject"] = json!(self.actor.as_ref().map_or("local", |a| &a.subject));
            data["accounts"] = json!(self.aliases(&p.app));
            data
        }) {
            let result = &mut r["result"];
            result["structuredContent"]["approvalUrl"] = json!(link);
            result["content"][0]["text"] = json!(result["structuredContent"].to_string());
        }
    }
}
pub(crate) fn page(html: String) -> Response {
    let help = if html.contains("<form") {
        if html.contains("name=invite ") {
            ""
        } else if html.contains("name=code ") {
            "Your sign-in code expires in two minutes."
        } else {
            "This request can be used once and expires in ten minutes."
        }
    } else {
        ""
    };
    let back = if std::env::var("LINK_WEB_CONSOLE").as_deref() == Ok("1")
        && !html.contains("Open console")
        && !html.contains("name=code ")
    {
        r#"<p><a href="/console">Return to console</a></p>"#
    } else {
        ""
    };
    let style = include_str!("console/session.css");
    let mut response = Html(format!(r#"<!doctype html>
<html lang="en"><meta charset="utf-8"><meta name="viewport" content="width=device-width">
<title>Link · Gateway</title><style>{style}</style><main>
<header><svg width="30" height="30" viewBox="0 0 40 40" aria-hidden="true">
<rect width="40" height="40" rx="10" fill="currentColor"/>
<path d="M6 10h9l10 10M6 20h28M6 30h9l10-10" stroke="var(--bg)" stroke-width="4" fill="none" stroke-linejoin="round"/>
</svg>Link · Gateway</header>{html}<p><small>{help}</small></p>{back}</main></html>"#)).into_response();
    for (key, val) in [
        ("cache-control", "no-store"),
        // Chrome needs a non-opaque Origin to submit the form. Never include
        // the capability path in a Referer, even for a same-origin POST.
        ("referrer-policy", "strict-origin"),
        (
            "content-security-policy",
            "default-src 'none'; style-src 'unsafe-inline'; form-action 'self'; frame-ancestors 'none'",
        ),
    ] {
        response.headers_mut().insert(key, val.parse().unwrap());
    }
    response
}
pub async fn serve(e: LinkEngine, req: Request, external: bool) -> Response {
    let path = req.uri().path().to_owned();
    if matches!(path.as_str(), "/console" | "/console/api") {
        if !external || !crate::console::enabled(&e) {
            return StatusCode::NOT_FOUND.into_response();
        }
        return crate::console::serve(&e, req).await;
    }
    let expected = format!("127.0.0.1:{}", e.config.port);
    if external {
        if req.method() == "POST" && !req.headers().contains_key("origin") {
            return StatusCode::FORBIDDEN.into_response();
        }
    } else if !matches!(e.config.host.as_str(), "127.0.0.1" | "localhost")
        || req.headers().get("host").and_then(|v| v.to_str().ok()) != Some(&expected)
        || req
            .headers()
            .get("origin")
            .is_some_and(|v| v != format!("http://{expected}").as_str())
    {
        return StatusCode::FORBIDDEN.into_response();
    }
    if path.starts_with("/review/") {
        if !external {
            return StatusCode::FORBIDDEN.into_response();
        }
        return e.review_proposal(req).await;
    }
    if path.starts_with("/oauth/start/") {
        if !external {
            return StatusCode::FORBIDDEN.into_response();
        }
        return e.start_page(req).await;
    }
    if path.starts_with("/sso/") {
        if !external || !e.shared() || e.gateway.directory.is_none() {
            return StatusCode::NOT_FOUND.into_response();
        }
        return crate::directory::browser(&e, req).await;
    }
    if path == "/session" {
        if !external || !(e.shared() || crate::console::enabled(&e)) {
            return StatusCode::NOT_FOUND.into_response();
        }
        return crate::browser::login(e, req).await;
    }
    let approval = path.starts_with("/approve/");
    let (viewer, session_id) = if e.shared() || req.headers().contains_key("x-link-console") {
        match e.browser_user(req.headers()) {
            Ok(current) => current,
            Err(status) => {
                let mut page=page("<h1>Sign in required</h1><p><a href=\"/session\">Sign in to Link</a> and open this page again.</p>".into());
                *page.status_mut() = status;
                return page;
            }
        }
    } else {
        (e.clone(), String::new())
    };
    if let Some(actor) = &viewer.actor
        && (!approval || !actor.policy.allows("admin", "review"))
    {
        return StatusCode::FORBIDDEN.into_response();
    }
    let Some((until, d)) = e.pending_page(&path) else {
        return StatusCode::GONE.into_response();
    };
    let token = crate::ids::sha256_hex(
        format!("{}:{session_id}", d["nonce"].as_str().unwrap_or_default()).as_bytes(),
    );
    if approval {
        let owner = d["profile"].as_str().unwrap_or_default();
        let Ok(requester) = e.request_owner(owner) else {
            return StatusCode::GONE.into_response();
        };
        if let (Some(a), Some(b)) = (&viewer.actor, &requester.actor)
            && a.subject == b.subject
        {
            return StatusCode::FORBIDDEN.into_response();
        }
        let id = d["requestId"].as_str().unwrap_or_default();
        if !requester
            .list_pending_approvals()
            .iter()
            .any(|p| p.request_id == id)
        {
            let mut response=page("<h1>Request ended</h1><p>Check the upstream outcome before starting a new request.</p>".into());
            *response.status_mut() = StatusCode::GONE;
            return response;
        }
        if !e
            .db
            .get_app(d["app"].as_str().unwrap_or_default())
            .ok()
            .flatten()
            .is_some_and(|app| json!(app.active_deployment) == d["deployment"])
        {
            return StatusCode::GONE.into_response();
        }
    }
    let inline = approval && crate::console::inline(&e, &req, &session_id, &d);
    if inline && req.method() == "GET" {
        let details = e.approval_context(d["requestId"].as_str().unwrap_or_default());
        return crate::console::review_json(
            json!({"subject":d["subject"],"device":details["device"],
            "accounts":d["accounts"],"status":d["status"],"message":d["message"],"target":d["target"],
            "input":crate::engine::review_input(&d["input"]),"schema":crate::engine::review_input(&d["schema"]),
            "expires":until,"csrf":token}),
        );
    }
    if req.method() == "GET" {
        let title = escape(d["target"].as_str().unwrap_or_default());
        let mut html = format!(
            "<h1>{title}</h1><form method=post><input type=hidden name=csrf value=\"{token}\">"
        );
        if approval {
            html += &format!(
                "<p>Requested by {}</p>",
                escape(d["subject"].as_str().unwrap_or("local"))
            );
            if let Some(accounts) = d["accounts"].as_array().filter(|v| !v.is_empty()) {
                html += &format!(
                    "<p>Accounts · {}</p>",
                    escape(
                        &accounts
                            .iter()
                            .filter_map(|v| v.as_str())
                            .collect::<Vec<_>>()
                            .join(", ")
                    )
                );
            }
            html += &format!(
                "<p>{}</p><pre>{}</pre>",
                escape(d["message"].as_str().unwrap_or("")),
                escape(&d["input"].to_string())
            );
            if d["status"] == "input-required" {
                html += &format!(
                    "<pre>{}</pre><label>JSON response<textarea name=content>{{}}</textarea></label>",
                    escape(&d["schema"].to_string())
                );
            }
            html += "<button name=action value=accept>Approve once</button><button name=action value=session>Approve for session</button><button name=action value=decline>Decline</button><button name=action value=cancel>Cancel</button>";
        } else {
            html += &format!(
                "<p>Allowed hosts</p><pre>{}</pre><label>Account label<input name=label required></label>",
                escape(&d["hosts"].to_string())
            );
            for (i, k) in d["fields"].as_array().into_iter().flatten().enumerate() {
                html += &format!(
                    "<label>{}<input type=password name=f{i} required></label>",
                    escape(k.as_str().unwrap_or_default())
                );
            }
            html += "<button>Save and link</button>";
        }
        return page(html + "</form>");
    }
    if req.method() != "POST" {
        return StatusCode::METHOD_NOT_ALLOWED.into_response();
    }
    let Ok(bytes) = axum::body::to_bytes(req.into_body(), 65536).await else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    let form: HashMap<_, _> = url::form_urlencoded::parse(&bytes).into_owned().collect();
    if form.get("csrf") != Some(&token) {
        return StatusCode::FORBIDDEN.into_response();
    }
    if approval
        && !matches!(
            form.get("action").map(String::as_str),
            Some("accept" | "session" | "decline" | "cancel")
        )
    {
        return StatusCode::BAD_REQUEST.into_response();
    }
    if approval {
        let id = d["requestId"].as_str().unwrap_or_default();
        let action = form.get("action").map_or("", String::as_str);
        let session = action == "session";
        let content = match form.get("content") {
            Some(v) => match serde_json::from_str(v) {
                Ok(value) => Some(value),
                Err(_) => return StatusCode::BAD_REQUEST.into_response(),
            },
            None => None,
        };
        if !e.claim_page(&path) {
            return StatusCode::GONE.into_response();
        }
        let result = viewer
            .user_decide(
                id,
                ResumeResponse {
                    action: if session {
                        "accept".into()
                    } else {
                        action.into()
                    },
                    content,
                },
                if session { "session" } else { "once" },
            )
            .await;
        if let Ok(r) = result {
            if r["status"] == "unavailable" {
                return StatusCode::GONE.into_response();
            }
            if e.store_answer(d["profile"].as_str().unwrap_or_default(), id, until, &r)
                .is_err()
            {
                return (
                    StatusCode::SERVICE_UNAVAILABLE,
                    "Decision processed. Verify the provider outcome before retrying.",
                )
                    .into_response();
            }
            if inline {
                return crate::console::review_json(
                    json!({"recorded":true,"failed":r["execution"]["ok"]==false && matches!(action,"accept"|"session")}),
                );
            }
            return page("<h1>Decision recorded</h1>".into());
        }
    } else {
        if let Some(address) = d["oauth"].as_str() {
            if !e.claim_page(&path) {
                return StatusCode::GONE.into_response();
            }
            if external {
                let Ok(v) = e
                    .auth_action("refresh", &json!({"address":address,"mode":"link"}))
                    .await
                else {
                    return StatusCode::BAD_REQUEST.into_response();
                };
                let Some(url) = v["authUrl"].as_str() else {
                    return StatusCode::BAD_REQUEST.into_response();
                };
                return axum::response::Redirect::to(url).into_response();
            }
            return if e
                .auth_action("refresh", &json!({"address":address,"mode":"browser"}))
                .await
                .is_ok()
            {
                page("<h1>Continue sign-in in your browser</h1>".into())
            } else {
                StatusCode::BAD_REQUEST.into_response()
            };
        }
        let f = |k: &str| d[k].as_str().unwrap_or_default();
        if !e
            .db
            .get_app(f("app"))
            .ok()
            .flatten()
            .is_some_and(|a| json!(a.active_deployment) == d["deployment"])
        {
            return StatusCode::GONE.into_response();
        }
        let mut fields = json!({});
        for (i, k) in d["fields"].as_array().into_iter().flatten().enumerate() {
            let Some(v) = form.get(&format!("f{i}")).filter(|v| !v.is_empty()) else {
                return StatusCode::BAD_REQUEST.into_response();
            };
            fields[k.as_str().unwrap_or_default()] = json!(v);
        }
        if !e.claim_page(&path) {
            return StatusCode::GONE.into_response();
        }
        if let Ok(a) = e
            .add_account(
                f("provider"),
                f("method"),
                form.get("label").map_or("Linked", String::as_str),
                fields,
                serde_json::from_value(d["hosts"].clone()).ok(),
            )
            .await
        {
            let id = a["id"].as_str().unwrap_or_default();
            if e.link_account_to_app(f("app"), f("scope"), f("requirement"), id)
                .await
                .is_ok()
            {
                return page("<h1>Account connected</h1>".into());
            }
            let _ = e.delete_account(id).await;
        }
    }
    StatusCode::BAD_REQUEST.into_response()
}
