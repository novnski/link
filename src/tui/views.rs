//! Page descriptions contain real actions, not coordinates. The renderer
//! uses the same ordered controls for focus, keyboard and pointer navigation.
use super::*;
use unicode_normalization::UnicodeNormalization;

#[derive(Debug, Clone, Copy, Default)]
pub(super) enum Tone {
    #[default]
    Normal,
    Good,
    Warn,
    Muted,
    Accent,
}

pub(super) enum Part {
    Title(String, String),
    Group(String),
    Crumb(String, String),
    Fact(String, String),
    Quote(String, String),
    Note(String, Tone),
    Progress(usize),
    Input(String, GraphemeInput),
    Code(String),
    Row {
        idx: usize,
        icon: &'static str,
        kind: &'static str,
        title: String,
        description: String,
        tag: String,
        tone: Tone,
    },
    Buttons(Vec<(usize, String, bool)>),
}

#[derive(Default)]
pub(super) struct Document {
    pub parts: Vec<Part>,
    pub actions: Vec<Action>,
    pub horizontal: bool,
}
impl Document {
    pub fn title(&mut self, title: impl Into<String>, note: impl Into<String>) {
        self.parts.push(Part::Title(title.into(), note.into()));
    }
    pub fn group(&mut self, name: impl Into<String>) {
        self.parts.push(Part::Group(name.into()));
    }
    pub fn crumb(&mut self, name: impl Into<String>, other: impl Into<String>) {
        self.parts.push(Part::Crumb(name.into(), other.into()));
    }
    pub fn fact(&mut self, label: impl Into<String>, value: impl Into<String>) {
        self.parts.push(Part::Fact(label.into(), value.into()));
    }
    pub fn quote(&mut self, title: impl Into<String>, desc: impl Into<String>) {
        self.parts.push(Part::Quote(title.into(), desc.into()));
    }
    pub fn note(&mut self, text: impl Into<String>) {
        self.parts.push(Part::Note(text.into(), Tone::Muted));
    }
    pub fn warn(&mut self, text: impl Into<String>) {
        self.parts.push(Part::Note(text.into(), Tone::Warn));
    }
    pub fn field(&mut self, label: impl Into<String>, value: &GraphemeInput) {
        self.parts.push(Part::Input(label.into(), value.clone()));
    }
    pub fn row(
        &mut self,
        icon: &'static str,
        title: impl Into<String>,
        description: impl Into<String>,
        tag: impl Into<String>,
        tone: Tone,
        action: Action,
    ) {
        let idx = self.actions.len();
        self.actions.push(action);
        self.parts.push(Part::Row {
            idx,
            icon,
            kind: "",
            title: title.into(),
            description: description.into(),
            tag: tag.into(),
            tone,
        });
    }
    pub fn buttons(&mut self, items: Vec<(&str, Action, bool)>) {
        self.horizontal = self.actions.is_empty();
        let buttons = items
            .into_iter()
            .map(|(name, a, main)| {
                let i = self.actions.len();
                self.actions.push(a);
                (i, name.to_owned(), main)
            })
            .collect();
        self.parts.push(Part::Buttons(buttons));
    }
    pub fn missing(&mut self, what: &str) {
        self.title(
            format!("{what} no longer available"),
            "Go back and check the latest workspace state.",
        );
        self.buttons(vec![("Go back", Action::Back, true)]);
    }
    pub fn filter(&mut self, s: &TuiState) {
        if s.view.filtering || !s.view.query.text.is_empty() {
            self.field("Filter", &s.view.query);
        }
    }
}
pub(super) fn val<'a>(v: &'a Value, k: &str) -> &'a str {
    v[k].as_str().unwrap_or_default()
}
pub(super) fn rows<'a>(v: &'a Value, key: &str) -> &'a [Value] {
    v[key].as_array().map(Vec::as_slice).unwrap_or_default()
}
pub(super) fn count(n: usize, unit: &str) -> String {
    format!("{n} {unit}{}", if n == 1 { "" } else { "s" })
}
pub(super) fn contains(text: &str, q: &str) -> bool {
    if q.is_empty() {
        return true;
    }
    let data = text.nfc().collect::<String>().to_lowercase();
    q.nfc()
        .collect::<String>()
        .to_lowercase()
        .split_whitespace()
        .all(|w| data.contains(w))
}
pub(super) fn human(s: &str) -> String {
    let mut out = String::new();
    let mut last = false;
    for c in s.chars() {
        if matches!(c, '_' | '-' | '.') {
            out.push(' ');
            last = false;
            continue;
        }
        if last && c.is_uppercase() {
            out.push(' ')
        }
        if out.is_empty() {
            out.extend(c.to_uppercase())
        } else if last && c.is_uppercase() {
            out.extend(c.to_lowercase())
        } else {
            out.push(c)
        }
        last = c.is_lowercase() || c.is_numeric();
    }
    out
}

