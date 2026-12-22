//! Guided connections use the existing installer, including its collision
//! detection, private backups, bridge probes and rollback.
use super::*;
use crate::cli::clients::terminal_plan;
use views::{Part, rows, val};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Service {
    Existing(String),
    Http {
        slug: String,
        name: String,
        url: String,
    },
    Stdio {
        slug: String,
        command: String,
        args: Vec<String>,
    },
}
impl Service {
    pub fn slug(&self) -> &str {
        match self {
            Self::Existing(address) => crate::ids::tool_target(address),
            Self::Http { slug, .. } | Self::Stdio { slug, .. } => slug,
        }
    }
    pub(super) fn name<'a>(&'a self, s: &'a TuiState) -> &'a str {
        match self {
            Self::Existing(id) => s.service(id).map_or(self.slug(), |v| val(v, "label")),
            Self::Http { name, .. } => name,
            Self::Stdio { slug, .. } => slug,
        }
    }
}
#[derive(Default)]
pub(super) struct Wizard {
    pub service: Option<Service>,
    pub slug: String,
    pub agent: String,
    pub preview: Value,
    pub address: String,
    pub path: String,
    pub agent_profile: Option<Value>,
    pub resume: bool,
}
pub(super) use crate::gateway::discovery::PROVIDERS;

pub(super) fn label(id: &str) -> &str {
    match id {
        "codex" => "Codex",
        "cursor" => "Cursor",
        "claude-code" => "Claude Code",
        "claude-desktop" => "Claude Desktop",
        "vscode" => "VS Code",
        "windsurf" => "Windsurf",
        "zed" => "Zed",
        "antigravity" => "Antigravity",
        "gemini" => "Gemini CLI",
        "opencode" => "OpenCode",
        _ => id,
    }
}
fn listed(p: &Value, field: &str, target: &str) -> bool {
    rows(p, field).iter().any(|m| m == target || m == "*")
}
fn includes(p: &Value, service: &Value) -> bool {
    listed(p, "allow", val(service, "integration"))
        || listed(p, "allow", crate::ids::tool_target(val(service, "address")))
}
pub(super) fn custom(slug: &str, entry: &str) -> Result<Service> {
    if entry.starts_with('[') || entry.starts_with('/') || std::path::Path::new(entry).is_absolute()
    {
        let mut args = if entry.starts_with('[') {
            serde_json::from_str::<Vec<String>>(entry)
                .map_err(|_| "Provide a JSON array of program and arguments.")?
        } else {
            vec![entry.to_owned()]
        };
        if args
            .first()
            .is_none_or(|v| !std::path::Path::new(v).is_absolute())
        {
            return Err("Choose an absolute program path.".into());
        }
        let command = args.remove(0);
        return Ok(Service::Stdio {
            slug: slug.into(),
            command,
            args,
        });
    }
    let url = url::Url::parse(entry)
        .map_err(|_| "Enter a complete HTTPS URL or an absolute program path.")?;
    if !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
        || !(url.scheme() == "https"
            || (url.scheme() == "http"
                && matches!(url.host_str(), Some("127.0.0.1" | "localhost" | "[::1]"))))
    {
        return Err(
            "Use HTTPS without credentials, query or fragment. Local HTTP is for loopback only."
                .into(),
        );
    }
    Ok(Service::Http {
        slug: slug.into(),
        name: slug.into(),
        url: url.to_string(),
    })
}
impl TuiState {
    pub(super) fn apply_agents(&mut self, data: Result<Agents>) {
        match data {
            Ok(agents) => {
                self.clients = agents.clients;
                self.profiles = agents.profiles;
                self.client_error = None;
            }
            Err(e) => {
                self.clients.clear();
                self.profiles.clear();
                self.client_error = Some(e);
            }
        }
    }
    pub(super) async fn load_agents(&mut self, config: &Config, engine: &Backend) {
        self.apply_agents(Agents::read(config, engine, self.detached).await);
    }
    pub(super) fn connected(&self) -> impl Iterator<Item = &Value> {
        self.clients.iter().filter(move |v| {
            v["current"] == true && v["target"] == self.paired.as_deref().unwrap_or("local")
        })
    }
    pub(super) fn owned_profile(&self, id: &str) -> Option<&Value> {
        let client = self.connected().find(|c| c["client"] == id)?;
        let key = client["managedProfileId"].as_str()?;
        self.profiles
            .iter()
            .find(|p| p["id"] == key && p["slug"] == client["profile"])
    }
    pub(super) fn has_service(&self, client: &Value, s: &Value) -> bool {
        if self.paired() {
            return client["profile"] == self.profile;
        }
        let Some(profile) = client["profile"].as_str() else {
            return true;
        };
        self.profiles
            .iter()
            .any(|p| p["slug"] == profile && includes(p, s))
    }
    pub(super) fn service_agents(&self, s: &Value) -> String {
        self.connected()
            .filter(|a| self.has_service(a, s))
            .map(|a| label(val(a, "client")))
            .collect::<Vec<_>>()
            .join(", ")
    }

