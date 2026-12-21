//! Connection, discovery, on-demand skills and optional client setup.
//! These panels reuse the same backend and input editor as advanced operations.
use super::*;
use views::{Document, count, rows, val};

pub(super) fn account(s: &Value) -> &str {
    if let Some(label) = s["providerAccount"].as_str() {
        return label;
    }
    if connections::paused(s) {
        return "Sign in required";
    }
    match val(s, "accountMode") {
        "individual" => "Your provider account",
        "shared" => "Company account",
        _ => match val(&s["auth"], "state") {
            "local" => "Local app",
            "unavailable" => "No sign-in needed",
            "shared" => "Team connection",
            _ => "Identity unavailable",
        },
    }
}
pub(super) fn state(s: &Value) -> &str {
    if s["reviewState"] == "quarantined" {
        return "Quarantined";
    }
    if connections::paused(s) {
        return match val(&s["auth"], "state") {
            "expired" => "Expired",
            "waiting_for_browser" | "exchanging" => "Signing in",
            _ => "Sign in",
        };
    }
    if rows(s, "tools").iter().any(|t| t["changed"] == true) {
        return "Review changes";
    }
    if rows(s, "tools").iter().all(|t| t["policy"] == "block") {
        return "No tools";
    }
    "Ready"
}
fn command(op: &'static str) -> Action {
    Action::Library(op, Value::Null)
}
fn detail_time(item: &Value) -> String {
    item["timeMs"]
        .as_i64()
        .and_then(chrono::DateTime::from_timestamp_millis)
        .map(|t| t.format("%H:%M UTC").to_string())
        .unwrap_or_default()
}
impl TuiState {
    pub(super) fn observed_doc(&self, d: &mut Document) {
        let recent = rows(&self.library, "seen");
        d.group("Recent client activity");
        if recent.is_empty() {
            d.note("No requests seen. Configured clients can connect whenever they need Link.")
        }
        for entry in recent {
            d.row(
                "",
                val(entry, "name"),
                format!("{} · {}", val(entry, "operation"), val(entry, "transport")),
                detail_time(entry),
                Tone::Muted,
                Action::Library("observed", entry.clone()),
            );
        }
    }
    pub(super) fn panel_doc(&self, d: &mut Document, key: &str) {
        let info = &self.view.info;
        let address = val(info, "address");
        match key {
            "browse" => {
                let alias = val(info, "remote");
                d.title(format!("Personal + {alias}"),"Opening an item selects its workspace. Personal information stays on this computer.");
                if !self.online || self.library["shared"] != false {
                    d.warn("Return to your personal gateway.");
                    return;
                }
                if info["unavailable"] == true {
                    d.warn("Work access unavailable. Check your pairing or press r to reload.");
                } else {
                    d.group(format!(
                        "From {alias} · {}",
                        val(&info["identity"], "profile")
                    ));
                    for item in rows(info, "services") {
                        d.row(
                            "",
                            val(item, "label"),
                            val(item, "account"),
                            val(item, "status"),
                            Tone::Normal,
                            Action::Visit(alias.into(), Page::Service(val(item, "address").into())),
                        );
                    }
                    if rows(info, "services").is_empty() {
                        d.note("No visible work connections.")
                    }
                }
                d.group("Personal");
                for item in &self.services {
                    d.row(
                        "",
                        val(item, "label"),
                        account(item),
                        state(item),
                        Tone::Normal,
                        Action::Open(Page::Service(val(item, "address").into())),
                    );
                }
                if !rows(info, "skills").is_empty() {
                    d.group(format!("Skills from {alias}"));
                    for item in rows(info, "skills") {
                        d.row(
                            "",
                            val(item, "name"),
                            val(item, "description"),
                            "Work",
                            Tone::Normal,
                            Action::Visit(alias.into(), Page::Skill(val(item, "key").into())),
                        );
                    }
                }
                d.group("Personal skills");
                for item in &self.skills {
                    d.row(
                        "",
                        val(item, "name"),
                        val(item, "description"),
                        "Personal",
                        Tone::Normal,
                        Action::Open(Page::Skill(val(item, "key").into())),
                    );
                }
            }
            "save" => {
                let Some(s) = &self.setup.service else {
                    d.missing("Service");
                    return;
                };
                d.title(
                    "Review connection",
                    "Save and test a service in Link. Client setup is optional.",
                );
                let preview = &self.setup.preview;
                d.fact("Service", s.name(self));
                match s {
                    setup::Service::Stdio { command, args, .. } => {
                        d.fact("Program", command);
                        d.fact("Arguments", json!(args).to_string());
                        d.warn("Only save a local program you trust. Discovery starts it on this computer.");
                    }
                    setup::Service::Http { url, .. } => {
                        d.fact("MCP server", url);
                        if preview["needsSignIn"] == true {
                            d.fact("Issuer", val(preview, "issuer"));
                            d.fact("Registration", val(preview, "registration"));
                            if preview["registration"] == "manual" {
                                d.warn("Configure the provider using the private registration file in the CLI.");
                                d.buttons(vec![("Back", Action::Back, true)]);
                                return;
                            }
                            if preview["registration"] == "dynamic" {
                                d.warn("Register & save creates a client at the provider. Sign in separately.")
                            }
                        } else {
                            d.fact(
                                "Discovered",
                                count(preview["toolCount"].as_u64().unwrap_or(0) as usize, "tool"),
                            )
                        }
                    }
                    _ => {}
                }
                d.note("No agent configuration will change when you save the connection.");
                d.buttons(vec![
                    (
                        if preview["registration"] == "dynamic" {
                            "Register & save"
                        } else {
                            "Save connection"
                        },
                        Action::Save,
                        true,
                    ),
                    ("Client setup", Action::Open(Page::Pick), false),
                    ("Back", Action::Back, false),
                ]);
            }
            "saved" | "probe" => {
                let Some(s) = self.service(address) else {
                    d.missing("Service");
                    return;
                };
                let test = key == "probe";
                d.title(
                    if test {
                        "Connection test"
                    } else {
                        "Connection saved"
                    },
                    val(s, "label"),
                );
                d.fact("Account", account(s));
                d.fact(
                    if test { "Discovery" } else { "Status" },
                    if test { "Passed" } else { state(s) },
                );
                if test {
                    d.fact("Run by", "Link’s built-in check");
                    d.fact("External clients", "None required");
                    if info["firstDiscovery"] == true {
                        d.note("Preview only. Refresh tools on the connection to save this list.");
                        d.group("Discovered tools");
                    } else {
                        d.group("Available tools");
                    }
                    for t in rows(info, "tools") {
                        d.fact(val(t, "name"), connections::policy(&t["policy"]))
                    }
                    d.note("No tool was executed. This check does not count as client activity.");
                    d.buttons(vec![
                        ("Done", Action::Go(Tab::Connections), true),
                        (
                            "View connection",
                            Action::Open(Page::Service(address.into())),
                            false,
                        ),
                        (
                            "Client setup",
                            Action::Setup(setup::Service::Existing(address.into())),
                            false,
                        ),
                    ]);
                } else {
                    if info["discoveryFailed"] == true {
                        d.warn(
                            "Discovery failed. Inspect the service and use f to refresh its tools.",
                        )
                    }
                    d.note(
                        "Use your connection here or set up an MCP client whenever you need one.",
                    );
                    let primary = if connections::paused(s) {
                        ("Sign in", Action::Open(Page::SignIn(address.into())), true)
                    } else {
                        (
                            "Test connection",
                            Action::Library("probe", json!(address)),
                            true,
                        )
                    };
                    d.buttons(vec![
                        primary,
                        ("Done", Action::Go(Tab::Connections), false),
                        (
                            "Client setup",
                            Action::Setup(setup::Service::Existing(address.into())),
                            false,
                        ),
                    ]);
                }
            }
            "manual" => {
                let manual = &self.library_view()["manual"];
                d.title(
                    "Any MCP client",
                    "Use one Link entry in a compatible client.",
                );
                if manual["available"] == true {
                    d.quote("stdio",serde_json::to_string_pretty(&json!({"mcpServers":{"link":{"command":"mlink","args":manual["args"]}}})).unwrap_or_default());
                }
                d.fact(
                    "Streamable HTTP",
                    manual["url"]
                        .as_str()
                        .unwrap_or("Start the gateway for HTTP access."),
                );
                d.note("Store a scoped credential in the client’s secure settings. Never put it in a URL. A paired connection uses only the named gateway.");
                d.buttons(vec![
                    ("Back", Action::Back, true),
                    ("Setup guides", command("guides"), false),
                ]);
            }
            "guides" => {
                d.title(
                    "Setup guides",
                    "Use any MCP client. These optional shortcuts preview local changes first.",
                );
                for client in &self.clients {
                    let id = val(client, "client");
                    d.row(
                        "",
                        setup::label(id),
                        "",
                        if client["current"] == true {
                            "Configured"
                        } else {
                            "Setup"
                        },
                        Tone::Normal,
                        Action::Library("guide", json!(id)),
                    );
                }
                if self.clients.is_empty() {
                    d.note("Check your local client configuration or use manual setup.")
                }
            }
            "guide" => {
                let id = info.as_str().unwrap_or("");
                d.title(
                    format!("Set up {}", setup::label(id)),
                    "Choose an existing service to preview its profile and client entry.",
                );
                for s in &self.services {
                    d.row(
                        "",
                        val(s, "label"),
                        account(s),
                        "Preview",
                        Tone::Normal,
                        Action::Library("plan", json!({"client":id,"address":s["address"]})),
                    );
                }
                if self.services.is_empty() {
                    d.note("Add your first connection before using the guided installer.")
                }
                d.row(
                    "",
                    "Any MCP client",
                    "Manual stdio or HTTP setup",
                    "",
                    Tone::Muted,
                    command("manual"),
                );
            }
            "observed" => {
                d.title(
                    val(info, "name"),
                    if info["reported"] == true {
                        "Self-reported · display only"
                    } else {
                        "No client name reported"
                    },
                );
                d.fact("Request", val(info, "operation"));
                d.fact("Transport", val(info, "transport"));
                d.fact("When", detail_time(info));
                for (key, label) in [
                    ("version", "Version"),
                    ("subject", "Signed in as"),
                    ("profile", "Profile"),
                    ("device", "Device"),
                ] {
                    if let Some(v) = info[key].as_str() {
                        d.fact(label, v)
                    }
                }
                d.note("The name and icon do not grant access. Authenticated credentials and profile rules apply.");
            }
            "new-skill" | "pair" | "icon" => {
                let field = val(info, "field");
                let title = match key {
                    "pair" => "Add work access",
                    "icon" => "Change icon",
                    _ => "New skill",
                };
                d.title(title,match key{"pair"=>"Pair this computer with a trusted HTTPS gateway. Personal connections stay private.","icon"=>"Choose a bundled icon. Type auto to restore recognition.",_=>"Instructions are available on demand, independently of client setup."});
                if let Some(v) = info["name"].as_str() {
                    d.fact("Name", v)
                }
                if let Some(v) = info["url"].as_str() {
                    d.fact("Gateway", v)
                }
                let label = match field {
                    "name" if key == "pair" => "Pairing name",
                    "name" => "Short name",
                    "url" => "Gateway HTTPS origin",
                    "device" => "Device name",
                    "caFile" => "CA certificate file",
                    "invite" => "Single-use invitation",
                    "description" => "Description",
                    "text" => "Instructions",
                    _ => "Icon name",
                };
                if field == "url" {
                    d.note(if info["customCA"] == true {
                        "Custom CA selected · Ctrl+T to use system trust only."
                    } else {
                        "System trust · Ctrl+T to add a private CA for this pairing."
                    });
                } else if field == "caFile" {
                    d.note("Enter the absolute path to the public PEM certificate from your operator. Trust applies only to this gateway.");
                }
                if field == "invite" {
                    d.warn(
                        "Check the gateway before entering the invitation. Enter accepts it once.",
                    );
                    d.field(
                        label,
                        &GraphemeInput::new("•".repeat(self.view.query.text.chars().count())),
                    );
                } else {
                    d.field(label, &self.view.query)
                }
                if key == "icon" {
                    let mut matching = crate::library::marks::names()
                        .as_object()
                        .unwrap()
                        .values()
                        .filter_map(Value::as_str)
                        .filter(|v| views::contains(v, &self.view.query.text));
                    d.note(matching.by_ref().take(20).collect::<Vec<_>>().join(" · "));
                }
                d.buttons(vec![(
                    if field == "invite" {
                        "Accept invitation"
                    } else if key == "icon" {
                        "Save icon"
                    } else {
                        "Continue"
                    },
                    Action::Next,
                    true,
                )]);
            }
            "share" => {
                d.title(
                    "Choose a workspace",
                    "Your original stays private. Only the instructions can be copied.",
                );
                for (name, profile) in &self.workspaces {
                    d.row(
                        "",
                        name,
                        profile,
                        "",
                        Tone::Normal,
                        Action::Library("share-target", json!(name)),
                    );
                }
            }
            "share-target" => {
                d.title("Choose a team", val(info, "remote"));
                d.fact("Submitting as", val(info, "subject"));
                for group in rows(info, "groups").iter().filter_map(Value::as_str) {
                    d.row(
                        "",
                        group,
                        "Team members with an eligible profile",
                        "",
                        Tone::Normal,
                        Action::Library("share-confirm", json!(group)),
                    );
                }
            }
            "share-confirm" => {
                d.title("Review copy", val(info, "key"));
                d.fact("Workspace", val(info, "remote"));
                d.fact("Team", val(info, "team"));
                d.fact("Submitting as", val(info, "subject"));
                d.quote("SKILL.md", val(info, "content"));
                d.note("Check this text for private information. Only SKILL.md goes to the workspace owner for review. Attachments stay here.");
                d.buttons(vec![
                    ("Back", Action::Back, false),
                    ("Submit for review", command("send-copy"), true),
                ]);
            }
            "skill-confirm" => {
                d.title("Review skill", val(info, "name"));
                d.quote(val(info, "description"), val(info, "text"));
                d.note("Skills provide instructions. They never grant tool permissions.");
                d.buttons(vec![
                    (
                        if self.library["shared"] == true {
                            "Submit for review"
                        } else {
                            "Save skill"
                        },
                        command("commit-skill"),
                        true,
                    ),
                    ("Back", Action::Back, false),
                ]);
            }
            "skill-saved" => {
                if info["pending"] == true {
                    d.title(
                        "Awaiting independent review",
                        "The team skill stays unpublished until another person approves.",
                    )
                } else {
                    d.title(
                        "Skill saved",
                        "Available on demand · No client setup required.",
                    )
                }
                d.buttons(vec![("Done", Action::Go(Tab::Skills), true)]);
            }
            "admin" => {
                d.title("Team administration","Manage membership, shared services, permissions and review in the web console.");
                d.fact(
                    "Gateway",
                    self.library["console"]
                        .as_str()
                        .unwrap_or("Console not enabled. See docs/console.md."),
                );
                d.note("Use a private one-time sign-in code from mlink browser-login on the operator computer.");
            }
            _ => d.missing("Selection"),
        }
    }
    pub(super) async fn save_only(&mut self, config: &Config, engine: &Backend) -> Result<()> {
        let s = self.setup.service.clone().ok_or("Choose a service.")?;
        let saved = self.save_service(engine, &s, &self.setup.preview).await?;
        self.setup = setup::Wizard::default();
        self.home(Tab::Connections);
        self.sync(engine, config).await;
        self.note("Connection saved", s.slug());
        self.open(Page::Panel("saved"));
        self.view.info = saved;
        Ok(())
    }
    pub(super) async fn library_action(
        &mut self,
        engine: &Backend,
        config: &Config,
        op: &'static str,
        mut info: Value,
    ) -> Result<()> {
        match op {
            "browse" => {
                if self.paired() || self.detached || self.library["shared"] != false {
                    return Err("Select your personal workspace.".into());
                }
                let alias = info.as_str().ok_or("Choose a workspace.")?;
                info = native::paired_index(config, alias).await?;
                self.sync(engine, config).await;
                if !self.online || self.library["shared"] != false {
                    return Err("Personal workspace changed.".into());
                }
            }
            "plan" => {
                let id = val(&info, "client");
                self.choose(
                    engine,
                    setup::Service::Existing(val(&info, "address").into()),
                )
                .await?;
                if self.view.page == Page::Pick {
                    self.prepare(config, id.into()).await?;
                }
                return Ok(());
            }
            "probe" => {
                let id = info.as_str().ok_or("Choose a service.")?;
                let s = self.service(id).ok_or("Service unavailable")?;
                info = engine
                    .library(&json!({"action":"probe","address":id,"generation":s["generation"]}))
                    .await?;
                self.note("Connection tested", val(&info, "address"));
            }
            "new-skill" | "pair" | "icon" => {
                if op == "new-skill" && self.library["publish"] != true {
                    return Err("Publish access required.".into());
                }
                if op != "new-skill" && (self.paired() || self.detached) {
                    return Err("Choose your local workspace first.".into());
                }
                self.open(Page::Entry(op));
                self.view.info = json!({"field":if op=="icon"{"icon"}else{"name"},"address":info});
                if op == "icon" {
                    let selected = self
                        .service(info.as_str().unwrap_or_default())
                        .ok_or("Select the connection again.")?;
                    self.view.info["expected"] =
                        json!({"generation":selected["generation"],"icon":selected["icon"]});
                }
                return Ok(());
            }
            "share-target" => {
                let mut data = self.view.info.clone();
                data["remote"] = info;
                let destination = native::share(config, engine, &data, false).await?;
                for key in ["workspace", "groups", "subject", "pairing"] {
                    data[key] = destination[key].clone();
                }
                info = data;
            }
            "share-confirm" => {
                let mut data = self.view.info.clone();
                data["team"] = info;
                info = data;
            }
            "send-copy" => {
                let saved = native::share(config, engine, &self.view.info, true).await?;
                self.home(Tab::Skills);
                self.open(Page::Panel("skill-saved"));
                self.view.info = saved;
                return Ok(());
            }
            "commit-skill" => {
                let v = &self.view.info;
                info=engine.library(&json!({"action":"write-skill","name":v["name"],"description":v["description"],"text":v["text"]})).await?;
                self.home(Tab::Skills);
                self.sync(engine, config).await;
                self.open(Page::Panel("skill-saved"));
                self.view.info = info;
                return Ok(());
            }
            _ => {}
        }
        self.open(Page::Panel(op));
        self.view.info = info;
        Ok(())
    }
    pub(super) async fn next_field(&mut self, config: &Config, engine: &Backend) -> Result<()> {
        let Page::Entry(key) = self.view.page else {
            return Ok(());
        };
        let field = val(&self.view.info, "field").to_string();
        let value = self.view.query.text.trim().to_owned();
        if value.is_empty() {
            return Err("Enter a value to continue.".into());
        }
        let next = match field.as_str() {
            "name" | "device" if !crate::ids::validate_slug(&value) => {
                return Err("Use a short lowercase identifier.".into());
            }
            "name" if key == "pair" => "url",
            "name" => "description",
            "url" if self.view.info["customCA"] == true => "caFile",
            "url" | "caFile" => "device",
            "device" => "invite",
            "invite" => {
                let mut body = self.view.info.clone();
                body["invite"] = json!(value);
                self.view.query.clear();
                crate::cli::remotes::pair(config, &body).await?;
                self.workspaces = crate::cli::remotes::choices(config)?;
                self.home(Tab::Connections);
                self.open(Page::Workspaces);
                self.status_msg = "Work access added · Personal connections unchanged".into();
                return Ok(());
            }
            "icon" => {
                let wanted = value.to_ascii_lowercase().replace([' ', '-', '_'], "");
                if !crate::library::marks::allowed(&wanted) {
                    return Err("Choose a known icon name, generic or auto.".into());
                }
                engine
                    .library(
                        &json!({"action":"icon","address":self.view.info["address"],"icon":wanted,"expected":self.view.info["expected"]}),
                    )
                    .await?;
                self.back();
                self.sync(engine, config).await;
                self.status_msg = "Icon updated".into();
                return Ok(());
            }
            "description" => "text",
            "text" => {
                let mut body = self.view.info.clone();
                body["text"] = json!(value);
                self.open(Page::Panel("skill-confirm"));
                self.view.info = body;
                return Ok(());
            }
            _ => return Err("Unknown input".into()),
        };
        self.view.info[field] = json!(value);
        self.view.info["field"] = json!(next);
        self.view.query.clear();
        Ok(())
    }
}