impl TuiState {
    pub(super) fn document(&self) -> Document {
        let mut d = Document::default();
        if self.show_help || self.view.page == Page::Help {
            self.help_doc(&mut d);
            return d;
        }
        if self.delete.is_some()
            || matches!(
                self.focus,
                FocusMode::ConfirmDeleteAccount | FocusMode::ConfirmDeleteApp
            )
        {
            let what = if self.focus == FocusMode::ConfirmDeleteApp {
                "app"
            } else {
                "account"
            };
            d.crumb("Delete", what);
            d.title(
                format!("Delete this {what}?"),
                "The gateway will remove it from this installation.",
            );
            if let Some((id, name)) = &self.delete {
                d.quote(name, id);
            }
            d.buttons(vec![
                ("Cancel", Action::Back, false),
                ("Delete", Action::Apply, true),
            ]);
            d.note("Press y to delete or n to cancel.");
            return d;
        }
        match &self.view.page {
            Page::Main => match self.tab {
                Tab::Home => self.home_doc(&mut d),
                Tab::Connections => self.connections_doc(&mut d),
                Tab::Skills => self.skills_doc(&mut d),
                Tab::Agents => self.agents_doc(&mut d),
                Tab::Approvals => self.approvals_doc(&mut d),
                Tab::Activity => self.activity_doc(&mut d),
                Tab::Settings => self.settings_doc(&mut d),
                Tab::Apps => self.apps_doc(&mut d),
                Tab::Playground => self.execute_doc(&mut d),
                Tab::Accounts => self.accounts_doc(&mut d),
            },
            Page::Menu => {
                d.title("Go to a page", "");
                d.group(self.workspace());
                for tab in Tab::ALL {
                    d.row(
                        "",
                        tab.title(),
                        "",
                        tab.key().to_string(),
                        Tone::Normal,
                        Action::Go(tab),
                    );
                }
            }
            Page::Workspaces => {
                d.title(
                    "Switch workspace",
                    "Connections and permissions stay separate.",
                );
                d.group("Available workspaces");
                let current = |active: bool| if active { "Current" } else { "Switch →" };
                d.row(
                    "",
                    "Personal",
                    "Private to this computer",
                    current(!self.paired() && !self.detached),
                    Tone::Normal,
                    Action::Use("local".into()),
                );
                for (name, profile) in &self.workspaces {
                    d.row(
                        "",
                        name,
                        format!("Team workspace · {profile}"),
                        current(self.paired.as_ref() == Some(name)),
                        Tone::Normal,
                        Action::Use(name.clone()),
                    );
                }
                if !self.paired()
                    && !self.detached
                    && self.library["shared"] == false
                    && !self.workspaces.is_empty()
                {
                    d.group("Browse together");
                    for (name, profile) in &self.workspaces {
                        d.row(
                            "",
                            format!("Personal + {name}"),
                            format!("Browse both catalogs on this computer · {profile}"),
                            "View",
                            Tone::Normal,
                            Action::Library("browse", json!(name)),
                        );
                    }
                }
                if let Some(err) = &self.workspaces_error {
                    d.warn(err)
                }
                if self.workspaces.is_empty() {
                    d.note("Pair a gateway with mlink remote add NAME URL --device DEVICE.")
                }
                if !self.paired() && !self.detached {
                    d.row(
                        "+",
                        "Add work access",
                        "Enter a gateway address and single-use invitation.",
                        "Pair",
                        Tone::Normal,
                        Action::Library("pair", Value::Null),
                    );
                }
                d.note("Switching here leaves the command-line default unchanged.");
            }
            Page::Diagnostics => {
                d.crumb("Settings", "Gateway details");
                d.title(
                    self.workspace(),
                    if self.online { "Online" } else { "Offline" },
                );
                d.fact("Link version", env!("CARGO_PKG_VERSION"));
                d.fact(
                    "Gateway",
                    if self.origin.is_empty() {
                        "Standalone"
                    } else {
                        &self.origin
                    },
                );
                if self.paired() {
                    d.fact("Profile", &self.profile);
                    d.fact("Device", val(&self.identity, "device"));
                    d.fact("Role", val(&self.identity, "role"));
                }
                if self.rss_kb > 0 {
                    d.fact("Memory", format!("{:.2} MiB", self.rss_kb as f64 / 1024.));
                }
                d.fact("Visible apps", self.apps.len().to_string());
                d.fact("Service tools", self.total_tools.to_string());
                if !self.paired() {
                    d.fact("Accounts", self.accounts.len().to_string());
                }
                d.buttons(vec![
                    ("Reload", Action::Reload, true),
                    ("Back", Action::Back, false),
                ]);
            }
            Page::Entry(key) | Page::Panel(key) => self.panel_doc(&mut d, key),
            Page::Find => self.find_doc(&mut d),
            Page::Service(id) => self.service_doc(&mut d, id),
            Page::Tool(path) => self.tool_doc(&mut d, path),
            Page::Policy(id, _) => self.policy_doc(&mut d, id),
            Page::SignIn(id) => self.sign_in_doc(&mut d, id),
            Page::Setup | Page::Custom | Page::Pick | Page::Test | Page::Ready => {
                self.setup_doc(&mut d)
            }
            Page::Agent(id) => self.agent_doc(&mut d, id),
            Page::Skill(key) => self.skill_doc(&mut d, key),
            Page::SkillAgents(key) => self.skill_agents_doc(&mut d, key),
            Page::Activity(id) => self.event_doc(&mut d, id),
            Page::Account(id) => self.account_doc(&mut d, id),
            Page::Review(id) => self.review_doc(&mut d, id),
            Page::Answer(id) => self.answer_doc(&mut d, id),
            Page::Confirm(decision) => self.confirm_doc(&mut d, decision),
            Page::Receipt => {
                d.crumb("Approvals", "");
                if let Some(update) = self.updates.front() {
                    d.title(format!("✓ {}", update.title), &update.body);
                }
                d.buttons(vec![
                    ("Go home", Action::Go(Tab::Home), true),
                    ("View activity", Action::Go(Tab::Activity), false),
                ]);
            }
            Page::Help => unreachable!(),
        }
        d
    }