    pub(super) fn setup_doc(&self, d: &mut Document) {
        let w = &self.setup;
        let name = w.service.as_ref().map_or("", |service| service.name(self));
        let agent = label(&w.agent);
        if let Some(msg) = &self.client_error {
            d.warn(msg);
        }
        match &self.view.page {
            Page::Setup => {
                d.title(
                    "Choose a service",
                    "Save a service first. You can set up a client at any time.",
                );
                if !self.services.is_empty() {
                    d.group("Client setup for an existing connection");
                }
                for s in &self.services {
                    d.row(
                        "",
                        val(s, "label"),
                        "",
                        connections::status(s),
                        Tone::Normal,
                        Action::Setup(Service::Existing(val(s, "address").into())),
                    );
                }
                if !self.paired() {
                    d.group("Add a connection");
                    for (name, _, url) in PROVIDERS {
                        let slug = name.to_lowercase();
                        if !self.services.iter().any(|s| s["integration"] == slug) {
                            d.row(
                                "",
                                name,
                                "",
                                url,
                                Tone::Normal,
                                Action::Setup(Service::Http {
                                    slug,
                                    name: name.into(),
                                    url: url.into(),
                                }),
                            );
                        }
                    }
                    d.row(
                        "+",
                        "Custom server",
                        "Use an MCP address or a local command.",
                        "Advanced",
                        Tone::Normal,
                        Action::Open(Page::Custom),
                    );
                    d.note("Selecting an address checks its catalog. Some services require an OAuth registration.");
                } else {
                    d.note("Only services granted by this workspace can be connected.");
                }
            }
            Page::Custom => {
                d.crumb("Connections", "Add");
                d.title(
                    "Custom server",
                    "Use an HTTPS MCP address or a trusted local program.",
                );
                if w.slug.is_empty() {
                    d.field("Service name", &self.view.query);
                    d.note("Choose a short name with lowercase letters, numbers or hyphens.");
                } else {
                    d.fact("Service", &w.slug);
                    d.field("MCP address or absolute program path", &self.view.query);
                    d.note("For arguments, enter a JSON array starting with the absolute executable path. Never put credentials here.");
                }
                d.buttons(vec![("Continue", Action::CustomNext, true)]);
            }
            Page::Pick => {
                d.parts.push(Part::Progress(1));
                d.title(
                    format!("Which client should use {name}?"),
                    "Optional setup · review the local file before connecting.",
                );
                d.group("Step 2 of 3");
                for c in &self.clients {
                    let id = val(c, "client");
                    let status = if c["invalid"] == true {
                        "Check config"
                    } else if c["connected"] == true {
                        if c["current"] != true {
                            "Unmanaged"
                        } else if c["target"] != self.paired.as_deref().unwrap_or("local") {
                            "Another workspace"
                        } else {
                            "Already paired"
                        }
                    } else if c["detected"] == true {
                        "Detected"
                    } else {
                        ""
                    };
                    d.row(
                        "",
                        label(id),
                        format!("Use {name} in {}.", label(id)),
                        status,
                        Tone::Muted,
                        Action::Agent(id.into()),
                    );
                }
                d.note("Link will preview the connection before saving it.");
            }
            Page::Test => {
                d.parts.push(Part::Progress(2));
                d.title(
                    "Try a read-only request",
                    format!("Check what {agent} can see before adding this connection."),
                );
                d.group("Step 3 of 3");
                let Some(service) = &w.service else {
                    d.missing("Service");
                    return;
                };
                let dest = match service {
                    Service::Existing(id) => id.clone(),
                    Service::Http { url, .. } => url.clone(),
                    Service::Stdio { command, args, .. } => {
                        format!("Run {command} with arguments {args:?}")
                    }
                };
                d.quote(format!("{agent} → Link → {name}"), dest);
                if w.preview["needsSignIn"] == true {
                    d.fact("Sign in with", val(&w.preview, "issuer"));
                    d.fact("Registration", val(&w.preview, "registration"));
                    if w.preview["registration"] == "manual" {
                        d.warn("This provider requires a registered OAuth client. Use mlink connection add with --registration-file, then return here.");
                        d.buttons(vec![("Go back", Action::Back, true)]);
                        return;
                    }
                    d.warn("Save this provider for browser sign-in. Agent setup continues after authentication.");
                } else {
                    d.fact(
                        "Read test",
                        "Inspect a real tool description through the bridge.",
                    );
                    if self.paired() {
                        d.fact(
                            "Access",
                            format!(
                                "All permitted services in {} / {}",
                                self.workspace(),
                                self.profile
                            ),
                        );
                    } else {
                        d.fact(
                            "Changes",
                            if w.agent_profile
                                .as_ref()
                                .is_some_and(|p| p["readOnly"] == false)
                            {
                                "Existing service policies apply"
                            } else {
                                "Read only. Enable changes separately in Clients."
                            },
                        );
                    }
                }
                if matches!(service, Service::Stdio { .. }) {
                    d.warn("This starts the local program. Only proceed if you trust it.");
                }
                let text = if w.preview["needsSignIn"] == true {
                    "Save for sign-in"
                } else {
                    "Test & connect"
                };
                d.buttons(vec![
                    (text, Action::Connect, true),
                    ("Go back", Action::Back, false),
                ]);
                d.note(format!("This updates the selected agent’s Link entry. Your other settings are preserved. {}",val(&self.view.info,"file")));
            }
            Page::Ready => {
                d.crumb("Connections", "Test passed");
                d.title(
                    format!("✓ {agent} can inspect {name}"),
                    "Link verified the saved client connection. No business tool ran.",
                );
                d.quote(&w.path, "The agent bridge returned the tool description.");
                d.buttons(vec![
                    ("Go home", Action::Go(Tab::Home), true),
                    (
                        "Inspect tools",
                        Action::Open(Page::Service(w.address.clone())),
                        false,
                    ),
                ]);
            }
            _ => {}
        }
    }

