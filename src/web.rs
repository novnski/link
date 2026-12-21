//! Capability links are local, short lived and deliberately not persisted.
use crate::engine::{LinkEngine, ResumeResponse};
use axum::{
    extract::Request,
    http::StatusCode,
    response::{Html, IntoResponse, Response},
};
use serde_json::{Value, json};
use std::{collections::HashMap, sync::Mutex};

#[derive(Default)]
pub struct Pages {
    pages: Mutex<HashMap<String, (i64, String, Value)>>,
    answers: Mutex<HashMap<(String, String), (i64, Value)>>,
}
fn now() -> i64 {
    chrono::Utc::now().timestamp_millis()
}
fn escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}
impl LinkEngine {
    fn capability(&self, kind: &str, data: Value) -> Result<String, String> {
        if self.config.public_origin.is_none()
            && !matches!(self.config.host.as_str(), "127.0.0.1" | "localhost")
        {
            return Err("Browser links require a loopback gateway".into());
        }
        let mut map = self.gateway.pages.pages.lock().unwrap();
        map.retain(|_, v| v.0 > now());
        if map.len() >= 256 {
            return Err("Too many open browser requests".into());
        }
        let path = format!("/{kind}/{}", hex::encode(rand::random::<[u8; 24]>()));
        map.insert(
            path.clone(),
            (
                now() + 600000,
                hex::encode(rand::random::<[u8; 24]>()),
                data,
            ),
        );
        let base = self
            .config
            .public_origin
            .as_ref()
            .map(|v| v.base.clone())
            .unwrap_or_else(|| format!("http://127.0.0.1:{}", self.config.port));
        Ok(format!("{base}{path}"))
    }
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
            data
        }) {
            let result = &mut r["result"];
            result["structuredContent"]["approvalUrl"] = json!(link);
            result["content"][0]["text"] = json!(result["structuredContent"].to_string());
        }
    }
    pub fn browser_result(&self, id: &str) -> Option<Value> {
        let mut answers = self.gateway.pages.answers.lock().ok()?;
        answers.retain(|_, v| v.0 > now());
        answers
            .remove(&(self.scope_id().into(), id.into()))
            .map(|v| v.1)
    }
}
fn page(html: String) -> Response {
    let mut response=Html(format!(r#"<!doctype html><html lang="en"><meta charset="utf-8"><meta name="viewport" content="width=device-width"><title>Link · Review request</title><style>body{{font:16px system-ui;margin:8vh auto;max-width:36rem;padding:1rem;color:#152941}}pre{{white-space:pre-wrap;overflow-wrap:anywhere;background:#eff4f6;padding:1rem}}button,input,textarea{{font:inherit;padding:.65rem;border:1px solid #889bab;border-radius:.4rem;margin:.35rem}}input,textarea{{display:block;width:90%}}button{{cursor:pointer;background:#164e57;color:white}}</style><strong>LINK · REVIEW REQUEST</strong>{html}<p>One use only. Expires in ten minutes.</p></html>"#)).into_response();
    for (key, val) in [
        ("cache-control", "no-store"),
        ("referrer-policy", "no-referrer"),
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
    let Some((until, token, d)) = e.gateway.pages.pages.lock().unwrap().get(&path).cloned() else {
        return StatusCode::GONE.into_response();
    };
    if until <= now() {
        return StatusCode::GONE.into_response();
    }
    let approval = path.starts_with("/approve/");
    if req.method() == "GET" {
        let title = escape(d["target"].as_str().unwrap_or_default());
        let mut html = format!(
            "<h1>{title}</h1><form method=post><input type=hidden name=csrf value=\"{token}\">"
        );
        if approval {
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
    if e.gateway
        .pages
        .pages
        .lock()
        .unwrap()
        .remove(&path)
        .is_none()
    {
        return StatusCode::GONE.into_response();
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
        let result = e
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
            let mut answers = e.gateway.pages.answers.lock().unwrap();
            answers.retain(|_, v| v.0 > now());
            if answers.len() < 128 {
                answers.insert(
                    (d["profile"].as_str().unwrap_or_default().into(), id.into()),
                    (until, r),
                );
            }
            return page("<h1>Decision recorded</h1>".into());
        }
    } else {
        if let Some(address) = d["oauth"].as_str() {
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