    fn home_doc(&self, d: &mut Document) {
        if !self.online {
            d.title(
                "Gateway unavailable",
                "Access is paused. Retry or switch workspace.",
            );
            d.row(
                "↻",
                "Try again",
                "Reload this gateway.",
                "Retry →",
                Tone::Normal,
                Action::Reload,
            );
            d.row(
                "↗",
                "Switch workspace",
                "Select a different saved target.",
                "",
                Tone::Normal,
                Action::Open(Page::Workspaces),
            );
            return;
        }
        let paused: Vec<_> = self
            .services
            .iter()
            .filter(|s| connections::paused(s))
            .collect();
        let total = self.approvals.len() + paused.len();
        if self.services.is_empty() && total == 0 && self.updates.is_empty() {
            d.title(
                "Welcome to Link",
                if self.paired() {
                    "Your workspace has no visible services."
                } else {
                    "Start with a service and test it here. Client setup is optional."
                },
            );
            d.group("Get started");
            if !self.paired() {
                d.row(
                    "+",
                    "Connect your first service",
                    "Choose a provider or enter a custom server.",
                    "Start →",
                    Tone::Normal,
                    Action::Open(Page::Setup),
                );
            }
            if !self.workspaces.is_empty() {
                d.row(
                    "↗",
                    "Switch workspace",
                    "Open a saved gateway.",
                    "",
                    Tone::Normal,
                    Action::Open(Page::Workspaces),
                );
            }
            d.row(
                "≡",
                "Browse skills",
                "Explore instructions available here.",
                "Explore →",
                Tone::Normal,
                Action::Go(Tab::Skills),
            );
            return;
        }
        let intro = match total {
            0 => "Everything is up to date.".into(),
            1 => "One thing needs your attention.".into(),
            2 => "Two things need your attention.".into(),
            n => format!("{n} things need your attention."),
        };
        d.title(format!("Welcome back, {}", self.name), intro);
        if total > 0 {
            d.group("Needs attention");
            for p in self.approvals.iter().take(3) {
                let app = self.app_name(&p.app);
                d.row(
                    "!",
                    if app.starts_with(['a', 'e', 'i', 'o', 'u', 'A', 'E', 'I', 'O', 'U']) {
                        format!("Review a request for {app}")
                    } else {
                        format!("Review a {app} request")
                    },
                    self.request_summary(p),
                    "Review →",
                    Tone::Accent,
                    Action::Open(Page::Review(p.request_id.clone())),
                );
            }
            if self.approvals.len() > 3 {
                d.row(
                    "",
                    "Review all requests",
                    "",
                    count(self.approvals.len(), "request"),
                    Tone::Warn,
                    Action::Go(Tab::Approvals),
                );
            }
            for item in paused {
                let id = val(item, "address").to_owned();
                let can = item["auth"]["canRefresh"] == true;
                d.row(
                    "!",
                    format!("Reconnect {}", val(item, "label")),
                    connections::reason(item),
                    if can { "Sign in →" } else { "Inspect →" },
                    Tone::Warn,
                    Action::Open(if can {
                        Page::SignIn(id)
                    } else {
                        Page::Service(id)
                    }),
                );
            }
        } else if let Some(update) = self.updates.front() {
            d.group("Latest update");
            d.row(
                "✓",
                &update.title,
                &update.body,
                "View →",
                Tone::Good,
                Action::Open(Page::Activity(update.id.clone())),
            );
        } else if let Some(item) = self.activity.first() {
            d.group("Latest update");
            self.event_row(d, item);
        }
        if self.setup.resume
            && self
                .service(&self.setup.address)
                .is_some_and(|s| s["auth"]["state"] == "connected")
        {
            d.row(
                "→",
                format!("Finish connecting {}", setup::label(&self.setup.agent)),
                "Test the connection before updating the client file.",
                "Continue →",
                Tone::Accent,
                Action::Agent(self.setup.agent.clone()),
            );
        }
        d.group("What would you like to do?");
        d.row(
            "+",
            "Manage connections",
            "Choose which services your agents can use.",
            count(self.services.len(), "service"),
            Tone::Normal,
            Action::Go(Tab::Connections),
        );
        d.row(
            "≡",
            "Browse skills",
            "Give agents reusable instructions.",
            if self.skills_error.is_some() {
                "Unavailable".to_owned()
            } else if self.skills.is_empty() {
                "Explore →".to_owned()
            } else {
                count(self.skills.len(), "skill")
            },
            Tone::Normal,
            Action::Go(Tab::Skills),
        );
        d.row(
            "↳",
            "Check recent activity",
            "See what ran and who approved it.",
            "",
            Tone::Normal,
            Action::Go(Tab::Activity),
        );
    }