    pub(super) fn agents_doc(&self, d: &mut Document) {
        d.title(
            "Clients",
            "Use Link from any compatible MCP client. Setup is optional.",
        );
        d.row(
            "",
            "Any MCP client",
            "Launch over stdio or use Streamable HTTP.",
            "Manual setup",
            Tone::Normal,
            Action::Library("manual", Value::Null),
        );
        d.row(
            "",
            "Setup guides",
            "Known clients and protected installers.",
            views::count(self.clients.len(), "guide"),
            Tone::Normal,
            Action::Library("guides", Value::Null),
        );
        if let Some(msg) = &self.client_error {
            d.warn(msg);
        }
        let mut added = false;
        for a in self.connected() {
            if !added {
                d.group("Configured on this computer");
                added = true;
            }
            let list = self
                .services
                .iter()
                .filter(|s| self.has_service(a, s))
                .map(|s| val(s, "label"))
                .collect::<Vec<_>>()
                .join(", ");
            let id = val(a, "client");
            d.row(
                "",
                label(id),
                if list.is_empty() {
                    "No services assigned"
                } else {
                    &list
                },
                "Configured",
                Tone::Normal,
                Action::Open(Page::Agent(id.into())),
            );
        }
        if !added {
            d.note("No configuration entries. Your services still work in Link.");
        }
        self.observed_doc(d);
        let untouched = self
            .clients
            .iter()
            .filter(|c| c["connected"] == true && c["current"] != true)
            .count();
        if untouched > 0 {
            d.note(format!(
                "{untouched} unmanaged or modified client entries will be preserved."
            ));
        }
        if !self.paired() || !self.services.is_empty() {
            d.group("Setup");
            d.row(
                "+",
                "Guided client setup",
                "Preview and test the configuration before saving.",
                "Start →",
                Tone::Normal,
                Action::Open(Page::Setup),
            );
        }
    }
    pub(super) fn agent_doc(&self, d: &mut Document, id: &str) {
        let Some(c) = self.connected().find(|v| v["client"] == id) else {
            d.missing("Agent");
            return;
        };
        let p = self.owned_profile(id);
        d.crumb("Clients", "");
        d.title(
            label(id),
            if p.is_some() {
                "Choose a service to change access."
            } else if self.paired() {
                "This agent uses the permissions of the paired workspace."
            } else {
                "Existing client profile. Its access is managed outside this setup."
            },
        );
        d.group("Service access");
        for s in &self.services {
            let access = self.has_service(c, s);
            let addr = val(s, "address");
            let (tag, action) = if let Some(p) = p {
                (
                    if access {
                        "Remove access"
                    } else {
                        "Grant access"
                    },
                    Action::Open(Page::Confirm(Decision::Access {
                        agent: id.into(),
                        grant: Grant::Service(addr.into()),
                        add: !access,
                        expected: p.clone(),
                    })),
                )
            } else {
                ("Inspect →", Action::Open(Page::Service(addr.into())))
            };
            d.row(
                "",
                val(s, "label"),
                if access { "Allowed" } else { "No access" },
                tag,
                if access { Tone::Good } else { Tone::Normal },
                action,
            );
        }
        d.group("Profile");
        if let Some(profile) = p {
            let read = profile["readOnly"] == true;
            d.row(
                "",
                "Allow changes",
                "When enabled, each tool’s own policy applies.",
                if read { "Off" } else { "On" },
                Tone::Normal,
                Action::Open(Page::Confirm(Decision::Access {
                    agent: id.into(),
                    grant: Grant::Writes,
                    add: read,
                    expected: profile.clone(),
                })),
            );
        }
        d.row(
            "",
            "Disconnect agent",
            "Remove this managed client entry.",
            "Review →",
            Tone::Warn,
            Action::Open(Page::Confirm(Decision::Disconnect(id.into()))),
        );
        if self.advanced() {
            d.fact("Profile", val(c, "profile"));
            d.fact("File", val(c, "path"));
        }
    }
    pub(super) fn eligible<'a>(
        &'a self,
        skill: &'a Value,
    ) -> impl Iterator<Item = (&'a str, &'a Value)> {
        self.connected().filter_map(|agent| {
            let id = val(agent, "client");
            let profile = self.owned_profile(id)?;
            let app = val(&skill["app"], "slug");
            if !app.is_empty()
                && !self
                    .services
                    .iter()
                    .any(|s| s["integration"] == app && includes(profile, s))
            {
                return None;
            }
            Some((id, profile))
        })
    }
    fn enabled(&self, skill: &Value) -> bool {
        self.eligible(skill)
            .any(|(_, p)| listed(p, "allowSkills", val(skill, "key")))
    }
    pub(super) fn skills_doc(&self, d: &mut Document) {
        d.title("Skills", "Reusable instructions for your agents.");
        if let Some(e) = &self.skills_error {
            d.warn(e);
            return;
        }
        d.filter(self);
        d.group("Available instructions");
        let mut n = 0;
        for skill in &self.skills {
            let name = val(skill, "name");
            let key = val(skill, "key");
            let description = val(skill, "description");
            if !views::contains(&format!("{key} {description}"), &self.view.query.text) {
                continue;
            }
            let tag = if self.enabled(skill) {
                "Enabled"
            } else {
                "Available"
            };
            let source = val(&skill["app"], "slug");
            let title = if self.technical {
                key.into()
            } else if source.is_empty() {
                name.to_owned()
            } else {
                format!("{name} · {source}")
            };
            d.row(
                "",
                title,
                description,
                tag,
                if tag == "Enabled" {
                    Tone::Good
                } else {
                    Tone::Muted
                },
                Action::Open(Page::Skill(key.into())),
            );
            n += 1;
        }
        if self.library["publish"] == true {
            d.row(
                "+",
                "New skill",
                "Write instructions without assigning a client.",
                "+",
                Tone::Normal,
                Action::Library("new-skill", Value::Null),
            );
        }
        if n == 0 {
            d.note(if self.skills.is_empty() {
                "No skills are visible in this workspace."
            } else {
                "No matching skills."
            });
        }
    }
    pub(super) fn skill_doc(&self, d: &mut Document, key: &str) {
        let Some(skill) = self
            .skills
            .iter()
            .find(|s| s["key"] == key && s["revision"] == self.view.info["revision"])
        else {
            d.missing("Skill revision");
            return;
        };
        d.crumb("Skills", val(skill, "source"));
        d.title(val(skill, "name"), val(skill, "description"));
        d.quote("Instructions", val(&self.view.info, "content"));
        if self.advanced() {
            d.fact("Key", key);
            d.fact("Revision", val(skill, "revision"));
            d.fact(
                "Files",
                rows(&self.view.info, "files")
                    .iter()
                    .filter_map(Value::as_str)
                    .collect::<Vec<_>>()
                    .join(", "),
            );
        }
        d.note("Skills give guidance. They cannot grant access to a tool.");
        let mut buttons = Vec::new();
        if self.eligible(skill).next().is_some() {
            let label = if self.enabled(skill) {
                "Disable skill"
            } else {
                "Enable skill"
            };
            buttons.push((label, Action::Open(Page::SkillAgents(key.into())), true));
        } else if self.paired() {
            d.note("Skill access is managed by your team.");
        } else {
            d.note("Available on demand. Configuring a client is optional.");
        }
        if !self.paired()
            && !self.detached
            && !self.workspaces.is_empty()
            && self.library["shared"] == false
            && key.starts_with("standalone/")
        {
            buttons.push(("Share a copy",Action::Library("share",json!({"key":key,"revision":skill["revision"],"content":self.view.info["content"]})),false));
        }
        buttons.push(("Back", Action::Back, false));
        d.buttons(buttons);
    }
    pub(super) fn skill_agents_doc(&self, d: &mut Document, key: &str) {
        let Some(skill) = self.skills.iter().find(|s| s["key"] == key) else {
            d.missing("Skill");
            return;
        };
        d.crumb("Skills", val(skill, "name"));
        d.title("Choose an agent", "Only this agent’s profile will change.");
        for (id, p) in self.eligible(skill) {
            let enabled = listed(p, "allowSkills", key);
            d.row(
                "",
                label(id),
                "",
                if enabled {
                    "Disable skill"
                } else {
                    "Enable skill"
                },
                Tone::Normal,
                Action::Open(Page::Confirm(Decision::Access {
                    agent: id.into(),
                    grant: Grant::Skill(key.into()),
                    add: !enabled,
                    expected: p.clone(),
                })),
            );
        }
    }
}

