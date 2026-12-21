//! Optional same-origin console. Authorize from the live session, never from
//! a role, capability or selected account supplied by the browser.
use crate::{engine::LinkEngine, ids::sha256_hex, skill_registry as registry};
use axum::{
    Json,
    extract::Request,
    http::StatusCode,
    response::{Html, IntoResponse, Redirect, Response},
};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde_json::{Value, json};
use subtle::ConstantTimeEq;
type Result<T> = std::result::Result<T, String>;

pub(crate) fn enabled(e: &LinkEngine) -> bool {
    std::env::var("LINK_WEB_CONSOLE").as_deref() == Ok("1")
        && e.config.public_origin.is_some()
        && e.shared()
}

impl LinkEngine {
    fn may_refresh_catalog(&self, c: &crate::gateway::Connection) -> bool {
        self.actor.is_none()
            || self.operator_for("connections")
                && self.can_refresh(c)
                && self.auth_owner(c).ok().as_deref() == Some(self.console_subject())
                && matches!(self.member_connection(c), Ok(None))
    }

    fn console_subject(&self) -> &str {
        self.actor.as_ref().map_or("local", |a| &a.subject)
    }

    /// Read-only projection shared by paired TUI, desktop and browser clients.
    pub(crate) fn client_catalog(&self) -> Result<Vec<Value>> {
        self.revalidate()?;
        let mut out = Vec::new();
        let saved = self.connections()?;
        for mut row in self.saved_catalog(&Value::Null, true)? {
            let Some(slug) = row["integration"].as_str().map(str::to_string) else {
                continue;
            };
            let Some(app) = self.db.get_app(&slug).map_err(|_| "Unreadable catalog")? else {
                continue;
            };
            if !self.includes(&app, None) {
                continue;
            }
            let mut tools = Vec::new();
            if let Some(c) = saved.iter().find(|c| row["address"] == c.address) {
                let owns = self.can_refresh(c)
                    && self.auth_owner(c).ok().as_deref() == Some(self.console_subject());
                if self.actor.is_some() && !owns && !matches!(self.member_connection(c), Ok(None)) {
                    continue;
                }
                row["account"] = if owns {
                    json!(self.console_subject())
                } else {
                    json!("Shared")
                };
                row["generation"] = json!(c.generation);
                row["auth"]["canRefresh"] = json!(owns && c.method.is_some());
                row["auth"]["canRefreshSilently"] = json!(owns && c.renewable && !c.reauth);
                row["capabilities"] = json!({"refresh":self.may_refresh_catalog(c),"auth":owns&&c.method.is_some(),"access":false});
                if !owns && self.actor.is_some() {
                    row["auth"] = json!({"state":"shared","canRefresh":false});
                }
            } else {
                row["account"] = json!(self.console_subject());
                row["capabilities"] = json!({"refresh":false,"auth":false,"access":false});
            }
            for t in row["tools"].as_array().into_iter().flatten() {
                let Some(name) = t["path"]
                    .as_str()
                    .and_then(|p| p.strip_prefix(&format!("tools.{slug}.")))
                else {
                    continue;
                };
                if !self.includes(&app, Some(name))
                    || self.actor.is_some()
                        && (t["policy"] == "block"
                            || self
                                .scope
                                .as_ref()
                                .is_some_and(|p| p.read_only && t["kind"] != "query"))
                {
                    continue;
                }
                let mut item = t.clone();
                if let Some(m) = item.as_object_mut() {
                    m.retain(|k, _| {
                        matches!(
                            k.as_str(),
                            "address"
                                | "name"
                                | "path"
                                | "kind"
                                | "policy"
                                | "override"
                                | "inherited"
                                | "changed"
                        )
                    })
                }
                tools.push(item)
            }
            row["toolCount"] = json!(tools.len());
            row["tools"] = Value::Array(tools);
            if let Some(m) = row.as_object_mut() {
                m.retain(|k, _| {
                    matches!(
                        k.as_str(),
                        "address"
                            | "integration"
                            | "name"
                            | "label"
                            | "account"
                            | "auth"
                            | "transport"
                            | "scope"
                            | "generation"
                            | "tools"
                            | "toolCount"
                            | "override"
                            | "capabilities"
                            | "reviewState"
                    )
                })
            }
            out.push(row)
        }
        self.revalidate()?;
        Ok(out)
    }