    fn find_doc(&self, d: &mut Document) {
        d.title("Find anything", "");
        d.field("Search tools, skills, requests or pages", &self.view.query);
        let mut matches = Vec::new();
        let mut push = |kind: &'static str, title: String, tag: String, key: &str, act: Action| {
            if contains(
                &format!("{kind} {title} {tag} {key}"),
                &self.view.query.text,
            ) {
                matches.push((kind, title, tag, act));
            }
        };
        for p in &self.approvals {
            push(
                "Request",
                self.request_title(p),
                self.app_name(&p.app),
                &self.request_summary(p),
                Action::Open(Page::Review(p.request_id.clone())),
            );
        }
        if !self.paired() {
            push(
                "Action",
                "Add a connection".into(),
                "Setup".into(),
                "",
                Action::Open(Page::Setup),
            );
        }
        for svc in &self.services {
            let id = val(svc, "address");
            let label = val(svc, "label");
            if connections::paused(svc) && svc["auth"]["canRefresh"] == true {
                push(
                    "Action",
                    format!("Reconnect {label}"),
                    "Sign in needed".into(),
                    id,
                    Action::Open(Page::SignIn(id.to_owned())),
                );
            }
            push(
                "Connection",
                label.into(),
                connections::status(svc).into(),
                id,
                Action::Open(Page::Service(id.into())),
            );
            for item in rows(svc, "tools") {
                let path = val(item, "path");
                push(
                    "Tool",
                    format!("{} · {label}", human(val(item, "name"))),
                    connections::policy(&item["policy"]).into(),
                    path,
                    Action::Open(Page::Tool(path.into())),
                );
            }
        }
        for skill in &self.skills {
            push(
                "Skill",
                val(skill, "name").into(),
                val(skill, "source").into(),
                &format!("{} {}", val(skill, "key"), val(skill, "description")),
                Action::Open(Page::Skill(val(skill, "key").into())),
            );
        }
        for agent in self.connected() {
            push(
                "Agent",
                setup::label(val(agent, "client")).into(),
                "Manage access".into(),
                "",
                Action::Open(Page::Agent(val(agent, "client").into())),
            );
        }
        for tab in Tab::ALL {
            push(
                "Page",
                tab.title().into(),
                String::new(),
                "",
                Action::Go(tab),
            );
        }
        push(
            "Page",
            "Switch workspace".into(),
            self.workspace().into(),
            "",
            Action::Open(Page::Workspaces),
        );
        if matches.is_empty() {
            d.title("No matches", "Try a service, tool or page name.");
            d.buttons(vec![("Clear search", Action::Filter, true)]);
            return;
        }
        let len = matches.len();
        let at = self.view.at.min(len - 1);
        let offset = at.saturating_sub(4).min(len.saturating_sub(6));
        let label = if len > 6 {
            format!("{}–{} of {len}", offset + 1, offset + 6)
        } else if len == 1 {
            "1 match".to_string()
        } else {
            format!("{len} matches")
        };
        d.group(label);
        let kind = matches[at].0;
        for (idx, (kind, title, tag, action)) in matches.into_iter().enumerate() {
            d.actions.push(action);
            if (offset..offset + 6).contains(&idx) {
                d.parts.push(Part::Row {
                    idx,
                    kind,
                    title,
                    description: String::new(),
                    tag,
                    icon: "",
                    tone: Tone::Normal,
                });
            }
        }
        d.note(match kind {
            "Request" => "↵ Review request    Check the action before deciding.".to_owned(),
            "Tool" => "↵ Open tool    Inspect permissions without running the tool.".to_owned(),
            _ => format!("↵ Open {}", kind.to_lowercase()),
        });
    }

    fn settings_doc(&self, d: &mut Document) {
        d.title("Settings", "");
        d.group("Workspace");
        d.row(
            "",
            "Switch workspace",
            "Keep team services separate from personal tools.",
            self.workspace(),
            Tone::Normal,
            Action::Open(Page::Workspaces),
        );
        d.group("Display");
        d.row(
            "",
            "Show technical details",
            "Include tool identifiers and permissions by default.",
            if self.technical { "On" } else { "Off" },
            Tone::Normal,
            Action::Technical,
        );
        d.row(
            "",
            "Keyboard shortcuts",
            "View all navigation keys.",
            "?",
            Tone::Normal,
            Action::Open(Page::Help),
        );
        d.row(
            "",
            "Gateway details",
            "Version, endpoint, memory and catalog counts.",
            "Inspect",
            Tone::Normal,
            Action::Open(Page::Diagnostics),
        );
        d.row(
            "",
            "Theme",
            "Press t to switch",
            if self.light { "Light" } else { "Dark" },
            Tone::Normal,
            Action::Theme,
        );
        d.row(
            "",
            "Inline icons",
            "Press i to change. Names are always visible.",
            if self.graphics && render::images_supported() {
                "On"
            } else {
                "Text only"
            },
            Tone::Normal,
            Action::Icons,
        );
        if self.library["admin"] == true {
            d.row(
                "",
                "Team administration",
                "Manage workspace access in the web console.",
                "Details",
                Tone::Normal,
                Action::Library("admin", Value::Null),
            );
        }
        d.group("More");
        for t in [Tab::Apps, Tab::Playground, Tab::Accounts] {
            d.row(
                "",
                t.title(),
                "",
                t.key().to_string(),
                Tone::Normal,
                Action::Go(t),
            );
        }
    }
    fn help_doc(&self, d: &mut Document) {
        d.title("Keyboard shortcuts", "Use the same keys across Link.");
        for (k, t) in [
            ("↑ ↓  j k", "Select a row · PgUp / PgDn to scroll"),
            ("Home / End", "First or last item"),
            ("← →  Tab", "Choose an action · Shift+Tab to reverse"),
            ("Enter", "Open the selection · Esc goes back"),
            ("/  Ctrl+F", "Find anything · filter the current list"),
            (
                "1 – 7",
                "Overview, Connections, Skills, Clients, Approvals, Activity, Settings",
            ),
            ("8 · 9 · 0", "Apps & Tools · Execute · Accounts"),
            ("m  g  r", "Menu · switch workspace · reload"),
            ("?  q  Ctrl+C", "Help · quit · interrupt"),
            ("p  f", "Edit access or refresh a local connection"),
            ("a  +  o", "Test access or sign in · add · change icon"),
            ("u  b  x", "Renew, browser sign-in or cancel sign-in"),
            ("t  i", "Toggle theme or inline icons"),
            ("a  s  w  x", "Review once, session, always or decline"),
            ("c", "Clear session grants in Approvals"),
            ("[ ]  Enter", "Select app tool and load it into Execute"),
            ("e  x  Ctrl+R", "Edit code, run or run while editing"),
            (
                "Ctrl+U  d",
                "Clear text in an editor · delete a local app or account",
            ),
        ] {
            d.fact(k, t)
        }
        d.buttons(vec![("Go back", Action::Back, false)]);
    }
    fn event_row(&self, d: &mut Document, item: &ToolCallRecord) {
        let tone = match item.outcome.as_str() {
            "success" | "completed" => Tone::Good,
            _ => Tone::Warn,
        };
        d.row(
            "·",
            format!("{} · {}", self.app_name(&item.app_slug), human(&item.tool)),
            format!("{} · {} ms", item.created_at, item.duration_ms),
            &item.outcome,
            tone,
            Action::Open(Page::Activity(item.id.clone())),
        );
    }
    fn activity_doc(&self, d: &mut Document) {
        d.title(
            "Activity",
            format!("Actions and decisions in {}.", self.workspace()),
        );
        if !self.updates.is_empty() {
            d.group("This session");
        }
        for v in &self.updates {
            d.row(
                "✓",
                &v.title,
                &v.body,
                "Inspect",
                Tone::Good,
                Action::Open(Page::Activity(v.id.clone())),
            );
        }
        if !self.activity.is_empty() {
            d.group("Recent tool calls");
        }
        for item in &self.activity {
            self.event_row(d, item);
        }
        if self.activity.is_empty() {
            d.note(if self.paired() {
                "Gateway history is private. This view shows your session updates."
            } else {
                "No recorded tool calls. History may be disabled."
            });
        }
    }
    fn event_doc(&self, d: &mut Document, id: &str) {
        d.crumb("Activity", "");
        if let Some(item) = self.activity.iter().find(|v| v.id == id) {
            d.title(
                human(&item.tool),
                format!("tools.{}.{}", item.app_slug, item.tool),
            );
            d.fact("Outcome", &item.outcome);
            d.fact("Duration", format!("{} ms", item.duration_ms));
            d.fact("When", &item.created_at);
            if let Some(error) = &item.error_message {
                d.warn(error);
            }
            if self.advanced() {
                d.quote("Argument types", &item.input_json);
            }
        } else if let Some(update) = self.updates.iter().find(|item| item.id == id) {
            d.title(&update.title, &update.body);
            d.fact("When", &update.when);
        } else {
            d.missing("Event");
            return;
        }
        d.buttons(vec![("Back", Action::Back, true)]);
    }
    fn accounts_doc(&self, d: &mut Document) {
        d.title(
            "Accounts",
            "Encrypted provider credentials. Values stay private.",
        );
        if self.paired() {
            d.note("Account management is available to the local operator.");
            return;
        }
        if self.accounts.is_empty() {
            d.note("No saved accounts. Use mlink accounts add --help to add one.");
        }
        for a in &self.accounts {
            d.row(
                "",
                val(a, "label"),
                format!("{} · {}", val(a, "provider"), val(a, "method")),
                val(a, "id"),
                Tone::Muted,
                Action::Open(Page::Account(val(a, "id").to_string())),
            );
        }
    }
    fn account_doc(&self, d: &mut Document, id: &str) {
        let Some(account) = self.accounts.iter().find(|v| v["id"] == id) else {
            d.missing("Account");
            return;
        };
        d.crumb("Accounts", "");
        d.title(val(account, "label"), id);
        d.fact("Provider", val(account, "provider"));
        d.fact("Method", val(account, "method"));
        d.buttons(vec![
            ("Back", Action::Back, false),
            ("Delete account", Action::Remove, false),
        ]);
    }
    fn apps_doc(&self, d: &mut Document) {
        d.title(
            "Apps & Tools",
            "↑ ↓ change app    [ ] select tool    Enter loads Execute",
        );
        let Some(app) = self.apps.get(self.selected_app) else {
            d.note("No visible apps.");
            return;
        };
        d.group(format!(
            "App {} of {} · {} · {}",
            self.selected_app + 1,
            self.apps.len(),
            app.name,
            app.kind
        ));
        if self.focus == FocusMode::SearchInput || !self.search.text.is_empty() {
            d.field("Filter tools", &self.search);
        }
        if let Some(tool) = self.selected_app_tools.get(self.selected_tool) {
            let path = format!("tools.{}.{}", app.slug, tool.name);
            d.quote(
                &path,
                render_tool_signature(&path, &tool.input_schema, tool.output_schema.as_ref()),
            );
            if !tool.description.is_empty() {
                d.note(&tool.description);
            }
            let n = self.selected_app_tools.len();
            let first = self
                .selected_tool
                .saturating_sub(2)
                .min(n.saturating_sub(5));
            d.group(format!("Tool {} of {n}", self.selected_tool + 1));
            for (i, t) in self
                .selected_app_tools
                .iter()
                .enumerate()
                .skip(first)
                .take(5)
            {
                d.row(
                    "",
                    format!("tools.{}.{}", app.slug, t.name),
                    "",
                    if t.has_approval { "Approval" } else { &t.kind },
                    Tone::Muted,
                    Action::LoadTool(i),
                );
            }
        } else {
            d.note("No matching tools. Use Ctrl+F to filter or change app.");
        }
    }
    fn execute_doc(&self, d: &mut Document) {
        d.title("Execute", "QuickJS playground · Ctrl+R to run");
        d.field("Enter a JavaScript program", &self.playground);
        d.group("Output");
        d.parts.push(Part::Code(self.playground_output.clone()));
    }
}
