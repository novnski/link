use super::*;
use rusqlite::{OptionalExtension, params};

/// Mask credential-like fields recursively before presenting a request to a reviewer.
pub(crate) fn review_input(input: &Value) -> Value {
    let mut masked = input.clone();
    fn hide(v: &mut Value) {
        match v {
            Value::Object(m) => {
                for (k, v) in m {
                    let field = k.to_ascii_lowercase().replace(['-', '_'], "");
                    if [
                        "password",
                        "secret",
                        "token",
                        "apikey",
                        "authorization",
                        "cookie",
                        "credential",
                        "privatekey",
                    ]
                    .iter()
                    .any(|k| field.contains(k))
                    {
                        *v = json!("[redacted]");
                    } else {
                        hide(v)
                    }
                }
            }
            Value::Array(a) => a.iter_mut().for_each(hide),
            _ => {}
        }
    }
    hide(&mut masked);
    masked
}

#[test]
fn previews_mask_nested_credentials_and_handles() {
    let input = json!({"safe":"visible","items":[{"x-api-key":"private", "privateKey":"private",
        "session_token":"private", "cookie":"private", "value":"__link_secret_private"}]});
    for view in [preview(input.clone()), review_input(&input)] {
        assert_eq!(view["safe"], "visible");
        assert!(view["items"][0].as_object().unwrap().values().all(|v| {
            v.as_str()
                .is_some_and(|s| s.eq_ignore_ascii_case("[redacted]"))
        }));
    }
}

impl LinkEngine {
    pub fn grant_list(&self, clear: &str) -> Result<Value, String> {
        let db = self.db.lock();
        let now = Utc::now().timestamp_millis();
        db.execute(
            "DELETE FROM remembered WHERE expires>0 AND expires<=?",
            [now],
        )
        .map_err(|e| e.to_string())?;
        if clear == "session" || clear == "all" {
            db.execute(
                "DELETE FROM remembered WHERE expires>0 OR ?1='all'",
                [clear],
            )
            .map_err(|e| e.to_string())?;
        }
        let mut stmt = db
            .prepare("SELECT profile,app,tool,expires FROM remembered ORDER BY app,tool")
            .map_err(|e| e.to_string())?;
        let grants=stmt.query_map([],|r|{
            let expires=r.get::<_,i64>(3)?;
            Ok(json!({"profile":r.get::<_,String>(0)?,"app":r.get::<_,String>(1)?,"tool":r.get::<_,String>(2)?,"expiresAt":expires,"scope":if expires==0{"always"}else{"session"}}))
        }).map_err(|e|e.to_string())?.collect::<rusqlite::Result<Vec<_>>>().map_err(|e|e.to_string())?;
        Ok(json!({"grants":grants}))
    }

    pub(crate) fn remembered(&self, app: &AppRecord, tool: &str) -> bool {
        self.db.lock().query_row("SELECT 1 FROM remembered WHERE profile=? AND app=? AND deployment=? AND tool=? AND (expires=0 OR expires>?)",params![self.scope_id(),app.id,app.active_deployment,tool,Utc::now().timestamp_millis()],|r|r.get::<_,i64>(0)).optional().ok().flatten().is_some()
    }

    pub async fn user_decide(
        &self,
        id: &str,
        answer: ResumeResponse,
        scope: &str,
    ) -> Result<Value, String> {
        if !matches!(scope, "once" | "session" | "always") {
            return Err("Invalid approval scope".into());
        }
        let prior = self
            .pending
            .lock()
            .unwrap()
            .get(id)
            .map(|p| (p.profile.clone(), p.summary.clone()));
        let Some((owner, summary)) = prior else {
            return Ok(json!({"status":"unavailable","reason":"not-found"}));
        };
        if let Some(reviewer) = &self.actor {
            self.revalidate()?;
            if reviewer.role == "service" || !reviewer.policy.allows("admin", "review") {
                return Err("Reviewer permission required".into());
            }
        }
        let mut instance = self.request_owner(&owner)?;
        instance.audit.reviewer = Some(self.actor.as_ref().map_or("local", |a| &a.subject).into());
        let remember =
            scope != "once" && answer.action == "accept" && summary.status == "approval-required";
        let result = instance.mcp_resume(id, answer).await?;
        if remember
            && result["status"] != "unavailable"
            && result["execution"]["ok"] != false
            && result["execution"]["value"]["value"]["error"]["code"] != "policy_denied"
        {
            let app = self
                .db
                .get_app(&summary.app)
                .map_err(|e| e.to_string())?
                .ok_or("Unknown app")?;
            let expires = if scope == "always" {
                0
            } else {
                Utc::now().timestamp_millis()
                    + 1000
                        * std::env::var("LINK_APPROVAL_SESSION_SECONDS")
                            .ok()
                            .and_then(|s| s.parse::<i64>().ok())
                            .unwrap_or(3600)
                            .clamp(1, 86400)
            };
            self.db.lock().execute("INSERT OR REPLACE INTO remembered(profile,app,deployment,tool,expires) VALUES(?,?,?,?,?)",params![owner,app.id,app.active_deployment,summary.tool,expires]).map_err(|e|e.to_string())?;
        }
        Ok(result)
    }