    fn console_requests(&self) -> Result<Vec<Value>> {
        if !self.operator_for("review") {
            return Ok(vec![]);
        }
        let now = chrono::Utc::now().timestamp_millis();
        let items=self.db.lock().prepare("SELECT digest,expires,payload FROM web_capabilities WHERE expires>? ORDER BY expires,rowid")
            .map_err(|_|"Cannot list reviews")?
            .query_map([now],|r|Ok((r.get::<_,String>(0)?,r.get::<_,i64>(1)?,r.get::<_,Vec<u8>>(2)?)))
            .map_err(|_|"Cannot list reviews")?.collect::<rusqlite::Result<Vec<_>>>().map_err(|_|"Cannot list reviews")?;
        let mut out = vec![];
        let mut seen = std::collections::HashSet::new();
        for (digest, until, payload) in items {
            let Ok(bytes) = self
                .vault
                .decrypt(&format!("web:{digest}:{until}"), &payload)
            else {
                continue;
            };
            let Ok(d) = serde_json::from_slice::<Value>(&bytes) else {
                continue;
            };
            let Some(path) = d["consolePath"].as_str() else {
                continue;
            };
            if sha256_hex(path.as_bytes()) != digest
                || d["origin"] != self.external_base()?
                || self
                    .actor
                    .as_ref()
                    .is_some_and(|a| a.subject == d["subject"])
            {
                continue;
            }
            let title = if d["workflow"] == true {
                let id = d["preview"]["run"].as_str().unwrap_or_default();
                if !crate::workflows::current_review(self, id, &d["review"]) {
                    continue;
                }
                format!(
                    "Workflow · {}",
                    d["preview"]["name"].as_str().unwrap_or("step")
                )
            } else if path.starts_with("/review/") {
                let grant = d["kind"].as_str().unwrap_or_default();
                if !self.operator_for(grant)
                    || !self
                        .request_owner(d["requester"].as_str().unwrap_or_default())
                        .is_ok_and(|e| e.operator_for(grant))
                    || d["package"] == true && self.actor.is_none() && d["subject"] == "local"
                {
                    continue;
                }
                let label = d["preview"]["name"]
                    .as_str()
                    .or_else(|| d["preview"]["slug"].as_str())
                    .unwrap_or("change");
                format!(
                    "{} · {label}",
                    if grant == "publish" {
                        "Skill"
                    } else {
                        "Connection"
                    }
                )
            } else if path.starts_with("/approve/") {
                let Ok(requester) = self.request_owner(d["profile"].as_str().unwrap_or_default())
                else {
                    continue;
                };
                let Some(id) = d["requestId"].as_str() else {
                    continue;
                };
                if !seen.insert(id.to_string())
                    || !requester
                        .list_pending_approvals()
                        .iter()
                        .any(|p| p.request_id == id)
                {
                    continue;
                }
                d["target"].as_str().unwrap_or("Tool request").to_owned()
            } else {
                continue;
            };
            out.push(json!({"title":title,"subject":d["subject"],"expires":until,"path":path}))
        }
        Ok(out)
    }
    fn console_skill(&self, name: &str, prior: bool) -> Result<Value> {
        if !self.visible_standalone(name) || prior && !self.operator_for("publish") {
            return Err("Forbidden".into());
        }
        let db = self.db.lock();
        let head = registry::record(&db, name, None)?.ok_or("Skill not found")?;
        let previous = head["version"].as_u64().unwrap_or(1);
        let v = if prior {
            Some(previous.saturating_sub(1))
        } else {
            None
        };
        let row = registry::show(&db, name, v)?;
        let file = row["files"]
            .as_array()
            .and_then(|a| a.iter().find(|item| item["path"] == "SKILL.md"))
            .ok_or("Skill not found")?;
        let text = STANDARD
            .decode(file["data"].as_str().unwrap_or_default())
            .ok()
            .and_then(|v| String::from_utf8(v).ok())
            .ok_or("Invalid instructions")?;
        Ok(
            json!({"name":name,"text":text,"etag":row["etag"],"version":row["version"],"files":row["files"].as_array().map(Vec::len)}),
        )
    }

