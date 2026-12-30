//! Link's terminal client. Every selection refers to an object in one workspace.
//! The same document drives keyboard focus, hit testing and terminal painting.
pub(crate) mod backend;
mod connections;
mod graphics;
mod input;
mod library;
pub(crate) mod native;
mod render;
pub(crate) use render::clean as terminal_text;
mod review;
mod setup;
mod views;

use crate::config::Config;
use crate::db::{AppRecord, ToolCallRecord};
use crate::engine::{
    LinkEngine, PendingSummary, ResumeResponse, current_phys_footprint_kb, current_rss_kb,
};
use crate::runtime::DiscoveredTool;
use crate::schema::render_tool_signature;
use backend::Backend;
use crossterm::{
    event::{self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers},
    execute,
    terminal::{EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode},
};
use ratatui::{Frame, Terminal, backend::CrosstermBackend, layout::Rect};
use serde_json::{Value, json};
use std::{collections::BTreeMap, io, time::Duration};
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;
use views::{Document, Tone};

type Result<T, E = String> = std::result::Result<T, E>;
/// Extended-grapheme-aware single-line text buffer (make-tui contract:
/// preserves combining marks, ZWJ emoji, CJK, and mixed scripts; never slices code points).
#[derive(Debug, Default, Clone)]
pub struct GraphemeInput {
    pub text: String,
    /// Cursor position in extended grapheme cluster index (0..=grapheme_count).
    pub cursor: usize,
}

impl GraphemeInput {
    pub fn new(initial: impl Into<String>) -> Self {
        let text = initial.into();
        let cursor = text.graphemes(true).count();
        Self { text, cursor }
    }

    pub fn insert_str(&mut self, s: &str) {
        let byte_idx = self.cursor_byte_index();
        self.text.insert_str(byte_idx, s);
        let end = byte_idx + s.len();
        // Re-segment the final text. A new mark or joiner can merge clusters
        // on either side of the insertion point.
        self.cursor = self
            .text
            .grapheme_indices(true)
            .take_while(|(i, _)| *i < end)
            .count();
    }

    pub fn insert_char(&mut self, c: char) {
        self.insert_str(c.encode_utf8(&mut [0; 4]));
    }

    pub fn backspace(&mut self) {
        if self.cursor == 0 {
            return;
        }
        let ranges: Vec<(usize, &str)> = self.text.grapheme_indices(true).collect();
        if let Some((start, g)) = ranges.get(self.cursor - 1) {
            let end = start + g.len();
            self.text.replace_range(*start..end, "");
            self.cursor -= 1;
        }
    }

    pub fn delete(&mut self) {
        let ranges: Vec<(usize, &str)> = self.text.grapheme_indices(true).collect();
        if let Some((start, g)) = ranges.get(self.cursor) {
            let end = start + g.len();
            self.text.replace_range(*start..end, "");
        }
    }

    pub fn move_left(&mut self) {
        self.cursor = self.cursor.saturating_sub(1);
    }

    pub fn move_right(&mut self) {
        let count = self.text.graphemes(true).count();
        if self.cursor < count {
            self.cursor += 1;
        }
    }

    pub fn move_home(&mut self) {
        self.cursor = 0;
    }

    pub fn move_end(&mut self) {
        self.cursor = self.text.graphemes(true).count();
    }

    pub fn clear(&mut self) {
        self.text.clear();
        self.cursor = 0;
    }

    pub fn cursor_display_width(&self) -> u16 {
        let byte_idx = self.cursor_byte_index();
        UnicodeWidthStr::width(&self.text[..byte_idx]).min(u16::MAX as usize) as u16
    }

