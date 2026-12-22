//! The signed desktop calls the matching CLI over a private pipe. A request
//! selects a named pairing or the live, registered local service explicitly.
//! No bearer, arbitrary HTTP route or command interpreted by a shell crosses
//! this interface.
use super::*;
use crate::cli::{daemon, remotes};
use views::{rows, val};

fn field<'a>(v: &'a Value, key: &str) -> Result<&'a str> {
    v[key]
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or_else(|| format!("Missing {key}"))
}
fn digest(value: &Value) -> String {
    crate::ids::sha256_hex(value.to_string().as_bytes())
}
fn workspaces(config: &Config) -> Result<Value> {
    Ok(json!(
        remotes::choices(config)?
            .into_iter()
            .map(|(name, profile)| json!({"name":name,"profile":profile}))
            .collect::<Vec<_>>()
    ))
}
fn service(body: &Value) -> Result<setup::Service> {
    if let Some(id) = body["address"].as_str() {
        return Ok(setup::Service::Existing(id.into()));
    }
    let slug = field(body, "slug")?;
    if !crate::ids::validate_slug(slug) {
        return Err("Use a short lowercase service name.".into());
    }
    if let Some((name, _, url)) = setup::PROVIDERS
        .iter()
        .find(|(n, _, _)| body["preset"] == *n)
    {
        return Ok(setup::Service::Http {
            slug: slug.into(),
            name: (*name).into(),
            url: (*url).into(),
        });
    }
    setup::custom(slug, field(body, "endpoint")?)
}

impl TuiState {
    fn desktop_home(&self, config: &Config) -> Result<Value> {
        let agents=self.clients.iter().map(|client|{
            let id=val(client,"client");
            let active=self.connected().any(|c|c["client"]==id);
            let profile=self.owned_profile(id);
            let services=self.services.iter().filter(|s|active&&self.has_service(client,s))
                .map(|s|&s["address"]).collect::<Vec<_>>();
            json!({"id":id,"label":setup::label(id),"active":active,
                "managed":client["managed"]==true,"detected":client["detected"]==true,"conflict":client["connected"]==true&&!active,
                "services":services,"readOnly":profile.map(|p|&p["readOnly"]),"revision":profile.map(digest)})
        }).collect::<Vec<_>>();
        let skills=self.skills.iter().map(|s|{
            let mut item=s.clone();
            item["agents"]=json!(self.eligible(s).map(|(id,p)|json!({"id":id,"enabled":rows(p,"allowSkills").iter().any(|k|k==&s["key"]||k=="*")})).collect::<Vec<_>>());
            item
        }).collect::<Vec<_>>();
        let pending = self
            .approvals
            .iter()
            .map(|p| {
                let mut item = json!(p);
                item["input"] = review::redacted(&p.input);
                item["schema"] = review::redacted(&p.schema);
                item["context"] = self
                    .requesters
                    .get(&p.request_id)
                    .cloned()
                    .unwrap_or_default();
                item["title"] = json!(self.request_title(p));
                item["summary"] = json!(self.request_summary(p));
                item["service"] = json!(self.app_name(&p.app));
                item
            })
            .collect::<Vec<_>>();
        let endpoint = if self.paired() {
            format!("{}/mcp/{}", self.origin, self.profile)
        } else {
            format!("{}/mcp", self.origin)
        };
        let presets = if !self.paired() {
            setup::PROVIDERS
                .iter()
                .map(|(title, detail, _)| json!({"name":title,"description":detail}))
                .collect::<Vec<_>>()
        } else {
            vec![]
        };
        Ok(
            json!({"workspace":self.workspace(),"paired":self.paired(),"identity":self.identity,
            "workspaces":workspaces(config)?,"endpoint":endpoint,"technical":self.technical,
            "library":self.library_view(),"user":self.name,"services":self.services,"skills":skills,"agents":agents,
            "pending":pending,"activity":self.activity,"memory":self.rss_kb,
            "skillsError":self.skills_error,"agentError":self.client_error,"presets":presets,
            "version":env!("CARGO_PKG_VERSION")}),
        )
    }
}