    fn console_edit(&self, v: &Value, retire: bool) -> Result<Value> {
        let name = v["name"].as_str().ok_or("Missing name")?;
        if !self.operator_for("publish") || !self.visible_standalone(name) {
            return Err("Forbidden".into());
        }
        let expected = v["expected"].as_str().ok_or("Missing revision")?;
        let row = registry::show(&self.db.lock(), name, None)?;
        if row["etag"] != expected {
            return Err("Conflict".into());
        }
        let mut req =
            json!({"action":if retire{"delete"}else{"import"},"name":name,"expected":expected});
        if !retire {
            let text = v["text"].as_str().ok_or("Missing instructions")?;
            req["files"] = Value::Array(
                row["files"]
                    .as_array()
                    .ok_or("Missing files")?
                    .iter()
                    .map(|f| {
                        let data = if f["path"] == "SKILL.md" {
                            json!(STANDARD.encode(text))
                        } else {
                            f["data"].clone()
                        };
                        json!({"path":f["path"],"data":data})
                    })
                    .collect(),
            );
        }
        self.skill_proposal(req)?;
        Ok(json!({"pending":true}))
    }

    async fn console_action(&self, v: Value) -> Result<Value> {
        self.revalidate()?;
        let action = v["action"].as_str().ok_or("Missing action")?;
        match action {
            "home" => {
                let workspace: String = self
                    .db
                    .lock()
                    .query_row("SELECT id FROM workspace", [], |r| r.get(0))
                    .map_err(|_| "No workspace")?;
                let skills=registry::search(&self.db.lock(),"")?.into_iter()
                  .filter(|s|s["name"].as_str().is_some_and(|n|self.visible_standalone(n)))
                  .map(|s|json!({"name":s["name"],"version":s["version"],"description":s["description"]})).collect::<Vec<_>>();
                let result = json!({"server":self.external_base()?,"workspace":workspace,"subject":self.console_subject(),
                 "profile":self.actor.as_ref().map_or("Owner",|a|&a.profile),"connections":self.operator_for("connections"),
                 "publish":self.operator_for("publish"),"review":self.operator_for("review"),"servers":self.client_catalog()?,
                 "skills":skills,"requests":self.console_requests()?});
                self.revalidate()?;
                Ok(result)
            }
            "skill" | "compare" => self.console_skill(
                v["name"].as_str().ok_or("Missing name")?,
                action == "compare",
            ),
            "edit" | "retire" => self.console_edit(&v, action == "retire"),
            "add" => {
                if !self.operator_for("connections") {
                    return Err("Forbidden".into());
                }
                self.propose(json!({"action":"add","slug":v["slug"],"url":v["url"]}))
                    .await?;
                Ok(json!({"pending":true}))
            }
            "refresh" | "signin" | "renew" => {
                let target = v["address"].as_str().ok_or("Missing connection")?;
                let c = self.selected(&json!({"address":target}))?;
                if c.address != target || v["generation"] != c.generation {
                    return Err("Conflict".into());
                }
                if action == "refresh" {
                    if !self.may_refresh_catalog(&c) {
                        return Err("Forbidden".into());
                    }
                    self.refresh_catalog(&c).await?;
                    return Ok(json!({"updated":true}));
                }
                if !self.can_refresh(&c) || self.auth_owner(&c)? != self.console_subject() {
                    return Err("Forbidden".into());
                }
                let data = self
                    .auth_action(
                        "refresh",
                        &json!({"address":target,"mode":if action=="signin"{"link"}else{"silent"}}),
                    )
                    .await?;
                if action == "signin" {
                    let url = data["authUrl"]
                        .as_str()
                        .filter(|u| {
                            self.external_base()
                                .is_ok_and(|b| u.starts_with(&format!("{b}/oauth/start/")))
                        })
                        .ok_or("Could not start sign-in")?;
                    return Ok(json!({"location":url}));
                }
                if data["lastFailure"].is_string() {
                    return Err("Sign in again".into());
                }
                Ok(json!({"updated":true}))
            }
            _ => Err("Unknown action".into()),
        }
    }
}