fn qualified_services(names: &[Value]) -> Value {
    Value::Array(
        names
            .iter()
            .filter_map(Value::as_str)
            .map(|s| json!(format!("tools.{s}")))
            .collect(),
    )
}

pub(super) async fn profile_edit(
    engine: &Backend,
    expected: &Value,
    grant: &Grant,
    add: bool,
) -> Result<Value> {
    let mut changes = json!({"slug":expected["slug"],"action":"edit","expected":expected});
    let (field, target) = match grant {
        Grant::Writes => ("readOnly", ""),
        Grant::Service(id) => ("allow", crate::ids::tool_target(id)),
        Grant::Skill(key) => ("allowSkills", key.as_str()),
    };
    if field == "readOnly" {
        changes[field] = json!(!add);
    } else {
        if rows(expected, field).iter().any(|v| v == "*") {
            return Err("Review wildcard access with mlink profiles before editing.".into());
        }
        let mut names = rows(expected, field).to_vec();
        names.retain(|n| n != target);
        if add {
            names.push(json!(target));
        }
        // Stored allow entries are already namespace-relative. Qualify them before
        // sending them back through profile_control, including a literal tools slug.
        if field == "allow" {
            changes[field] = qualified_services(&names);
        } else {
            changes[field] = json!(names);
        }
    }
    let mut response = engine.manage("profiles", changes).await?;
    let current = response["profile"].take();
    if current["id"] != expected["id"] {
        return Err("Profile changed. Reload access.".into());
    }
    Ok(current)
}