    pub fn diagnostics(&self) -> Result<Value, String> {
        let active = std::env::var("LINK_ACTIVITY").as_deref() != Ok("off");
        let activity = if active {
            self.db.list_tool_calls(60).map_err(|e|e.to_string())?.into_iter().map(|row|json!({"app":row.app_slug,"tool":row.tool,"outcome":row.outcome,"durationMs":row.duration_ms,"at":row.created_at})).collect::<Vec<_>>()
        } else {
            vec![]
        };
        let mut servers = Vec::new();
        for c in self.connections()? {
            let sample = self
                .db
                .lock()
                .query_row(
                    "SELECT success,elapsed,state FROM discoveries WHERE address=?",
                    [&c.address],
                    |r| {
                        Ok((
                            r.get::<_, Option<String>>(0)?,
                            r.get::<_, i64>(1)?,
                            r.get::<_, String>(2)?,
                        ))
                    },
                )
                .optional()
                .map_err(|e| e.to_string())?;
            let (last, elapsed, state) = sample.unwrap_or((None, 0, "not checked".into()));
            let state = if c.reauth
                || c.expires_at
                    .is_some_and(|t| t <= Utc::now().timestamp_millis())
            {
                "Sign in again"
            } else if state != "ready" {
                "Provider unavailable or undiscovered. Refresh tools."
            } else if last
                .as_deref()
                .and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok())
                .is_some_and(|d| Utc::now().timestamp() - d.timestamp() > 86400)
            {
                "Discovery stale. Refresh tools."
            } else {
                "ready"
            };
            servers.push(
                json!({"address":c.address,"lastSuccess":last,"durationMs":elapsed,"state":state}),
            );
        }
        Ok(json!({"status":"ready","activityEnabled":active,"activity":activity,"servers":servers}))
    }
    pub fn desk(&self) -> Result<Value, String> {
        let mut apps = vec![];
        for app in self.db.list_apps().map_err(|e| e.to_string())? {
            if app.kind == "builtin" {
                continue;
            }
            let reqs: Vec<DiscoveredProvider> =
                serde_json::from_str(&app.requirements_json).unwrap_or_default();
            let requirements=reqs.into_iter().map(|r|json!({"name":r.requirement,"scope":r.scope,"provider":r.provider_id,"hosts":r.hosts})).collect::<Vec<_>>();
            let links = self
                .db
                .list_account_links(&app.id)
                .map_err(|e| e.to_string())?;
            let deployments = self
                .db
                .list_deployments(&app.id)
                .map_err(|e| e.to_string())?
                .into_iter()
                .map(|d| json!({"id":d.id,"created":d.created_at,"status":d.status}))
                .collect::<Vec<_>>();
            apps.push(json!({"name":app.name,"slug":app.slug,"active":app.active_deployment,"requirements":requirements,"links":links,"deployments":deployments}));
        }
        let tools = self
            .saved_catalog(&Value::Null, true)?
            .into_iter()
            .flat_map(|mut row| row["tools"].take().as_array().cloned().unwrap_or_default())
            .collect::<Vec<_>>();
        let changes = tools
            .iter()
            .filter(|t| t["changed"] == true)
            .collect::<Vec<_>>();
        Ok(
            json!({"apps":apps,"accounts":self.list_accounts_redacted(None)?,"pending":self.list_pending_approvals(),"grants":self.grant_list("")?["grants"],"health":self.diagnostics()?,"changes":changes,"tools":tools}),
        )
    }
}
