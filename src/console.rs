//! Optional same-origin console. Authorize from the live session, never from
//! a role, capability or selected account supplied by the browser.
use crate::{engine::LinkEngine, ids::sha256_hex, skill_registry as registry};
use axum::{
    Json,
    body::{Body, Bytes},
    extract::Request,
    http::{
        StatusCode,
        header::{CONTENT_LENGTH, CONTENT_TYPE},
    },
    response::{IntoResponse, Redirect, Response},
};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde_json::{Value, json};
use subtle::ConstantTimeEq;
type Result<T> = std::result::Result<T, String>;

/// A separate representation of the same single-use form. Its original
/// handler still checks the authenticated session, nonce and live grants.
pub(crate) fn inline(e: &LinkEngine, req: &Request, session: &str, data: &Value) -> bool {
    enabled(e)
        && data["consolePath"] == req.uri().path()
        && req.headers().get("x-link-console").is_some_and(|v| {
            bool::from(
                v.as_bytes()
                    .ct_eq(sha256_hex(format!("link-console:{session}").as_bytes()).as_bytes()),
            )
        })
}
pub(crate) fn review_json(data: Value) -> Response {
    let mut res = Json(data).into_response();
    for (k, v) in [
        ("cache-control", "no-store"),
        ("referrer-policy", "no-referrer"),
        ("x-content-type-options", "nosniff"),
    ] {
        res.headers_mut().insert(k, v.parse().unwrap());
    }
    res
}

pub(crate) fn enabled(e: &LinkEngine) -> bool {
    std::env::var("LINK_WEB_CONSOLE").as_deref() == Ok("1") && e.config.public_origin.is_some()
}

fn console_services() -> Value {
    json!(
        crate::gateway::discovery::PROVIDERS
            .iter()
            .map(|(name, description, url)| json!({
                "name":name,"slug":name.to_lowercase(),"description":description,"url":url
            }))
            .collect::<Vec<_>>()
    )
}