impl TuiState {
    pub(super) async fn choose(&mut self, engine: &Backend, service: Service) -> Result<()> {
        if self.detached {
            return Err("Select a saved workspace to connect an agent.".into());
        }
        let mut preview = Value::Null;
        match &service {
            Service::Existing(id) => {
                let Some(item) = self.service(id) else {
                    return Err("The service is no longer available.".into());
                };
                if connections::paused(item) {
                    self.open(Page::SignIn(id.clone()));
                    return Ok(());
                }
            }
            Service::Http { slug, url, .. } if !self.paired() => {
                preview = engine
                    .manage(
                        "manage",
                        json!({"action":"add","slug":slug,"url":url,"preview":true}),
                    )
                    .await
                    .map_err(|e| format!("Discovery failed · {e}"))?;
                if !preview["reviewDigest"].is_string() {
                    return Err("Discovery failed · update the gateway.".into());
                }
                if preview["toolCount"] == 0 {
                    return Err("Discovery failed · no tools returned.".into());
                }
            }
            Service::Stdio { .. } if !self.paired() => {}
            _ => return Err("Only the gateway operator can add providers.".into()),
        }
        let existing = matches!(service, Service::Existing(_));
        self.setup.service = Some(service);
        self.setup.preview = preview;
        self.open(if existing {
            Page::Pick
        } else {
            Page::Panel("save")
        });
        Ok(())
    }