async fn verify_remote(remote: &remotes::Resolved) -> Result<()> {
    let me = crate::cli::skills::response(
        remote
            .client
            .get(format!("{}/v1/me", remote.url))
            .timeout(Duration::from_secs(6)),
    )
    .await?;
    if me["workspace"] != remote.workspace
        || me["deviceId"] != remote.device_id
        || me["profile"] != remote.profile
    {
        return Err("Device identity changed. Pair again.".into());
    }
    Ok(())
}

/// Only local front ends can read a private skill. The preflight sends no
/// source data. Confirming pins the pairing as well as the reviewed revision.
pub(super) async fn share(
    config: &Config,
    source: &Backend,
    body: &Value,
    submit: bool,
) -> Result<Value> {
    if config.remote.is_some() {
        return Err("Select a personal skill on this computer.".into());
    }
    let alias = field(body, "remote")?;
    let remote = remotes::resolve(config, Some(alias))?.ok_or("Choose a paired workspace.")?;
    let pairing = digest(&json!([
        remote.url,
        remote.workspace,
        remote.device_id,
        remote.profile
    ]));
    if submit && (body["pairing"] != pairing || body["workspace"] != remote.workspace) {
        return Err("The destination changed. Choose a workspace again.".into());
    }
    verify_remote(&remote).await?;
    let target = Backend::Remote {
        base: format!("{}/client", remote.url),
        client: remote.client,
    };
    let mut destination = target.library(&json!({"action":"share-target"})).await?;
    if destination["workspace"] != remote.workspace || rows(&destination, "groups").is_empty() {
        return Err("Choose a workspace where you belong to a team and can publish.".into());
    }
    destination["pairing"] = json!(pairing);
    if !submit {
        return Ok(destination);
    }
    let team = field(body, "team")?;
    if !rows(&destination, "groups").iter().any(|g| g == team) {
        return Err("Team access changed. Select a team again.".into());
    }
    let key = field(body, "key")?;
    let name = key
        .strip_prefix("standalone/")
        .filter(|s| crate::skill_registry::name_ok(s))
        .ok_or("Only personal standalone skills can be copied.")?;
    let revision = field(body, "revision")?;
    let from = source
        .library(&json!({"action":"personal-instructions","name":name,"revision":revision}))
        .await?;
    if from["key"] != key || from["revision"] != revision {
        return Err("The original changed. Review it again.".into());
    }
    target.library(&json!({"action":"share-instructions","name":name,"text":field(&from,"content")?,"team":team})).await
}

/// Selected explicitly on the computer. Only catalog metadata crosses
/// this boundary. The paired gateway never receives a personal search or ID.
pub(super) async fn paired_index(config: &Config, alias: &str) -> Result<Value> {
    if config.remote.is_some() {
        return Err("Open this view from this computer.".into());
    }
    let remote = remotes::resolve(config, Some(alias))?.ok_or("Choose a work gateway.")?;
    let backend = Backend::Remote {
        base: format!("{}/client", remote.url),
        client: remote.client,
    };
    let (snap, skills) = tokio::try_join!(backend.snapshot(), backend.catalog())?;
    let identity = &snap.identity;
    if identity["workspace"] != remote.workspace
        || identity["deviceId"] != remote.device_id
        || identity["profile"] != remote.profile
    {
        return Err("The paired workspace changed. Pair again.".into());
    }
    let services = snap
        .servers
        .iter()
        .map(|s| {
            json!({"label":s["label"],"address":s["address"],"brand":s["brand"],
        "account":library::account(s),"status":library::state(s),
        "count":rows(s,"tools").iter().filter(|t|t["policy"]!="block").count()})
        })
        .collect::<Vec<_>>();
    let skills = skills
        .iter()
        .map(|s| json!({"name":s["name"],"key":s["key"],"description":s["description"]}))
        .collect::<Vec<_>>();
    Ok(json!({"remote":alias,"identity":identity,"skills":skills,"services":services}))
}