impl LinkEngine {
    fn console_permits(&self, grant: &str) -> bool {
        self.operator_for(grant) || self.actor.is_none() && self.scope.is_none() && !self.shared()
    }
    fn may_refresh_catalog(&self, c: &crate::gateway::Connection) -> bool {
        self.actor.is_none()
            || self.console_permits("connections")
                && !self.individual(c).unwrap_or(true)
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
                if self.actor.is_some() && !owns && self.member_connection(c).is_err() {
                    continue;
                }
                row["account"] = if owns {
                    json!(self.console_subject())
                } else {
                    json!("Shared")
                };
                row["generation"] = json!(c.generation);
                row["auth"]["canRefresh"] = json!(owns && c.method.is_some());
                row["auth"]["canRefreshSilently"] =
                    json!(owns && row["auth"]["canRefreshSilently"] == true);
                row["capabilities"] = json!({"refresh":self.may_refresh_catalog(c),"auth":owns&&c.method.is_some(),"access":false});
                if !owns && self.actor.is_some() {
                    let status = if matches!(
                        row["auth"]["state"].as_str(),
                        Some("expired" | "failed" | "sign_in_required")
                    ) {
                        "sign_in_required"
                    } else {
                        "shared"
                    };
                    row["auth"] = json!({"state":status,"canRefresh":false});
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
                if t["policy"] != "block"
                    && self
                        .actor
                        .as_ref()
                        .is_some_and(|a| a.policy.requires_review(&format!("{slug}.{name}")))
                {
                    item["policy"] = json!("ask");
                }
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
                            | "accountMode"
                            | "brand"
                            | "host"
                            | "icon"
                            | "providerAccount"
                            | "addedBy"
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
        if !self.console_permits("review") {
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
                if d["preview"]["teamCopy"].is_string() && self.actor.is_some()
                    || !self.operator_for(grant)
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
            let category = if d["workflow"] == true {
                "workflow"
            } else if path.starts_with("/approve/") {
                "request"
            } else {
                "proposal"
            };
            let service = d["app"]
                .as_str()
                .and_then(|id| self.db.get_app(id).ok().flatten())
                .map(|a| a.name);
            out.push(
                json!({"title":title,"subject":d["subject"],"expires":until,"path":path,
                "category":category,"service":service}),
            )
        }
        Ok(out)
    }
    pub(crate) fn console_skill(&self, name: &str, prior: bool) -> Result<Value> {
        if !self.visible_standalone(name) || prior && !self.console_permits("publish") {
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
        let files = row["files"].as_array().ok_or("Files unavailable")?;
        let attachments = files
            .iter()
            .filter(|f| f["path"] != "SKILL.md")
            .map(|f| json!({"path":f["path"],"digest":f["digest"]}))
            .collect::<Vec<_>>();
        Ok(
            json!({"name":name,"text":text,"etag":row["etag"],"version":row["version"],
            "files":files.len(),"attachments":attachments}),
        )
    }

    pub(crate) fn console_edit(&self, v: &Value, retire: bool) -> Result<Value> {
        let name = v["name"].as_str().ok_or("Missing name")?;
        if !self.console_permits("publish") || !self.visible_standalone(name) {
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
        if !self.shared() {
            return self.registry_source(
                serde_json::from_value(req).map_err(|_| "Invalid skill")?,
                "link",
            );
        }
        self.skill_proposal(req)?;
        Ok(json!({"pending":true}))
    }

    fn console_devices(&self) -> Result<Value> {
        if !self.shared() {
            return Ok(json!([]));
        }
        if let Some(a) = &self.actor
            && a.role != "admin"
        {
            return Ok(
                json!([{"name":a.device,"profile":a.profile,"subject":a.subject,"current":true,"expiresAt":a.expires_at}]),
            );
        }
        let cmd = serde_json::from_value(json!({"action":"list"}))
            .map_err(|_| "Invalid roster request")?;
        let roster = self.workspace_control(self.actor.as_ref(), cmd)?;
        let now = chrono::Utc::now().timestamp();
        let devices = roster["devices"]
            .as_array()
            .ok_or("Device list unavailable")?
            .iter()
            .filter(|v| v["revoked"] == false && v["expiresAt"].as_i64().is_some_and(|t| t > now))
            .map(|v| {
                let current = self.actor.as_ref().is_some_and(|a| v["id"] == a.device_id);
                json!({
                    "name": v["name"], "profile": v["profile"], "subject": v["subject"],
                    "expiresAt": v["expiresAt"], "current": current
                })
            })
            .collect();
        Ok(Value::Array(devices))
    }

    async fn console_action(&self, v: Value, session: &str) -> Result<Value> {
        self.revalidate()?;
        let action = v["action"].as_str().ok_or("Missing action")?;
        match action {
            "home" => {
                let workspace: String = if self.shared() {
                    self.db
                        .lock()
                        .query_row("SELECT id FROM workspace", [], |r| r.get(0))
                        .map_err(|_| "No workspace")?
                } else {
                    "Personal".into()
                };
                let candidates = registry::search(&self.db.lock(), "")?;
                let skills = candidates.into_iter()
                    .filter(|s| s["name"].as_str().is_some_and(|n| self.visible_standalone(n)))
                    .map(|s| json!({"name":s["name"], "version":s["version"], "description":s["description"]}))
                    .collect::<Vec<_>>();
                let until: i64 = self
                    .db
                    .lock()
                    .query_row(
                        "SELECT expires FROM web_sessions WHERE digest=?",
                        [session],
                        |row| row.get(0),
                    )
                    .map_err(|_| "Forbidden")?;
                let result = json!({
                    "server":self.external_base()?, "workspace":workspace, "subject":self.console_subject(),
                    "role":self.actor.as_ref().map_or("owner", |a| a.role.as_str()),
                    "profile":self.actor.as_ref().map_or("Owner", |a| a.profile.as_str()),
                    "library":self.library_summary()?, "agents":self.console_devices()?, "sessionExpires":until,
                    "audit":self.operator_for("audit"), "templates":console_services(),
                    "connections":self.console_permits("connections"), "publish":self.console_permits("publish"),
                    "review":self.console_permits("review"), "servers":self.client_catalog()?,
                    "skills":skills, "requests":self.console_requests()?
                });
                self.revalidate()?;
                Ok(result)
            }
            "skill" | "compare" => self.console_skill(
                v["name"].as_str().ok_or("Missing name")?,
                action == "compare",
            ),
            "edit" | "retire" => self.console_edit(&v, action == "retire"),
            "activity" => self.console_activity(),
            "library" => self.library_action(&v["input"]).await,
            "discover" => {
                if !self.console_permits("connections") {
                    return Err("Forbidden".into());
                }
                let mut details = self
                    .discover_url(
                        &json!({"action":"add","slug":v["slug"],"url":v["url"],"preview":true}),
                    )
                    .await?;
                self.revalidate()?;
                details
                    .as_object_mut()
                    .ok_or("Invalid metadata")?
                    .retain(|key, _| {
                        matches!(
                            key.as_str(),
                            "needsSignIn"
                                | "issuer"
                                | "registration"
                                | "toolCount"
                                | "tools"
                                | "scope"
                                | "reviewDigest"
                        )
                    });
                Ok(details)
            }
            "add" => {
                if !self.console_permits("connections") {
                    return Err("Forbidden".into());
                }
                if !self.shared() {
                    let digest = v["reviewed"]
                        .as_str()
                        .filter(|d| !d.is_empty())
                        .ok_or("Discovery required")?;
                    let res=self.discover_url(&json!({"action":"add","slug":v["slug"],"url":v["url"],"reviewed":digest,"register":v["register"]==true,"label":v["label"]})).await?;
                    self.revalidate()?;
                    if !res["address"].is_string() {
                        return Err("Registration required".into());
                    }
                    return Ok(
                        json!({"saved":true,"address":res["address"],"needsSignIn":res["needsSignIn"],"location":res["authUrl"]}),
                    );
                }
                let mut proposal = json!({"action":"add","slug":v["slug"],"url":v["url"],"register":v["register"]==true});
                if let Some(label) = v["label"].as_str().filter(|value| !value.trim().is_empty()) {
                    proposal["label"] = json!(label);
                }
                self.propose_reviewed(proposal, v["reviewed"].as_str())
                    .await?;
                Ok(json!({"pending":true}))
            }
            "refresh" | "signin" | "renew" | "cancel" => {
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
                        if action == "cancel" {
                            "cancel"
                        } else {
                            "refresh"
                        },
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
                if action != "cancel" && data["lastFailure"].is_string() {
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
        let (len, body) = console_page_stream(csrf.clone(), nonce.clone());
        let mut r = (
            [
                (CONTENT_TYPE, "text/html; charset=utf-8".to_string()),
                (CONTENT_LENGTH, len.to_string()),
            ],
            body,
        )
            .into_response();
        r.headers_mut().insert("content-security-policy",format!("default-src 'none'; style-src 'nonce-{nonce}'; script-src 'nonce-{nonce}'; connect-src 'self'; img-src 'self' data:; font-src data:; frame-ancestors 'none'; base-uri 'none'; form-action 'self'").parse().unwrap());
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
            match viewer.console_action(v,&session).await {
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

const CONSOLE_PAGE: &str = include_str!("console/page.html");
const CONSOLE_CSS: &[u8] = include_bytes!("console/styles.css");
const CONSOLE_GEIST: &[u8] = include_bytes!("console/Geist.woff2");
const CONSOLE_MONO: &[u8] = include_bytes!("console/GeistMono.woff2");
const CONSOLE_INDEX: &[u8] = include_bytes!("library/art/index.json");
const CONSOLE_ART: &[u8] = include_bytes!("library/art/marks.json");
const CONSOLE_GLYPHS: &[u8] = include_bytes!("console/glyphs.json");
const CONSOLE_NOTICE: &str = include_str!("library/art/NOTICE.txt");
const CONSOLE_JS: &[u8] = concat!(
    include_str!("console/client.js"),
    "\n",
    include_str!("console/connections.js"),
    "\n",
    include_str!("console/review.js"),
    "\n",
    include_str!("console/skills.js"),
    "\n",
    include_str!("console/teams.js")
)
.as_bytes();

enum PagePart {
    Static(&'static [u8]),
    Owned(String),
    Base64(&'static [u8], usize),
    Credits,
}

fn escaped_credits() -> String {
    serde_json::to_string(CONSOLE_NOTICE)
        .expect("serializable NOTICE.txt")
        .replace('<', "\\u003c")
}

fn credits_len() -> usize {
    static LEN: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
    *LEN.get_or_init(|| escaped_credits().len())
}

fn base64_encoded_len(raw_len: usize) -> usize {
    raw_len.div_ceil(3) * 4
}

fn console_page_stream(csrf: String, nonce: String) -> (usize, Body) {
    let (p0, rest) = CONSOLE_PAGE
        .split_once("__LINK_CSRF__")
        .expect("csrf placeholder");
    let (p1, rest) = rest
        .split_once("__NONCE__")
        .expect("style nonce placeholder");
    let (p2, rest) = rest.split_once("__GEIST__").expect("geist placeholder");
    let (p3, rest) = rest.split_once("__MONO__").expect("mono placeholder");
    let (p4, rest) = rest.split_once("__CSS__").expect("css placeholder");
    let (p5, rest) = rest
        .split_once("__NONCE__")
        .expect("script nonce placeholder");
    let (p6, rest) = rest.split_once("__INDEX__").expect("index placeholder");
    let (p7, rest) = rest.split_once("__ART__").expect("art placeholder");
    let (p8, rest) = rest.split_once("__GLYPHS__").expect("glyphs placeholder");
    let (p9, rest) = rest.split_once("__CREDITS__").expect("credits placeholder");
    let (p10, p11) = rest.split_once("__JS__").expect("js placeholder");

    let content_len = p0.len()
        + csrf.len()
        + p1.len()
        + nonce.len()
        + p2.len()
        + base64_encoded_len(CONSOLE_GEIST.len())
        + p3.len()
        + base64_encoded_len(CONSOLE_MONO.len())
        + p4.len()
        + CONSOLE_CSS.len()
        + p5.len()
        + nonce.len()
        + p6.len()
        + CONSOLE_INDEX.len()
        + p7.len()
        + CONSOLE_ART.len()
        + p8.len()
        + CONSOLE_GLYPHS.len()
        + p9.len()
        + credits_len()
        + p10.len()
        + CONSOLE_JS.len()
        + p11.len();

    let parts = std::collections::VecDeque::from([
        PagePart::Static(p0.as_bytes()),
        PagePart::Owned(csrf),
        PagePart::Static(p1.as_bytes()),
        PagePart::Owned(nonce.clone()),
        PagePart::Static(p2.as_bytes()),
        PagePart::Base64(CONSOLE_GEIST, 0),
        PagePart::Static(p3.as_bytes()),
        PagePart::Base64(CONSOLE_MONO, 0),
        PagePart::Static(p4.as_bytes()),
        PagePart::Static(CONSOLE_CSS),
        PagePart::Static(p5.as_bytes()),
        PagePart::Owned(nonce),
        PagePart::Static(p6.as_bytes()),
        PagePart::Static(CONSOLE_INDEX),
        PagePart::Static(p7.as_bytes()),
        PagePart::Static(CONSOLE_ART),
        PagePart::Static(p8.as_bytes()),
        PagePart::Static(CONSOLE_GLYPHS),
        PagePart::Static(p9.as_bytes()),
        PagePart::Credits,
        PagePart::Static(p10.as_bytes()),
        PagePart::Static(CONSOLE_JS),
        PagePart::Static(p11.as_bytes()),
    ]);

    let stream = futures_util::stream::unfold(parts, |mut q| async move {
        const RAW_CHUNK: usize = 24_576; // Multiple of 3 -> exact 32 KiB base64 chunks
        loop {
            match q.pop_front()? {
                PagePart::Static([]) => continue,
                PagePart::Static(b) => {
                    return Some((
                        Ok::<Bytes, std::convert::Infallible>(Bytes::from_static(b)),
                        q,
                    ));
                }
                PagePart::Owned(s) => return Some((Ok(Bytes::from(s)), q)),
                PagePart::Base64(raw, off) => {
                    if off >= raw.len() {
                        continue;
                    }
                    let end = (off + RAW_CHUNK).min(raw.len());
                    let mut buf = vec![0u8; base64_encoded_len(end - off)];
                    let n = STANDARD
                        .encode_slice(&raw[off..end], &mut buf)
                        .expect("base64 chunk");
                    buf.truncate(n);
                    if end < raw.len() {
                        q.push_front(PagePart::Base64(raw, end));
                    }
                    return Some((Ok(Bytes::from(buf)), q));
                }
                PagePart::Credits => return Some((Ok(Bytes::from(escaped_credits())), q)),
            }
        }
    });
    (content_len, Body::from_stream(stream))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn console_page_stream_matches_reference_html_and_length() {
        let csrf = "0123456789abcdef".repeat(4);
        let nonce = "fedcba9876543210".repeat(3);
        let expected = include_str!("console/page.html")
            .replace("__LINK_CSRF__", &csrf)
            .replace("__NONCE__", &nonce)
            .replace("__CSS__", include_str!("console/styles.css"))
            .replace(
                "__GEIST__",
                &STANDARD.encode(include_bytes!("console/Geist.woff2")),
            )
            .replace(
                "__MONO__",
                &STANDARD.encode(include_bytes!("console/GeistMono.woff2")),
            )
            .replace("__INDEX__", include_str!("library/art/index.json"))
            .replace("__ART__", include_str!("library/art/marks.json"))
            .replace("__GLYPHS__", include_str!("console/glyphs.json"))
            .replace(
                "__CREDITS__",
                &json!(include_str!("library/art/NOTICE.txt"))
                    .to_string()
                    .replace('<', "\\u003c"),
            )
            .replace(
                "__JS__",
                concat!(
                    include_str!("console/client.js"),
                    "\n",
                    include_str!("console/connections.js"),
                    "\n",
                    include_str!("console/review.js"),
                    "\n",
                    include_str!("console/skills.js"),
                    "\n",
                    include_str!("console/teams.js")
                ),
            );
        let (len, body) = console_page_stream(csrf, nonce);
        let actual = axum::body::to_bytes(body, 2 * 1024 * 1024).await.unwrap();
        assert_eq!(len, actual.len());
        assert_eq!(actual.as_ref(), expected.as_bytes());
    }
}