    /// Save just the selected provider. No agent profile, installer or tool
    /// call participates in this path. A later test never rolls back a save.
    pub(super) async fn save_service(
        &self,
        engine: &Backend,
        service: &Service,
        preview: &Value,
    ) -> Result<Value> {
        if self.paired() || self.detached {
            return Err("Select a local operator to save a service.".into());
        }
        let (body, stdio) = match service {
            Service::Existing(_) => return Err("Connection already saved.".into()),
            Service::Http { slug, url, name } => {
                if !preview["reviewDigest"].is_string()
                    || preview["endpoint"] != *url
                    || preview["slug"] != *slug
                {
                    return Err("Review the current endpoint before saving.".into());
                }
                if preview["registration"] == "manual" {
                    return Err(
                        "Configure the provider’s private client registration first.".into(),
                    );
                }
                (
                    json!({"action":"add","slug":slug,"url":url,"label":name,"reviewed":preview["reviewDigest"],"register":preview["registration"]=="dynamic"}),
                    false,
                )
            }
            Service::Stdio {
                slug,
                command,
                args,
            } => (
                json!({"action":"add","slug":slug,"config":{"label":slug,"transport":"stdio","command":command,"args":args}}),
                true,
            ),
        };
        let mut saved = engine.manage("manage", body).await?;
        let address = saved["address"]
            .as_str()
            .ok_or("Service not saved. Check provider registration.")?
            .to_owned();
        if stdio
            && engine
                .manage("refresh", json!({"address":address}))
                .await
                .is_err()
        {
            saved["discoveryFailed"] = Value::Bool(true);
        }
        Ok(saved)
    }
    pub(super) async fn prepare(&mut self, config: &Config, id: String) -> Result<()> {
        let Some(item) = self.clients.iter().find(|c| c["client"] == id) else {
            return Err("Agent unavailable".into());
        };
        if item["invalid"] == true {
            return Err("Check this client’s configuration before continuing.".into());
        }
        let expected = self.owned_profile(&id).cloned();
        if item["connected"] == true
            && (!self.connected().any(|c| c["client"] == id)
                || !self.paired() && expected.is_none())
        {
            return Err("Existing client preserved. Review its target in mlink clients.".into());
        }
        let profile = if self.paired() {
            None
        } else {
            Some(expected.unwrap_or_else(
                || json!({"slug":format!("agent-{}-{}",id,hex::encode(rand::random::<[u8;6]>()))}),
            ))
        };
        let data =
            terminal_plan(config, "connect", Some(&id), profile.as_ref(), None, true).await?;
        self.setup.agent = id;
        self.setup.agent_profile = profile;
        self.open(Page::Test);
        let path = val(&data["clients"][0], "path");
        let display = std::env::var_os("HOME")
            .or_else(|| std::env::var_os("USERPROFILE"))
            .and_then(|home| {
                std::path::Path::new(path)
                    .strip_prefix(home)
                    .ok()
                    .map(|p| format!("~/{}", p.display()))
            })
            .unwrap_or_else(|| path.to_owned());
        self.view.info = json!({"file":display});
        Ok(())
    }