pub(crate) async fn request(config: &Config, v: Value) -> Result<Value> {
    let op = field(&v, "operation")?;
    let body = &v["body"];
    if op == "pair" && config.remote.is_none() {
        return remotes::pair(config, body).await;
    }
    if op == "workspaces" {
        return workspaces(config);
    }
    let url = if let Some(remote) = &config.remote {
        verify_remote(remote).await?;
        remote.url.clone()
    } else {
        let rec = daemon::read_service_record(config)
            .ok_or("Start the gateway with mlink service start.")?;
        if rec.url != format!("http://127.0.0.1:{}", rec.port)
            || daemon::probe_record(&rec).await.is_none()
        {
            return Err("Local gateway is offline. Check mlink service status.".into());
        }
        rec.url
    };
    let engine = Backend::remote(config, url).await?;
    let Backend::Remote { base, client } = &engine else {
        unreachable!()
    };
    let local = config.remote.is_none();
    match op {
        "browse" if local => return paired_index(config, field(body, "remote")?).await,
        "share-target" | "share" if local => {
            return share(config, &engine, body, op == "share").await;
        }
        "library" => return engine.library(body).await,
        "describe" => return engine.describe(field(body, "path")?.into()).await,
        "skills" => {
            return engine
                .skills(json!({"key":field(body,"key")?,"revision":field(body,"revision")?}))
                .await;
        }
        "execute" => return engine.mcp_execute(field(body, "code")?.to_string()).await,
        "call" => {
            return backend::send(
                client
                    .post(format!("{base}/v1/tools/call"))
                    .json(&json!({"calls":body["calls"]})),
            )
            .await;
        }
        "desk" if local => return backend::send(client.get(format!("{base}/v1/desk"))).await,
        "access" if local => {
            if body.get("expected").is_none() {
                return Err("Reload this policy first.".into());
            }
            return engine.manage("access", body.clone()).await;
        }
        "grants" if local && matches!(val(body, "clear"), "all" | "session") => {
            return backend::send(
                client
                    .post(format!("{base}/v1/approvals/grants"))
                    .json(body),
            )
            .await;
        }
        "rollback" if local => {
            let slug = field(body, "slug")?;
            if !crate::ids::validate_slug(slug) {
                return Err("Select an app.".into());
            }
            return backend::send(
                client
                    .post(format!("{base}/v1/apps/{slug}/rollback"))
                    .json(&json!({"deployment":field(body,"deployment")?})),
            )
            .await;
        }
        "link" | "unlink" if local => {
            return backend::send(client.post(format!("{base}/v1/accounts/{op}")).json(body)).await;
        }
        "refresh" if local => {
            return engine
                .manage("refresh", json!({"address":field(body,"address")?}))
                .await;
        }
        "auth" => {
            let address = field(body, "address")?;
            let mode = field(body, "mode")?;
            let res = match mode {
                "cancel" => {
                    engine
                        .manage("auth/cancel", json!({"address":address}))
                        .await?
                }
                "auto" | "browser" => {
                    engine
                        .manage("auth/refresh", json!({"address":address,"mode":mode}))
                        .await?
                }
                _ => return Err("Unknown sign-in operation".into()),
            };
            return Ok(json!({"state":res["state"],"pending":res["pendingUntil"].is_string()}));
        }
        "appearance" => {
            let s = TuiState::for_target(config, &engine);
            let data = if body["technical"] == true {
                b"on".as_slice()
            } else {
                b"off".as_slice()
            };
            crate::cli::clients::private_write(&s.preference_path(config), data)?;
            return Ok(json!({"saved":true}));
        }
        _ => {}
    }
    let mut s = TuiState::for_target(config, &engine);
    s.sync(&engine, config).await;
    if !s.online {
        return Err(s.status_msg);
    }
    match op {
        "home" => {
            let mut view = s.desktop_home(config)?;
            // Periodic reads must not churn thousands of rows because the
            // allocator reported a different byte count.
            let memory = view["memory"].take();
            let revision = digest(&view);
            if body["ifCurrent"] == revision {
                return Ok(json!({"unchanged":true,"memory":memory}));
            }
            view["revision"] = json!(revision);
            view["memory"] = memory;
            Ok(view)
        }
        "decide" if local => {
            let id = field(body, "requestId")?;
            let Some(p) = s.request(id) else {
                return Ok(json!({"status":"unavailable"}));
            };
            let mut response: ResumeResponse =
                serde_json::from_value(body.clone()).map_err(|_| "Invalid response")?;
            if p.status == "input-required" && response.action == "accept" {
                response.content = Some(crate::schema::validate_and_apply_defaults(
                    &p.schema,
                    response.content.as_ref().unwrap_or(&json!({})),
                )?);
            }
            let result = engine
                .decide(id, response, body["scope"].as_str().unwrap_or("once"))
                .await?;
            Ok(json!({"status":result["status"],"failed":result["execution"]["ok"]==false}))
        }
        "discover" => {
            s.choose(&engine, service(body)?).await?;
            if matches!(s.view.page, Page::SignIn(_)) {
                return Err("Sign in to this service before pairing.".into());
            }
            Ok(s.setup.preview)
        }
        "save" if local => {
            let target = service(body)?;
            let preview = &body["preview"];
            if preview["registration"] == "dynamic" && body["register"] != true {
                return Err("Confirm provider registration first.".into());
            }
            s.save_service(&engine, &target, preview).await
        }
        "plan" | "connect" => {
            let target = service(body)?;
            if !local && !matches!(target, setup::Service::Existing(_)) {
                return Err("Workspace operator required.".into());
            }
            if let setup::Service::Http { .. } = &target
                && !body["preview"]["reviewDigest"].is_string()
            {
                return Err("Review the current provider before connecting.".into());
            }
            s.setup.service = Some(target);
            s.setup.preview = body["preview"].clone();
            s.prepare(config, field(body, "agent")?.into()).await?;
            let prior = s
                .setup
                .agent_profile
                .as_ref()
                .filter(|p| p["id"].is_string());
            let plan = json!({"file":s.view.info["file"],"revision":prior.map(digest),"readOnly":prior.is_none_or(|p|p["readOnly"]==true)});
            if op == "plan" {
                return Ok(plan);
            }
            if body["plan"] != plan {
                return Err("The client or profile changed. Preview again.".into());
            }
            s.connect(config, &engine).await?;
            if let Page::SignIn(address) = &s.view.page {
                return Ok(json!({"needsSignIn":true,"address":address}));
            }
            Ok(json!({"verified":true,"address":s.setup.address,"path":s.setup.path}))
        }
        "agent" => {
            let agent = field(body, "agent")?.to_string();
            let action = field(body, "action")?;
            let decision = if action == "disconnect" {
                Decision::Disconnect(agent)
            } else {
                let profile = s
                    .owned_profile(&agent)
                    .ok_or("This profile is managed outside Link.")?;
                if body["revision"] != digest(profile) {
                    return Err("Agent access changed. Reload before editing.".into());
                }
                let grant = match action {
                    "service" if s.service(val(body, "key")).is_some() => {
                        Grant::Service(field(body, "key")?.into())
                    }
                    "skill"
                        if s.skills.iter().any(|v| {
                            v["key"] == body["key"] && s.eligible(v).any(|(id, _)| id == agent)
                        }) =>
                    {
                        Grant::Skill(field(body, "key")?.into())
                    }
                    "writes" => Grant::Writes,
                    _ => return Err("Access unavailable.".into()),
                };
                Decision::Access {
                    agent,
                    grant,
                    add: body["add"].as_bool().ok_or("Missing grant direction")?,
                    expected: profile.clone(),
                }
            };
            s.open(Page::Confirm(decision));
            s.apply(&engine, config).await?;
            Ok(json!({"saved":true}))
        }
        _ => Err("This action is unavailable in the selected workspace.".into()),
    }
}