    fn cursor_byte_index(&self) -> usize {
        self.text
            .grapheme_indices(true)
            .nth(self.cursor)
            .map(|(i, _)| i)
            .unwrap_or(self.text.len())
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum Tab {
    #[default]
    Home,
    Connections,
    Skills,
    Agents,
    Approvals,
    Activity,
    Settings,
    Apps,
    Playground,
    Accounts,
}
impl Tab {
    const ALL: [Tab; 10] = [
        Self::Home,
        Self::Connections,
        Self::Skills,
        Self::Agents,
        Self::Approvals,
        Self::Activity,
        Self::Settings,
        Self::Apps,
        Self::Playground,
        Self::Accounts,
    ];
    fn title(self) -> &'static str {
        match self {
            Self::Home => "Home",
            Self::Connections => "Connections",
            Self::Skills => "Skills",
            Self::Agents => "Clients",
            Self::Approvals => "Approvals",
            Self::Activity => "Activity",
            Self::Settings => "Settings",
            Self::Apps => "Apps & Tools",
            Self::Playground => "Execute",
            Self::Accounts => "Accounts",
        }
    }
    fn key(self) -> usize {
        (self as usize + 1) % 10
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum FocusMode {
    #[default]
    Normal,
    SearchInput,
    PlaygroundInput,
    ConfirmDeleteApp,
    ConfirmDeleteAccount,
}
#[derive(Debug, Clone, PartialEq, Eq)]
enum Decision {
    Review(String, &'static str),
    Clear,
    Access {
        agent: String,
        grant: Grant,
        add: bool,
        expected: Value,
    },
    Disconnect(String),
}
#[derive(Debug, Clone, PartialEq, Eq)]
enum Grant {
    Service(String),
    Skill(String),
    Writes,
}
#[derive(Debug, Clone, PartialEq, Eq, Default)]
enum Page {
    #[default]
    Main,
    Menu,
    Help,
    Find,
    Workspaces,
    Diagnostics,
    Service(String),
    Tool(String),
    Policy(String, Value),
    SignIn(String),
    Setup,
    Panel(&'static str),
    Entry(&'static str),
    Custom,
    Pick,
    Test,
    Ready,
    Agent(String),
    Skill(String),
    SkillAgents(String),
    Account(String),
    Activity(String),
    Review(String),
    Answer(String),
    Confirm(Decision),
    Receipt,
}
#[derive(Debug, Clone, PartialEq, Eq)]
enum Action {
    Go(Tab),
    Open(Page),
    Back,
    Toggle,
    Technical,
    Reload,
    Use(String),
    Visit(String, Page),
    Select(usize),
    Scroll(i32),
    ReadMore,
    Filter,
    Access,
    AppMove(i32),
    SelectApp(usize),
    ToolMove(i32),
    Edit,
    Execute,
    LoadTool(usize),
    Remove,
    Apply,
    Manage(String, &'static str),
    Rule(&'static str),
    Setup(setup::Service),
    CustomNext,
    Library(&'static str, Value),
    Next,
    Save,
    Theme,
    Icons,
    Agent(String),
    Connect,
}
#[derive(Default, Clone)]
struct View {
    page: Page,
    at: usize,
    // Absolute offset set by manual scrolling. Reset on selection changes.
    scroll: Option<usize>,
    more: bool,
    query: GraphemeInput,
    filtering: bool,
    info: Value,
}
#[derive(Default, Clone)]
struct Update {
    id: String,
    when: String,
    title: String,
    body: String,
}
#[derive(Default)]
pub struct TuiState {
    view: View,
    history: Vec<(Tab, View)>,
    gateway: bool,
    paired: Option<String>,
    identity: Value,
    library: Value,
    client_dir: String,
    requesters: BTreeMap<String, Value>,
    workspaces: Vec<(String, String)>,
    workspaces_error: Option<String>,
    name: String,
    profile: String,
    origin: String,
    detached: bool,
    technical: bool,
    light: bool,
    graphics: bool,
    online: bool,
    services: Vec<Value>,
    skills: Vec<Value>,
    skills_error: Option<String>,
    clients: Vec<Value>,
    profiles: Vec<Value>,
    client_error: Option<String>,
    setup: setup::Wizard,
    updates: std::collections::VecDeque<Update>,
    awaiting_sign_in: Option<String>,
    revision: String,
    loaded_tools: Option<(String, Vec<DiscoveredTool>)>,
    delete: Option<(String, String)>,
    pub tab: Tab,
    pub focus: FocusMode,
    pub show_help: bool,
    pub apps: Vec<AppRecord>,
    pub selected_app: usize,
    pub selected_app_tools: Vec<DiscoveredTool>,
    pub selected_tool: usize,
    pub search: GraphemeInput,
    pub playground: GraphemeInput,
    pub playground_output: String,
    pub playground_scroll: u16,
    pub accounts: Vec<Value>,
    pub selected_account: usize,
    pub approvals: Vec<PendingSummary>,
    pub selected_approval: usize,
    pub activity: Vec<ToolCallRecord>,
    pub selected_activity: usize,
    pub status_msg: String,
    pub total_tools: usize,
    pub rss_kb: u64,
}

impl TuiState {
    pub fn new() -> Self {
        Self {
            name: "Local user".into(),
            tab: Tab::Connections,
            light: true,
            graphics: true,
            playground: GraphemeInput::new("return await tools.link.status.get({})"),
            playground_output: "Press e to edit. Run the program with Ctrl+R.".into(),
            rss_kb: current_phys_footprint_kb().unwrap_or_else(current_rss_kb),
            ..Default::default()
        }
    }
    fn for_target(config: &Config, engine: &Backend) -> Self {
        let mut s = Self::new();
        s.client_dir = config.data_dir.to_string_lossy().into_owned();
        s.gateway = matches!(engine, Backend::Remote { .. });
        if let Some(r) = &config.remote {
            s.paired = Some(r.name.clone());
            s.profile = r.profile.clone();
            s.origin = r.url.clone();
            s.name = String::from("Paired device");
        } else {
            s.name = std::env::var("USER")
                .or_else(|_| std::env::var("USERNAME"))
                .unwrap_or_else(|_| "Local user".into());
            if let Backend::Remote { base, .. } = engine {
                s.origin = base.clone();
                s.detached = crate::cli::daemon::read_service_url(config).as_deref() != Some(base);
            }
        }
        match crate::cli::remotes::choices(config) {
            Ok(items) => s.workspaces = items,
            Err(e) => s.workspaces_error = Some(e),
        }
        s.light = std::fs::read(s.preference_path(config).with_extension("theme")).map_or_else(
            |_| {
                std::env::var("COLORFGBG").map_or(true, |x| {
                    x.split(';')
                        .next_back()
                        .and_then(|n| n.parse::<u8>().ok())
                        .is_none_or(|n| n >= 7)
                })
            },
            |b| b == b"light",
        );
        s.graphics = std::fs::read(s.preference_path(config).with_extension("icons"))
            .map_or(true, |b| b == b"on");
        s.technical = std::fs::read(s.preference_path(config)).is_ok_and(|data| data == b"on");
        s
    }
    fn library_view(&self) -> Value {
        let mut view = self.library.clone();
        if !view.is_object() {
            view = json!({});
        }
        let mut args = vec![];
        if !self.client_dir.is_empty() {
            args.extend(["--data-dir", self.client_dir.as_str()]);
        }
        args.extend(["--remote", self.paired.as_deref().unwrap_or("local"), "mcp"]);
        let url = if self.paired() {
            Some(format!("{}/mcp/{}", self.origin, self.profile))
        } else if self.gateway {
            Some(format!("{}/mcp", self.origin))
        } else {
            None
        };
        view["manual"] =
            json!({"command":"mlink","args":args,"url":url,"available":!self.detached});
        view
    }
    fn preference_path(&self, config: &Config) -> std::path::PathBuf {
        let scope = crate::ids::sha256_hex(
            self.paired
                .as_deref()
                .unwrap_or(if self.detached { &self.origin } else { "local" })
                .as_bytes(),
        );
        config
            .data_dir
            .join("client")
            .join(format!("display-{}.txt", &scope[..16]))
    }
    fn paired(&self) -> bool {
        self.paired.is_some()
    }
    fn workspace(&self) -> &str {
        self.paired
            .as_deref()
            .unwrap_or(if self.detached { "Server" } else { "Personal" })
    }
    fn advanced(&self) -> bool {
        self.technical || self.view.more
    }
    fn home(&mut self, tab: Tab) {
        self.tab = tab;
        self.history.clear();
        self.view = View::default();
        self.focus = FocusMode::Normal;
        self.delete = None;
        self.show_help = false;
        self.status_msg.clear();
    }
    fn open(&mut self, page: Page) {
        if self.view.page == Page::Panel("browse") {
            self.view.info = json!({"remote":self.view.info["remote"]});
        }
        let tab = match &page {
            Page::Service(_)
            | Page::Tool(_)
            | Page::SignIn(_)
            | Page::Policy(..)
            | Page::Setup
            | Page::Custom
            | Page::Pick
            | Page::Test
            | Page::Ready => Tab::Connections,
            Page::Review(_) | Page::Answer(_) | Page::Receipt => Tab::Approvals,
            Page::Agent(_) => Tab::Agents,
            Page::Skill(_) | Page::SkillAgents(_) => Tab::Skills,
            Page::Activity(_) => Tab::Activity,
            Page::Account(_) => Tab::Accounts,
            _ => self.tab,
        };
        if self.history.len() == 32 {
            self.history.remove(0);
        }
        self.history
            .push((self.tab, std::mem::take(&mut self.view)));
        self.tab = tab;
        self.view.page = page;
        self.status_msg.clear();
    }
    fn back(&mut self) {
        self.status_msg.clear();
        if let Some((tab, v)) = self.history.pop() {
            self.tab = tab;
            self.view = v;
        } else {
            self.home(Tab::Home)
        }
    }
    fn note(&mut self, title: impl Into<String>, body: impl Into<String>) {
        self.updates.truncate(49);
        self.updates.push_front(Update {
            id: crate::ids::new_call_id(),
            when: chrono::Utc::now()
                .format("%Y-%m-%d %H:%M:%S UTC")
                .to_string(),
            title: title.into(),
            body: body.into(),
        });
    }
    fn disconnected(&mut self, error: String) {
        self.online = false;
        // Lost authority must never turn an old device into a local one.
        if self.paired() {
            self.apps.clear();
            self.setup = setup::Wizard::default();
            self.awaiting_sign_in = None;
            self.identity = Value::Null;
            self.library = Value::Null;
            self.accounts.clear();
            self.services.clear();
            self.skills.clear();
            self.loaded_tools = None;
            self.selected_app_tools.clear();
            self.clients.clear();
            self.approvals.clear();
            self.activity.clear();
            self.updates.clear();
            self.requesters.clear();
            self.playground_output.clear();
            self.playground.clear();
            self.name = "Paired device".into();
            if !matches!(self.view.page, Page::Workspaces | Page::Help | Page::Menu)
                && self.tab != Tab::Settings
            {
                self.home(Tab::Home);
            }
            self.history.clear();
            self.view.info = Value::Null;
        }
        self.status_msg = error;
    }
    pub async fn refresh(&mut self, engine: &LinkEngine) {
        let backend = Backend::Local(Box::new(engine.clone()));
        self.sync(&backend, &engine.config).await;
        self.refresh_selected_app_tools(&backend).await;
    }
    fn browsing(&self) -> Option<String> {
        if self.view.page == Page::Panel("browse") && !self.paired() && !self.detached {
            self.view.info["remote"].as_str().map(str::to_owned)
        } else {
            None
        }
    }
    fn receive_index(&mut self, name: String, reply: Result<Value>) {
        if self.browsing().as_ref() == Some(&name) {
            self.view.info = match reply {
                Ok(v) if self.online && self.library["shared"] == false => v,
                _ => json!({"remote":name,"unavailable":true}),
            };
        }
    }
    async fn sync(&mut self, backend: &Backend, config: &Config) {
        let app = self.current_manifest();
        let data = backend.refresh(config, self.detached, app).await;
        self.receive(config, data);
        if let Some(name) = self.browsing() {
            let index = native::paired_index(config, &name).await;
            self.receive_index(name, index);
        }
        if self.online && self.tab == Tab::Apps && self.loaded_tools.is_none() {
            self.refresh_selected_app_tools(backend).await;
        }
    }
    fn current_manifest(&self) -> Option<String> {
        self.apps
            .get(self.selected_app)
            .filter(|_| self.tab == Tab::Apps)
            .map(|a| a.id.clone())
    }
    fn receive(&mut self, config: &Config, result: Result<backend::Refresh>) {
        let data = match result {
            Ok(data) => data,
            Err(e) => {
                self.disconnected(e);
                return;
            }
        };
        let snap = data.snapshot;
        self.technical =
            std::fs::read(self.preference_path(config)).is_ok_and(|data| data == b"on");
        if let Some(r) = &config.remote {
            if !snap.identity.is_null()
                && (snap.identity["workspace"] != r.workspace
                    || snap.identity["deviceId"] != r.device_id
                    || snap.identity["profile"] != r.profile)
            {
                self.disconnected("Device identity changed. Pair again.".into());
                return;
            }
            if let Some(id) = snap.identity["subject"].as_str() {
                self.name = id.to_string()
            }
        }
        // The empty page's first action and the populated catalog's last
        // action are both Add. Never restore that placeholder as a selection
        // when the first real services arrive.
        let prior = if self.tab == Tab::Connections
            && self.view.page == Page::Main
            && self.services.is_empty()
            && !snap.servers.is_empty()
        {
            self.view.at = 0;
            None
        } else {
            self.document().actions.get(self.view.at).cloned()
        };
        let app_id = self.apps.get(self.selected_app).map(|a| a.id.clone());
        if !self.online {
            self.status_msg.clear();
        }
        self.online = true;
        self.identity = snap.identity;
        self.library = snap.library;
        self.requesters = snap.requesters;
        self.apps = snap.apps;
        self.accounts = snap.accounts;
        self.approvals = snap.pending;
        self.approvals
            .sort_by_key(|p| (p.expires_at, p.request_id.clone()));
        self.activity = snap.activity;
        self.services = snap.servers;
        if let Some(id) = self.awaiting_sign_in.clone() {
            match self.service(&id) {
                Some(s) if s["auth"]["state"] == "connected" => {
                    let name = views::val(s, "label");
                    let body = if s["toolCount"] == 0 {
                        "Sign-in is current. Refresh the catalog to discover tools.".to_owned()
                    } else {
                        format!("{name} tools are available again.")
                    };
                    self.note(format!("Reconnected {name}"), body);
                    self.awaiting_sign_in = None;
                    self.status_msg.clear();
                    if self.view.page == Page::SignIn(id) {
                        self.home(Tab::Home);
                    }
                }
                Some(s) if s["auth"]["state"] == "failed" => {
                    self.awaiting_sign_in = None;
                    self.status_msg = "Sign-in failed. Try again or cancel.".into();
                }
                None => self.awaiting_sign_in = None,
                _ => {}
            }
        }
        self.total_tools = self
            .services
            .iter()
            .filter_map(|v| v["toolCount"].as_u64())
            .sum::<u64>() as usize;
        self.rss_kb = snap.memory;
        self.revision = snap.revision;
        self.selected_app = self
            .apps
            .iter()
            .position(|a| Some(&a.id) == app_id.as_ref())
            .unwrap_or_default();
        if self.tab != Tab::Apps {
            self.loaded_tools = None;
        } else if let Some((id, tools)) = data.manifest
            && self.current_manifest().as_deref() == Some(&id)
        {
            match tools {
                Ok(tools) => self.loaded_tools = Some((id, tools)),
                Err(e) => {
                    self.status_msg = e;
                    self.loaded_tools = None;
                }
            }
            self.filter_tools();
        } else if self.current_manifest() != app_id {
            self.loaded_tools = None;
            self.selected_app_tools.clear();
        }
        match data.skills {
            Ok(skills) => {
                self.skills = skills;
                self.skills_error = None;
            }
            Err(e) => {
                self.skills.clear();
                self.skills_error = Some(e);
            }
        }
        self.apply_agents(data.agents);
        let doc = self.document();
        self.view.at = prior
            .as_ref()
            .and_then(|a| doc.actions.iter().position(|i| i == a))
            .unwrap_or_else(|| self.view.at.min(doc.actions.len().saturating_sub(1)));
    }
    async fn refresh_selected_app_tools(&mut self, engine: &Backend) {
        let Some(app) = self.apps.get(self.selected_app) else {
            self.selected_app_tools.clear();
            self.selected_tool = 0;
            return;
        };
        if self
            .loaded_tools
            .as_ref()
            .is_none_or(|(id, _)| id != &app.id)
        {
            match engine.tools(app).await {
                Ok(tools) => self.loaded_tools = Some((app.id.clone(), tools)),
                Err(err) => {
                    self.status_msg = err;
                    self.loaded_tools = None;
                }
            }
        }
        self.filter_tools();
    }
    fn filter_tools(&mut self) {
        let q = self.search.text.trim().to_lowercase();
        self.selected_app_tools = self
            .loaded_tools
            .iter()
            .flat_map(|(_, tools)| tools)
            .filter(|t| {
                q.is_empty()
                    || t.name.to_lowercase().contains(&q)
                    || t.description.to_lowercase().contains(&q)
            })
            .cloned()
            .collect();
        if self.selected_tool >= self.selected_app_tools.len() {
            self.selected_tool = 0;
        }
    }
}

pub fn render_tui(frame: &mut Frame, state: &TuiState) {
    render::draw(frame, state);
}

pub async fn run_tui(engine: LinkEngine) -> Result<()> {
    let config = engine.config.clone();
    run(Backend::Local(Box::new(engine)), config).await
}
pub(crate) async fn run_managed(
    config: Config,
    base: String,
    client: reqwest::Client,
) -> Result<()> {
    run(Backend::Remote { base, client }, config).await
}

pub async fn run_client(config: &Config, url: String) -> Result<()> {
    run(Backend::remote(config, url).await?, config.clone()).await
}
type PanicHook = std::sync::Arc<dyn Fn(&std::panic::PanicHookInfo<'_>) + Send + Sync>;
struct TerminalGuard(PanicHook);
impl TerminalGuard {
    fn install() -> Self {
        let previous: PanicHook = std::panic::take_hook().into();
        let report = previous.clone();
        std::panic::set_hook(Box::new(move |info| {
            Self::restore();
            report(info);
        }));
        Self(previous)
    }

    fn restore() {
        let _ = execute!(
            io::stdout(),
            event::DisableMouseCapture,
            event::DisableBracketedPaste,
            LeaveAlternateScreen,
            crossterm::cursor::Show
        );
        let _ = disable_raw_mode();
    }
}
impl Drop for TerminalGuard {
    fn drop(&mut self) {
        if !std::thread::panicking() {
            Self::restore();
            let previous = self.0.clone();
            std::panic::set_hook(Box::new(move |info| previous(info)));
        }
    }
}
fn listen(engine: Backend, rev: String) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        loop {
            match engine.watch(&rev).await {
                Ok(true) => return,
                Ok(false) => continue,
                Err(_) => {
                    tokio::time::sleep(Duration::from_secs(3)).await;
                    return;
                }
            }
        }
    })
}
async fn run(engine: Backend, config: Config) -> Result<()> {
    use std::io::IsTerminal;
    if !io::stdin().is_terminal() || !io::stdout().is_terminal() {
        return Err(
            "Use an interactive terminal for mlink tui. Try mlink status for plain output.".into(),
        );
    }
    enable_raw_mode().map_err(|e| e.to_string())?;
    let _guard = TerminalGuard::install();
    let mut stdout = io::stdout();
    execute!(
        stdout,
        EnterAlternateScreen,
        event::EnableMouseCapture,
        event::EnableBracketedPaste
    )
    .map_err(|e| e.to_string())?;
    let mut terminal = Terminal::new(CrosstermBackend::new(stdout)).map_err(|e| e.to_string())?;
    let mut state = TuiState::for_target(&config, &engine);
    state.sync(&engine, &config).await;
    let initial = (!state.paired() && !state.detached).then(|| engine.clone());
    let mut session = input::Session {
        state,
        engine,
        config,
        switched: false,
        initial,
    };
    let (tx, mut input) = tokio::sync::mpsc::channel(128);
    std::thread::spawn(move || {
        loop {
            let next = event::read();
            let failed = next.is_err();
            if tx.blocking_send(next).is_err() || failed {
                break;
            }
        }
    });
    let mut listener = listen(session.engine.clone(), session.state.revision.clone());
    let mut refresh = tokio::task::JoinSet::new();
    let mut pulse = tokio::time::interval(Duration::from_secs(3));
    pulse.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    pulse.tick().await;
    let mut images = graphics::Layer::default();
    let mut screen = render::Screen::default();
    let mut dirty = true;
    let mut watch_done = false;
    loop {
        if dirty {
            terminal
                .draw(|frame| screen = render::draw(frame, &session.state))
                .map_err(|e| e.to_string())?;
            images.paint(&screen.images).map_err(|e| e.to_string())?;
            dirty = false;
        }
        tokio::select! {
            next=input.recv()=>{
                let event=next.ok_or("Terminal input closed")?.map_err(|e|e.to_string())?;
                if matches!(event,Event::Mouse(event::MouseEvent{kind:event::MouseEventKind::Moved,..})){continue}
                match session.state.input(event,&screen){
                    Err(())=>break,
                    Ok(Some(action))=>{
                        // Never merge a response that predates an explicit decision or a target switch.
                        refresh = tokio::task::JoinSet::new();
                        images.paint(&[]).map_err(|e|e.to_string())?;
                        if session.process(action,&screen,&mut terminal,&mut input).await?{break}
                        if session.switched || watch_done{
                            listener.abort();
                            listener=listen(session.engine.clone(),session.state.revision.clone());
                            watch_done=false;
                            session.switched=false;
                        }
                    }
                    Ok(None)=>{}
                }
                dirty=true;
                continue
            }
            _=&mut listener, if !watch_done=>{watch_done=true;}
            _=pulse.tick()=>{
                if !session.state.paired() && session.state.editing() && session.state.awaiting_sign_in.is_none() { continue; }
            }
            Some(reply)=refresh.join_next(), if !refresh.is_empty()=>{
                if let Ok((data,extra))=reply{
                    session.state.receive(&session.config,data);
                    if let Some((name,index))=extra{session.state.receive_index(name,index);}
                    dirty=true;
                }
                if watch_done{
                    listener=listen(session.engine.clone(),session.state.revision.clone());
                    watch_done=false;
                }
                continue
            }
        }
        if refresh.is_empty() {
            let engine = session.engine.clone();
            let config = session.config.clone();
            let detached = session.state.detached;
            let app = session.state.current_manifest();
            let browsing = session.state.browsing();
            refresh.spawn(async move {
                let extra = async {
                    let name = browsing?;
                    let index = native::paired_index(&config, &name).await;
                    Some((name, index))
                };
                tokio::join!(engine.refresh(&config, detached, app), extra)
            });
        }
    }
    listener.abort();
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::backend::TestBackend;

    #[test]
    fn grapheme_input_preserves_multilingual_and_zwj_emoji() {
        let mut buf = GraphemeInput::default();
        // Mixed Latin + combining accent + CJK + ZWJ family emoji
        for s in ["a", "e\u{0301}", "中", "👨‍👩‍👧‍👦", "🇺🇸"] {
            buf.insert_str(s);
        }
        assert_eq!(buf.text, "ae\u{0301}中👨‍👩‍👧‍👦🇺🇸");
        assert_eq!(buf.cursor, 5);

        // One backspace deletes the whole flag cluster, not half a regional indicator
        buf.backspace();
        assert_eq!(buf.text, "ae\u{0301}中👨‍👩‍👧‍👦");
        // Next backspace deletes the whole ZWJ family emoji cluster
        buf.backspace();
        assert_eq!(buf.text, "ae\u{0301}中");
        // Next backspace deletes CJK char
        buf.backspace();
        assert_eq!(buf.text, "ae\u{0301}");
        // Next backspace deletes e + combining acute together as one grapheme
        buf.backspace();
        assert_eq!(buf.text, "a");
    }

    #[test]
    fn tui_renders_cleanly_at_ordinary_and_narrow_widths() {
        let state = TuiState::new();
        for (w, h) in [(120, 32), (60, 20)] {
            let backend = TestBackend::new(w, h);
            let mut term = Terminal::new(backend).unwrap();
            term.draw(|f| render_tui(f, &state)).unwrap();
            let buf = term.backend().buffer();
            let content: String = buf.content().iter().map(|c| c.symbol()).collect();
            assert!(content.contains("LINK"));
        }
    }
}