    pub(super) async fn connect(&mut self, config: &Config, engine: &Backend) -> Result<()> {
        let choice = self.setup.service.clone().ok_or("Choose a service")?;
        let mut added = None;
        let address = match &choice {
            Service::Existing(id) => id.clone(),
            _ if self.paired() || self.detached => {
                return Err("Connect through the local operator.".into());
            }
            Service::Http { slug, name, url } => {
                let v=engine.manage("manage",json!({"action":"add","slug":slug,"url":url,"label":name,"reviewed":self.setup.preview["reviewDigest"],"register":self.setup.preview["registration"]=="dynamic"})).await?;
                let id = v["address"]
                    .as_str()
                    .ok_or("Registration required. Follow the provider setup guide.")?
                    .to_owned();
                if v["needsSignIn"] == true {
                    self.setup.resume = true;
                    self.setup.preview = Value::Null;
                    self.setup.address = id.clone();
                    self.setup.service = Some(Service::Existing(id.clone()));
                    self.sync(engine, config).await;
                    self.home(Tab::Connections);
                    self.open(Page::SignIn(id));
                    self.status_msg = "Service saved. Sign in before connecting an agent.".into();
                    return Ok(());
                }
                added = Some(v);
                id
            }
            Service::Stdio {
                slug,
                command,
                args,
            } => {
                let v=engine.manage("manage",json!({"action":"add","slug":slug,"config":{"label":slug,"transport":"stdio","command":command,"args":args}})).await?;
                let id = v["address"]
                    .as_str()
                    .ok_or("Cannot identify provider")?
                    .to_owned();
                added = Some(v);
                id
            }
        };
        let result = async {
            let discover_after_login = !self.paired()
                && self.service(&address).is_some_and(|s| {
                    s["auth"]["state"] == "connected"
                        && s["toolCount"] == 0
                        && s["capabilities"]["refresh"] == true
                });
            if matches!(choice, Service::Stdio { .. }) || discover_after_login {
                engine.manage("refresh", json!({"address":address})).await?;
            }
            let current = engine.snapshot().await?;
            let svc = current
                .servers
                .iter()
                .find(|s| s["address"] == address)
                .ok_or("The service is no longer visible.")?;
            if connections::paused(svc) || svc["reviewState"] == "quarantined" {
                return Err("The provider is paused. Review it in Connections.".to_owned());
            }
            let path = rows(svc, "tools")
                .iter()
                .find(|t| {
                    t["policy"] != "block"
                        && (t["kind"] == "query"
                            || self.paired()
                            || self
                                .setup
                                .agent_profile
                                .as_ref()
                                .is_some_and(|p| p["readOnly"] == false))
                })
                .and_then(|t| t["path"].as_str())
                .ok_or("No readable tools. Review service permissions.")?;
            self.install(config, engine, &address, path).await?;
            self.setup.path = path.to_string();
            Ok::<_, String>(())
        }
        .await;
        if let Err(err) = result {
            if let Some(v)=added && engine.manage("manage",json!({"action":"remove","slug":choice.slug(),"confirm":address,"expected":v["generation"]})).await.is_err(){
                return Err(format!("{err} Check the new connection before retrying."))
            }
            return Err(err);
        }
        self.setup.address = address;
        self.setup.resume = false;
        self.home(Tab::Connections);
        self.open(Page::Ready);
        self.note(
            format!("Connected {}", choice.name(self)),
            format!("{} verified a read-only request.", label(&self.setup.agent)),
        );
        Ok(())
    }
    async fn install(
        &self,
        config: &Config,
        engine: &Backend,
        address: &str,
        path: &str,
    ) -> Result<()> {
        let before = self.setup.agent_profile.as_ref();
        let profile = if let Some(p) = before {
            if p["id"].is_string() {
                Some(profile_edit(engine, p, &Grant::Service(address.into()), true).await?)
            } else {
                let mut reply=engine.manage("profiles",json!({"action":"create","slug":p["slug"],"allow":[address],"readOnly":true,"allowSkills":[],"toolMode":"codemode","expected":null})).await?;
                Some(reply["profile"].take())
            }
        } else {
            None
        };
        let result = terminal_plan(
            config,
            "connect",
            Some(&self.setup.agent),
            profile.as_ref(),
            Some(path),
            false,
        )
        .await;
        if let Err(reason) = result {
            if let (Some(old), Some(new)) = (before, profile) {
                let revert = if old["id"].is_string() {
                    json!({"action":"edit","slug":old["slug"],"expected":new,"allow":qualified_services(rows(old, "allow"))})
                } else {
                    json!({"action":"delete","slug":new["slug"],"expected":new})
                };
                if engine.manage("profiles", revert).await.is_err() {
                    return Err(format!(
                        "{reason} Check the access profile before retrying."
                    ));
                }
            }
            return Err(reason);
        }
        Ok(())
    }
}

pub(super) struct Agents {
    clients: Vec<Value>,
    profiles: Vec<Value>,
}
impl Agents {
    pub async fn read(config: &Config, engine: &Backend, detached: bool) -> Result<Self> {
        if detached {
            return Err(
                "Select a local or paired workspace to manage this computer’s agents.".into(),
            );
        }
        let list = terminal_plan(config, "clients", None, None, None, true).await?;
        let mut clients = rows(&list, "clients").to_vec();
        clients.sort_by_key(|c| match val(c, "client") {
            "codex" => 0,
            "claude-code" => 1,
            "cursor" => 2,
            _ => 3,
        });
        let profiles = if config.remote.is_some() {
            Vec::new()
        } else {
            engine.profiles().await?
        };
        Ok(Self { clients, profiles })
    }
}