pub(crate) async fn serve(e: &LinkEngine, req: Request) -> Response {
    let page = req.uri().path() == "/console";
    let Ok((viewer, session)) = e.browser_user(req.headers()) else {
        return if page && req.method() == "GET" {
            Redirect::to("/session").into_response()
        } else {
            StatusCode::UNAUTHORIZED.into_response()
        };
    };
    let csrf = sha256_hex(format!("link-console:{session}").as_bytes());
    let mut response = if page && req.method() == "GET" {
        let nonce = hex::encode(rand::random::<[u8; 24]>());
        let html = include_str!("console/page.html")
            .replace("__LINK_CSRF__", &csrf)
            .replace("__NONCE__", &nonce)
            .replace("__CSS__", include_str!("console/styles.css"))
            .replace("__JS__", include_str!("console/client.js"));
        let mut r = Html(html).into_response();
        r.headers_mut().insert("content-security-policy",format!("default-src 'none'; style-src 'nonce-{nonce}'; script-src 'nonce-{nonce}'; connect-src 'self'; img-src 'self' data:; frame-ancestors 'none'; base-uri 'none'; form-action 'self'").parse().unwrap());
        r
    } else if !page && req.method() == "POST" {
        let h = req.headers();
        if h.get("origin").is_none()
            || h.get("x-link-console")
                .is_none_or(|v| !bool::from(v.as_bytes().ct_eq(csrf.as_bytes())))
            || !h
                .get("content-type")
                .and_then(|v| v.to_str().ok())
                .is_some_and(|s| s.split(';').next() == Some("application/json"))
        {
            return StatusCode::FORBIDDEN.into_response();
        }
        let Ok(body) = axum::body::to_bytes(req.into_body(), registry::HTTP_LIMIT).await else {
            return StatusCode::PAYLOAD_TOO_LARGE.into_response();
        };
        let Ok(v) = serde_json::from_slice::<Value>(&body) else {
            return StatusCode::BAD_REQUEST.into_response();
        };
        if v["action"] == "logout" {
            if e.db
                .lock()
                .execute("DELETE FROM web_sessions WHERE digest=?", [session])
                .is_err()
            {
                return StatusCode::SERVICE_UNAVAILABLE.into_response();
            }
            let mut r = Json(json!({"signedOut":true})).into_response();
            r.headers_mut().insert(
                "set-cookie",
                "__Host-link_session=; Path=/; Secure; HttpOnly; SameSite=Strict; Max-Age=0"
                    .parse()
                    .unwrap(),
            );
            r
        } else {
            match viewer.console_action(v).await {
                Ok(data)=>Json(data).into_response(),
                Err(msg) if msg=="Forbidden"=>StatusCode::FORBIDDEN.into_response(),
                Err(msg) if msg.starts_with("Conflict")||msg=="Skill not found"=>StatusCode::CONFLICT.into_response(),
                Err(_)=>(StatusCode::BAD_REQUEST,Json(json!({"error":"Check the selected account, input, and current permissions."}))).into_response(),
            }
        }
    } else {
        StatusCode::METHOD_NOT_ALLOWED.into_response()
    };
    for (k, v) in [
        ("cache-control", "no-store"),
        ("referrer-policy", "no-referrer"),
        ("x-content-type-options", "nosniff"),
    ] {
        response.headers_mut().insert(k, v.parse().unwrap());
    }
    response
}
