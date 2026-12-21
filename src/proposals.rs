//! A proposal never contains an executable command or a secret. A second
//! principal reviews the exact staged change. Review is not a model tool.
use crate::{engine::LinkEngine, ids::sha256_hex};
use axum::{
    extract::Request,
    http::StatusCode,
    response::{IntoResponse, Response},
};
use rusqlite::params;
use serde_json::{Value, json};
type Result<T> = std::result::Result<T, String>;
fn err(_: rusqlite::Error) -> String {
    "Cannot read proposal state".into()
}

pub(crate) fn tool() -> Value {
    json!({"name":"link_connections","description":"Inspect a managed HTTP connection or request an independent operator review. Use the current revision as expected for any change.",
        "inputSchema":{"type":"object","required":["action","slug"],"additionalProperties":false,
        "properties":{"action":{"type":"string","enum":["inspect","add","edit","refresh","remove"]},"slug":{"type":"string"},"label":{"type":"string"},"url":{"type":"string"},"expected":{"type":"string"},"register":{"type":"boolean"},"authorize":{"type":"boolean"}}}})
}

impl LinkEngine {
    pub(crate) fn operator_for(&self, grant: &str) -> bool {
        self.shared()
            && self.revalidate().is_ok()
            && match &self.actor {
                Some(a) => {
                    a.role != "service"
                        && a.policy.allows("admin", grant)
                        && self.scope.as_ref().is_some_and(|s| !s.read_only)
                }
                None => self.scope.is_none(),
            }
    }
    fn snapshot(&self, slug: &str) -> Result<Value> {
        let address = format!("tools.{slug}.user.default");
        let Some(c) = self
            .connections()?
            .into_iter()
            .find(|c| c.address == address)
        else {
            return Ok(Value::Null);
        };
        if !matches!(c.transport.as_str(), "http" | "remote") {
            return Err("Only HTTP connections can be proposed".into());
        }
        let private = self.secret_for(&c)?;
        let endpoint = private.config["endpoint"]
            .as_str()
            .and_then(|s| url::Url::parse(s).ok())
            .ok_or("Invalid provider")?;
        let db = self.db.lock();
        let id: String = db
            .query_row(
                "SELECT app_id FROM gateway_connections WHERE address=? AND generation=?",
                params![address, c.generation],
                |r| r.get(0),
            )
            .map_err(err)?;
        let grant_rows = db
            .prepare(
                "SELECT principal,kind,target,effect FROM workspace_rules WHERE
            (kind='app' AND target=?1) OR (kind='connection' AND target=?2) OR
            (kind='tool' AND instr(target,?2||'.')=1) OR (kind='account' AND target='saved/'||?3)
            ORDER BY principal,kind,target",
            )
            .map_err(err)?
            .query_map(
                params![slug, address.trim_start_matches("tools."), address],
                |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                        r.get::<_, String>(3)?,
                    ))
                },
            )
            .map_err(err)?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(err)?;
        let affected: i64 = db
            .query_row(
                "SELECT count(*) FROM profile_members WHERE target IN (?1,?2,'*')",
                params![slug, address.trim_start_matches("tools.")],
                |r| r.get(0),
            )
            .map_err(err)?;
        let tools=db.prepare("SELECT t.path,t.policy,r.current_hash FROM effective_gateway_tools t LEFT JOIN tool_review r ON r.path=t.path WHERE t.address=? ORDER BY t.path").map_err(err)?
            .query_map([&address],|r|Ok(json!({"path":r.get::<_,String>(0)?,"policy":r.get::<_,String>(1)?,"definition":r.get::<_,Option<String>>(2)?}))).map_err(err)?
            .collect::<rusqlite::Result<Vec<_>>>().map_err(err)?;
        let scope = private
            .grant
            .as_ref()
            .and_then(|g| g.scope.as_deref())
            .or_else(|| private.config["oauth"]["scope"].as_str());
        let mut row = json!({"id":id,"address":address,"label":c.label,"generation":c.generation,"origin":endpoint.origin().ascii_serialization(),
            "pathDigest":sha256_hex(endpoint.path().as_bytes()),"scope":scope,"items":tools,"grants":grant_rows.len(),"profiles":affected});
        let revision = sha256_hex(json!([row, grant_rows]).to_string().as_bytes());
        row["revision"] = json!(revision);
        Ok(row)
    }

    pub(crate) async fn propose(&self, input: Value) -> Result<Value> {
        self.propose_reviewed(input, None).await
    }
    pub(crate) async fn propose_reviewed(
        &self,
        mut input: Value,
        reviewed: Option<&str>,
    ) -> Result<Value> {
        if !self.operator_for("connections") {
            return Err("Independent connection management grant required".into());
        }
        let m = input.as_object().ok_or("Invalid proposal")?;
        for (k, v) in m {
            let valid = match k.as_str() {
                "action" | "slug" | "label" | "url" | "expected" => v.as_str().is_some_and(|s| {
                    !s.is_empty() && s.len() <= 2048 && !s.chars().any(char::is_control)
                }),
                "authorize" | "register" => v.is_boolean(),
                _ => false,
            };
            if !valid {
                return Err("Invalid public proposal fields".into());
            }
        }
        let slug = input["slug"]
            .as_str()
            .filter(|s| crate::ids::validate_slug(s))
            .ok_or("Invalid slug")?
            .to_owned();
        let op = input["action"]
            .as_str()
            .ok_or("Missing action")?
            .to_string();
        let current = self.snapshot(&slug)?;
        if op == "inspect" {
            return Ok(json!({"current":current}));
        }
        if op == "add" {
            if !current.is_null() || input.get("expected").is_some() {
                return Err("Connection already exists".into());
            }
        } else if current.is_null() || current["revision"] != input["expected"] {
            return Err("Connection changed. Inspect its current revision.".into());
        }
        let mut diff =
            json!({"action":op,"slug":slug,"current":current,"nextLabel":input["label"]});
        if input["label"].as_str().is_some_and(|s| s.len() > 128) {
            return Err("Label too long".into());
        }
        match op.as_str() {
            "remove" => {
                if input.as_object().unwrap().len() != 3 {
                    return Err("Use only slug, revision and action to remove".into());
                }
            }
            "edit" if input["url"].is_null() => {
                if !input["label"].is_string() {
                    return Err("Expected label or endpoint".into());
                }
            }
            "refresh" => {
                let c = self.selected(&json!({"address":current["address"]}))?;
                let tools = self.provider_catalog(&c).await?;
                diff["catalog"] = catalog_summary(&tools);
            }
            "add" | "edit" => {
                if !input["url"].is_string() {
                    return Err("HTTP endpoint required".into());
                }
                input["preview"] = json!(true);
                let plan = self.discover_url(&input).await?;
                if let Some(digest) = reviewed
                    && plan["reviewDigest"] != digest
                {
                    return Err("Conflict: provider catalog changed since preview".into());
                }
                if plan["registration"] == "manual"
                    || plan["registration"] == "dynamic" && input["register"] != true
                {
                    return Err("An owner must configure registration or explicitly request provider registration".into());
                }
                diff["discovery"] = plan;
            }
            _ => return Err("Unsupported proposal action".into()),
        }
        let digest = sha256_hex(json!([&input, &diff]).to_string().as_bytes());
        let data = json!({"kind":"connections","input":input,"preview":diff,"digest":digest,"requester":self.scope_id(),
            "subject":self.actor.as_ref().map_or("local",|a|&a.subject)});
        self.record("proposal.connections", "pending", None, None, None)?;
        Ok(
            json!({"status":"review-required","current":current,"preview":diff,"digest":digest,"reviewUrl":self.capability("review",data)?}),
        )
    }

    async fn apply_connection(&self, d: &Value) -> Result<Value> {
        let mut input = d["input"].clone();
        let slug = input["slug"]
            .as_str()
            .ok_or("Missing connection")?
            .to_owned();
        let current = self.snapshot(&slug)?;
        if current != d["preview"]["current"] {
            return Err("State changed".into());
        }
        let op = input["action"]
            .as_str()
            .ok_or("Missing operation")?
            .to_string();
        input["expected"] = current["generation"].clone();
        input["expectedId"] = current["id"].clone();
        if op == "remove" {
            input["confirm"] = current["address"].clone();
            return self.manage_connection(&input).await;
        }
        if input["url"].is_string() {
            input["preview"] = json!(false);
            input["reviewed"] = d["preview"]["discovery"]["reviewDigest"].clone();
            let mut actor = self.clone();
            actor.audit.added_by = d["subject"].as_str().map(str::to_owned);
            return actor.discover_url(&input).await;
        }
        let address = current["address"].as_str().ok_or("Missing address")?;
        let lock = self.gateway.auth.lock(address);
        let _guard = lock.lock().await;
        let mut c = self.selected(&json!({"address":address}))?;
        if op == "refresh" {
            let tools = self.provider_catalog(&c).await?;
            if catalog_summary(&tools) != d["preview"]["catalog"]
                || self.snapshot(&slug)? != current
            {
                return Err("Catalog changed".into());
            }
            self.replace_tools(&c, &tools)?;
        } else {
            if self.snapshot(&slug)? != current {
                return Err("Connection changed".into());
            }
            c.label = input["label"].as_str().ok_or("Missing label")?.to_owned();
            c.generation += 1;
            let mut db = self.db.lock();
            let tx = db.transaction().map_err(err)?;
            if tx.execute("UPDATE gateway_connections SET public=?,generation=? WHERE address=? AND generation=? AND app_id=?",
                params![serde_json::to_string(&c).map_err(|_|"Invalid connection")?,c.generation,address,c.generation-1,current["id"].as_str()]).map_err(err)?!=1{return Err("Connection changed".into())}
            tx.execute(
                "UPDATE apps SET name=?,updated_at=? WHERE id=?",
                params![
                    c.label,
                    chrono::Utc::now().to_rfc3339(),
                    current["id"].as_str()
                ],
            )
            .map_err(err)?;
            tx.commit().map_err(err)?
        }
        self.gateway.auth.forget(address);
        self.gateway.sessions.invalidate(address);
        self.cancel_connection_requests(
            current["id"].as_str().unwrap_or_default(),
            "user.default.",
        );
        self.gateway.auth.changed();
        Ok(json!({"address":address}))
    }

    pub(crate) async fn review_proposal(&self, req: Request) -> Response {
        let Ok((viewer, session)) = self.browser_user(req.headers()) else {
            return StatusCode::UNAUTHORIZED.into_response();
        };
        let path = req.uri().path().to_string();
        let Some((_, d)) = self.pending_page(&path) else {
            return StatusCode::GONE.into_response();
        };
        if d["workflow"] == true {
            return self.workflow_review(req, &viewer, &session, &d).await;
        }
        let grant = d["kind"].as_str().unwrap_or_default();
        if d["package"] == true && viewer.actor.is_none() && d["subject"] == "local" {
            return StatusCode::FORBIDDEN.into_response();
        }
        if d["preview"]["teamCopy"].is_string() && viewer.actor.is_some()
            || !viewer.operator_for(grant)
            || viewer
                .actor
                .as_ref()
                .is_some_and(|a| a.subject == d["subject"] || !a.policy.allows("admin", "review"))
        {
            return StatusCode::FORBIDDEN.into_response();
        }
        let Ok(requester) = self.request_owner(d["requester"].as_str().unwrap_or_default()) else {
            return StatusCode::GONE.into_response();
        };
        if !requester.operator_for(grant) {
            return StatusCode::FORBIDDEN.into_response();
        }
        let csrf = sha256_hex(format!("{}:{session}", d["nonce"]).as_bytes());
        let inline = crate::console::inline(self, &req, &session, &d);
        if req.method() == "GET" {
            if inline {
                return crate::console::review_json(
                    json!({"subject":d["subject"],"preview":d["preview"],"kind":grant,"csrf":csrf}),
                );
            }
            let body = crate::web::escape(
                &serde_json::to_string_pretty(&d["preview"]).unwrap_or_default(),
            );
            return crate::web::page(format!(
                "<h1>Review a proposed change</h1><p>Requested by {}</p><pre>{body}</pre><form method=post><input type=hidden name=csrf value=\"{csrf}\"><button name=action value=approve>Apply this change</button><button name=action value=decline>Decline</button></form>",
                crate::web::escape(d["subject"].as_str().unwrap_or_default())
            ));
        }
        if req.method() != "POST" {
            return StatusCode::METHOD_NOT_ALLOWED.into_response();
        }
        let Ok(bytes) = axum::body::to_bytes(req.into_body(), 4096).await else {
            return StatusCode::BAD_REQUEST.into_response();
        };
        let form = url::form_urlencoded::parse(&bytes).collect::<Vec<_>>();
        if form.len() != 2 || !form.iter().any(|(k, v)| k == "csrf" && v == &csrf) {
            return StatusCode::BAD_REQUEST.into_response();
        }
        let Some(action) = form.iter().find_map(|(k, v)| {
            (k == "action" && matches!(&**v, "approve" | "decline")).then_some(v)
        }) else {
            return StatusCode::BAD_REQUEST.into_response();
        };
        if !self.claim_page(&path) {
            return StatusCode::GONE.into_response();
        }
        let mut approved = requester.traced();
        approved.audit.reviewer = Some(
            viewer
                .actor
                .as_ref()
                .map_or("local", |a| &a.subject)
                .to_string(),
        );
        let op = format!("proposal.{grant}");
        let record = |state| approved.record(&op, state, None, d["digest"].as_str(), None);
        if viewer.revalidate().is_err() || approved.revalidate().is_err() {
            return StatusCode::FORBIDDEN.into_response();
        }
        if action == "decline" {
            return if record("declined").is_ok() {
                if inline {
                    crate::console::review_json(json!({"declined":true}))
                } else {
                    crate::web::page("<h1>Declined</h1>".into())
                }
            } else {
                StatusCode::SERVICE_UNAVAILABLE.into_response()
            };
        }
        if record("approved").is_err() {
            return StatusCode::SERVICE_UNAVAILABLE.into_response();
        }
        let result = match grant {
            "connections" => self.apply_connection(&d).await,
            "publish" if d["package"] == true => requester.release_package(&d),
            "publish" if d["preview"]["upstream"]["kind"] == "git" => self.apply_skill(&d),
            "publish" if d["preview"]["upstream"].is_object() => {
                crate::mcp::upstream::recheck(&requester, &d["preview"]["upstream"])
                    .await
                    .and_then(|_| self.apply_skill(&d))
            }
            "publish" => self.apply_skill(&d),
            _ => Err("Unsupported proposal".into()),
        };
        match result {
            Ok(v) => {
                let _ = record("completed");
                if inline {
                    let next = v["authUrl"].as_str().filter(|link| {
                        self.external_base()
                            .is_ok_and(|origin| link.starts_with(&format!("{origin}/oauth/start/")))
                    });
                    return crate::console::review_json(json!({"applied":true,"next":next}));
                }
                let mut done = "<h1>Change applied</h1>".to_owned();
                if let Some(link) = v["authUrl"].as_str() {
                    done += &format!(
                        "<p><a href=\"{}\">Connect account</a></p>",
                        crate::web::escape(link)
                    )
                }
                crate::web::page(done)
            }
            Err(_) => {
                let _ = record("failed");
                (StatusCode::CONFLICT,"Request changed or provider unavailable. Inspect current state before trying again.").into_response()
            }
        }
    }
}

pub(crate) fn catalog_summary(tools: &[Value]) -> Value {
    json!({"digest":sha256_hex(json!(tools).to_string().as_bytes()),"tools":tools.iter().map(|t|&t["name"]).collect::<Vec<_>>()})
}
