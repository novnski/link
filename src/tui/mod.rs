pub(crate) mod backend;
mod connections;
use crate::db::{AppRecord, ToolCallRecord};
use crate::engine::{
    LinkEngine, PendingSummary, ResumeResponse, current_phys_footprint_kb, current_rss_kb,
};
use crate::runtime::DiscoveredTool;
use crate::schema::{first_line_summary, render_search_input, render_tool_signature};
use backend::Backend;
use crossterm::{
    event::{self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers},
    execute,
    terminal::{EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode},
};
use ratatui::{
    Frame, Terminal,
    backend::CrosstermBackend,
    layout::{Constraint, Direction, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Clear, List, ListItem, ListState, Paragraph, Tabs, Wrap},
};
use serde_json::{Value, json};
use std::io;
use std::time::Duration;
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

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
        self.cursor += s.graphemes(true).count();
    }

    pub fn insert_char(&mut self, c: char) {
        let byte_idx = self.cursor_byte_index();
        let before_count = self.text.graphemes(true).count();
        self.text.insert(byte_idx, c);
        let after_count = self.text.graphemes(true).count();
        // If `c` combined into the preceding grapheme (e.g. combining mark or ZWJ),
        // grapheme count stays the same; otherwise advance cursor by delta.
        self.cursor += after_count.saturating_sub(before_count);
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
        UnicodeWidthStr::width(&self.text[..byte_idx]) as u16
    }

    fn cursor_byte_index(&self) -> usize {
        self.text
            .grapheme_indices(true)
            .nth(self.cursor)
            .map(|(i, _)| i)
            .unwrap_or(self.text.len())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tab {
    Apps,
    Playground,
    Accounts,
    Approvals,
    Activity,
    Connections,
}

impl Tab {
    const ALL: [Tab; 6] = [
        Tab::Apps,
        Tab::Playground,
        Tab::Accounts,
        Tab::Approvals,
        Tab::Activity,
        Tab::Connections,
    ];

    fn title(self) -> &'static str {
        match self {
            Tab::Connections => "6 Connections",
            Tab::Apps => "1 Apps & Tools",
            Tab::Playground => "2 Execute",
            Tab::Accounts => "3 Accounts",
            Tab::Approvals => "4 Approvals",
            Tab::Activity => "5 Activity",
        }
    }

    fn index(self) -> usize {
        match self {
            Tab::Connections => 5,
            Tab::Apps => 0,
            Tab::Playground => 1,
            Tab::Accounts => 2,
            Tab::Approvals => 3,
            Tab::Activity => 4,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FocusMode {
    Normal,
    SearchInput,
    PlaygroundInput,
    ConfirmDeleteApp,
    ConfirmDeleteAccount,
}

pub struct TuiState {
    browser: connections::Browser,
    remote: bool,
    paired: Option<String>,
    revision: String,
    loaded_tools: Option<(String, Vec<DiscoveredTool>)>,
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

impl Default for TuiState {
    fn default() -> Self {
        Self::new()
    }
}

impl TuiState {
    pub fn new() -> Self {
        Self {
            browser: connections::Browser::new(),
            remote: false,
            paired: None,
            revision: String::new(),
            loaded_tools: None,
            tab: Tab::Apps,
            focus: FocusMode::Normal,
            show_help: false,
            apps: Vec::new(),
            selected_app: 0,
            selected_app_tools: Vec::new(),
            selected_tool: 0,
            search: GraphemeInput::default(),
            playground: GraphemeInput::new("return await tools.link.status.get({})"),
            playground_output:
                "Press 'e' or Enter to edit code, Ctrl+R to execute in QuickJS code mode."
                    .to_string(),
            playground_scroll: 0,
            accounts: Vec::new(),
            selected_account: 0,
            approvals: Vec::new(),
            selected_approval: 0,
            activity: Vec::new(),
            selected_activity: 0,
            status_msg: "Ready".to_string(),
            total_tools: 0,
            rss_kb: current_phys_footprint_kb().unwrap_or_else(current_rss_kb),
        }
    }

    pub async fn refresh(&mut self, engine: &LinkEngine) {
        self.sync(&Backend::Local(Box::new(engine.clone()))).await;
    }
    async fn sync(&mut self, engine: &Backend) {
        match engine.snapshot().await {
            Ok(snapshot) => {
                self.remote = matches!(engine, Backend::Remote { .. });
                self.apps = snapshot.apps;
                self.accounts = snapshot.accounts;
                self.revision = snapshot.revision;
                self.approvals = snapshot.pending;
                self.activity = snapshot.activity;
                self.rss_kb = snapshot.memory;
                self.total_tools = snapshot
                    .servers
                    .iter()
                    .map(|v| v["toolCount"].as_u64().unwrap_or_default() as usize)
                    .sum();
                self.browser.update(snapshot.servers);
                self.selected_app = self.selected_app.min(self.apps.len().saturating_sub(1));
                self.selected_account = self
                    .selected_account
                    .min(self.accounts.len().saturating_sub(1));
                self.selected_approval = self
                    .selected_approval
                    .min(self.approvals.len().saturating_sub(1));
                self.selected_activity = self
                    .selected_activity
                    .min(self.activity.len().saturating_sub(1));
                self.loaded_tools = None;
                if self.tab == Tab::Apps {
                    self.refresh_selected_app_tools(engine).await;
                }
            }
            Err(err) => self.status_msg = err,
        }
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

pub async fn run_tui(engine: LinkEngine) -> Result<(), String> {
    run(Backend::Local(Box::new(engine)), None).await
}
pub async fn run_client(config: &crate::config::Config, url: String) -> Result<(), String> {
    run(
        Backend::remote(config, url).await?,
        config
            .remote
            .as_ref()
            .map(|r| format!("{} / {} · {}", r.name, r.profile, r.url)),
    )
    .await
}
struct TerminalGuard;
impl Drop for TerminalGuard {
    fn drop(&mut self) {
        let _ = disable_raw_mode();
        let _ = execute!(io::stdout(), LeaveAlternateScreen, crossterm::cursor::Show);
    }
}
async fn run(engine: Backend, paired: Option<String>) -> Result<(), String> {
    enable_raw_mode().map_err(|e| e.to_string())?;
    let _guard = TerminalGuard;
    let mut stdout = io::stdout();
    execute!(stdout, EnterAlternateScreen).map_err(|e| e.to_string())?;
    let mut terminal = Terminal::new(CrosstermBackend::new(stdout)).map_err(|e| e.to_string())?;
    let mut state = TuiState {
        paired,
        tab: Tab::Connections,
        ..TuiState::new()
    };
    state.sync(&engine).await;
    if (state.paired.is_some() || state.browser.servers.is_empty()) && !state.revision.is_empty() {
        state.tab = Tab::Apps;
        state.refresh_selected_app_tools(&engine).await;
    }
    let (tx, mut event_rx) = tokio::sync::mpsc::channel(48);
    std::thread::spawn(move || {
        loop {
            let ev = event::read();
            let failed = ev.is_err();
            if tx.blocking_send(ev).is_err() || failed {
                break;
            }
        }
    });
    let (changed, mut changes) = tokio::sync::mpsc::channel(1);
    let watch = engine.clone();
    let mut rev = state.revision.clone();
    let listener = tokio::spawn(async move {
        loop {
            match watch.watch(&rev).await {
                Ok(false) => continue,
                Err(_) => tokio::time::sleep(Duration::from_secs(3)).await,
                Ok(true) => {}
            }
            let (response, rx) = tokio::sync::oneshot::channel::<String>();
            if changed.send(response).await.is_err() {
                break;
            }
            let Ok(next) = rx.await else { break };
            if rev == next {
                tokio::time::sleep(Duration::from_secs(2)).await;
            }
            rev = next;
        }
    });
    let mut interval = tokio::time::interval(Duration::from_secs(3));
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        terminal
            .draw(|f| render_tui(f, &state))
            .map_err(|e| e.to_string())?;
        tokio::select! {
            next=event_rx.recv()=>{
                match next.ok_or("Terminal input closed")?.map_err(|e|e.to_string())?{
                    Event::Key(key) if key.kind==KeyEventKind::Press=>{
                        let old=state.tab;
                        if handle_key(key,&engine,&mut state).await {break}
                        if state.tab!=old{
                            if state.tab==Tab::Apps{state.refresh_selected_app_tools(&engine).await;}
                            else {state.sync(&engine).await;}
                        }
                    }
                    Event::Resize(_,_)=>{},
                    _=>{}
                }
            }
            Some(response)=changes.recv()=>{
                if state.focus==FocusMode::Normal && state.browser.access.is_none() {
                    state.sync(&engine).await;
                }
                let _=response.send(state.revision.clone());
            }
            Some(message)=state.browser.results.recv()=>{
                state.browser.busy=false;state.status_msg=message;state.sync(&engine).await;
            }
            _=interval.tick(), if matches!(state.tab,Tab::Approvals|Tab::Activity)&&state.focus==FocusMode::Normal=>{
                state.sync(&engine).await;
            }
        }
    }
    listener.abort();
    Ok(())
}

async fn handle_key(key: KeyEvent, engine: &Backend, state: &mut TuiState) -> bool {
    // Global Ctrl+C always exits cleanly
    if key.code == KeyCode::Char('c') && key.modifiers.contains(KeyModifiers::CONTROL) {
        return true;
    }

    if state.show_help {
        if matches!(key.code, KeyCode::Esc | KeyCode::Char('?')) {
            state.show_help = false;
        }
        return key.code == KeyCode::Char('q');
    }
    if state.tab == Tab::Connections
        && state
            .browser
            .handle(key, engine, state.paired.is_some(), &mut state.status_msg)
            .await
    {
        return false;
    }
    match state.focus {
        FocusMode::ConfirmDeleteApp => {
            match key.code {
                KeyCode::Char('y') | KeyCode::Char('Y') => {
                    if let Some(app) = state.apps.get(state.selected_app).cloned() {
                        match engine.delete_app(&app.id).await {
                            Ok(_) => {
                                state.status_msg = format!("Deleted app '{}'", app.slug);
                                state.sync(engine).await;
                            }
                            Err(e) => state.status_msg = format!("Delete failed: {e}"),
                        }
                    }
                    state.focus = FocusMode::Normal;
                }
                KeyCode::Char('n') | KeyCode::Char('N') | KeyCode::Esc => {
                    state.status_msg = "Delete cancelled".to_string();
                    state.focus = FocusMode::Normal;
                }
                _ => {}
            }
            return false;
        }
        FocusMode::ConfirmDeleteAccount => {
            match key.code {
                KeyCode::Char('y') | KeyCode::Char('Y') => {
                    if let Some(acc) = state.accounts.get(state.selected_account).cloned()
                        && let Some(id) = acc["id"].as_str()
                    {
                        match engine.delete_account(id).await {
                            Ok(_) => {
                                state.status_msg = format!("Deleted account '{id}'");
                                state.sync(engine).await;
                            }
                            Err(e) => state.status_msg = format!("Delete failed: {e}"),
                        }
                    }
                    state.focus = FocusMode::Normal;
                }
                KeyCode::Char('n') | KeyCode::Char('N') | KeyCode::Esc => {
                    state.status_msg = "Delete cancelled".to_string();
                    state.focus = FocusMode::Normal;
                }
                _ => {}
            }
            return false;
        }
        FocusMode::SearchInput => {
            match key.code {
                KeyCode::Esc | KeyCode::Enter => {
                    state.focus = FocusMode::Normal;
                }
                KeyCode::Backspace => {
                    state.search.backspace();
                    state.refresh_selected_app_tools(engine).await;
                }
                KeyCode::Delete => {
                    state.search.delete();
                    state.refresh_selected_app_tools(engine).await;
                }
                KeyCode::Left => state.search.move_left(),
                KeyCode::Right => state.search.move_right(),
                KeyCode::Home => state.search.move_home(),
                KeyCode::End => state.search.move_end(),
                KeyCode::Char(c) => {
                    state.search.insert_char(c);
                    state.refresh_selected_app_tools(engine).await;
                }
                _ => {}
            }
            return false;
        }
        FocusMode::PlaygroundInput => {
            if key.code == KeyCode::Char('r') && key.modifiers.contains(KeyModifiers::CONTROL) {
                run_playground(engine, state).await;
                return false;
            }
            match key.code {
                KeyCode::Esc => state.focus = FocusMode::Normal,
                KeyCode::Enter => {
                    run_playground(engine, state).await;
                }
                KeyCode::Backspace => state.playground.backspace(),
                KeyCode::Delete => state.playground.delete(),
                KeyCode::Left => state.playground.move_left(),
                KeyCode::Right => state.playground.move_right(),
                KeyCode::Home => state.playground.move_home(),
                KeyCode::End => state.playground.move_end(),
                KeyCode::Char('u') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                    state.playground.clear();
                }
                KeyCode::Char(c) => state.playground.insert_char(c),
                _ => {}
            }
            return false;
        }
        FocusMode::Normal => {}
    }

    match key.code {
        KeyCode::Char('q') => return true,
        KeyCode::Char('?') => state.show_help = !state.show_help,
        KeyCode::Esc => state.show_help = false,
        KeyCode::Char('6') => state.tab = Tab::Connections,
        KeyCode::Char('1') => state.tab = Tab::Apps,
        KeyCode::Char('2') => state.tab = Tab::Playground,
        KeyCode::Char('3') => state.tab = Tab::Accounts,
        KeyCode::Char('4') => state.tab = Tab::Approvals,
        KeyCode::Char('5') => state.tab = Tab::Activity,
        KeyCode::Tab => {
            let next = (state.tab.index() + 1) % Tab::ALL.len();
            state.tab = Tab::ALL[next];
        }
        KeyCode::BackTab => {
            let prev = (state.tab.index() + Tab::ALL.len() - 1) % Tab::ALL.len();
            state.tab = Tab::ALL[prev];
        }
        KeyCode::Char('r') if key.modifiers.contains(KeyModifiers::CONTROL) => {
            if state.tab == Tab::Playground {
                run_playground(engine, state).await;
            }
        }
        KeyCode::Char('r') => {
            state.status_msg = "Reloaded".to_string();
            state.sync(engine).await;
        }
        _ => match state.tab {
            Tab::Connections => {}
            Tab::Apps => match key.code {
                KeyCode::Char('/') => {
                    state.focus = FocusMode::SearchInput;
                }
                KeyCode::Up | KeyCode::Char('k') => {
                    if state.selected_app > 0 {
                        state.selected_app -= 1;
                        state.refresh_selected_app_tools(engine).await;
                    }
                }
                KeyCode::Down | KeyCode::Char('j') => {
                    if state.selected_app + 1 < state.apps.len() {
                        state.selected_app += 1;
                        state.refresh_selected_app_tools(engine).await;
                    }
                }
                KeyCode::Char('[') => {
                    state.selected_tool = state.selected_tool.saturating_sub(1);
                }
                KeyCode::Char(']') => {
                    if state.selected_tool + 1 < state.selected_app_tools.len() {
                        state.selected_tool += 1;
                    }
                }
                KeyCode::Char('d') if state.paired.is_none() => {
                    if let Some(app) = state.apps.get(state.selected_app) {
                        if app.kind == "builtin" {
                            state.status_msg = "Built-in 'link' app cannot be deleted".to_string();
                        } else {
                            state.focus = FocusMode::ConfirmDeleteApp;
                        }
                    }
                }
                KeyCode::Enter => {
                    if let (Some(app), Some(tool)) = (
                        state.apps.get(state.selected_app),
                        state.selected_app_tools.get(state.selected_tool),
                    ) {
                        state.playground = GraphemeInput::new(format!(
                            "return await tools.{}.{}({{}})",
                            app.slug, tool.name
                        ));
                        state.tab = Tab::Playground;
                        state.focus = FocusMode::PlaygroundInput;
                        state.status_msg =
                            format!("Loaded tools.{}.{} into Execute", app.slug, tool.name);
                    }
                }
                _ => {}
            },
            Tab::Playground => match key.code {
                KeyCode::Char('e') | KeyCode::Enter => {
                    state.focus = FocusMode::PlaygroundInput;
                }
                KeyCode::Char('x') => {
                    run_playground(engine, state).await;
                }
                KeyCode::Up | KeyCode::Char('k') => {
                    state.playground_scroll = state.playground_scroll.saturating_sub(1);
                }
                KeyCode::Down | KeyCode::Char('j') => {
                    state.playground_scroll = state.playground_scroll.saturating_add(1);
                }
                KeyCode::PageUp => {
                    state.playground_scroll = state.playground_scroll.saturating_sub(10);
                }
                KeyCode::PageDown => {
                    state.playground_scroll = state.playground_scroll.saturating_add(10);
                }
                _ => {}
            },
            Tab::Accounts => match key.code {
                KeyCode::Up | KeyCode::Char('k') => {
                    state.selected_account = state.selected_account.saturating_sub(1);
                }
                KeyCode::Down | KeyCode::Char('j')
                    if state.selected_account + 1 < state.accounts.len() =>
                {
                    state.selected_account += 1;
                }
                KeyCode::Char('d') if !state.accounts.is_empty() => {
                    state.focus = FocusMode::ConfirmDeleteAccount;
                }
                _ => {}
            },
            Tab::Approvals => match key.code {
                KeyCode::Up | KeyCode::Char('k') => {
                    state.selected_approval = state.selected_approval.saturating_sub(1);
                }
                KeyCode::Down | KeyCode::Char('j') => {
                    if state.selected_approval + 1 < state.approvals.len() {
                        state.selected_approval += 1;
                    }
                }
                KeyCode::Char('c') => {
                    state.status_msg = match engine.clear_grants().await {
                        Ok(_) => "Session approvals cleared".into(),
                        Err(e) => e,
                    };
                }
                KeyCode::Char(mode @ ('a' | 's' | 'w')) => {
                    let scope = match mode {
                        's' => "session",
                        'w' => "always",
                        _ => "once",
                    };
                    if let Some(p) = state.approvals.get(state.selected_approval).cloned() {
                        let res = engine
                            .decide(
                                &p.request_id,
                                ResumeResponse {
                                    action: "accept".into(),
                                    content: Some(json!({})),
                                },
                                scope,
                            )
                            .await;
                        state.status_msg = match res {
                            Ok(_) => format!("Approved {} · {scope}", p.request_id),
                            Err(e) => format!("Error: {e}"),
                        };
                        state.sync(engine).await;
                    }
                }
                KeyCode::Char('x') => {
                    if let Some(p) = state.approvals.get(state.selected_approval).cloned() {
                        let res = engine
                            .decide(
                                &p.request_id,
                                ResumeResponse {
                                    action: "decline".into(),
                                    content: None,
                                },
                                "once",
                            )
                            .await;
                        state.status_msg = match res {
                            Ok(_) => format!("Declined {}", p.request_id),
                            Err(e) => e,
                        };
                        state.sync(engine).await;
                    }
                }
                _ => {}
            },
            Tab::Activity => match key.code {
                KeyCode::Up | KeyCode::Char('k') => {
                    state.selected_activity = state.selected_activity.saturating_sub(1);
                }
                KeyCode::Down | KeyCode::Char('j')
                    if state.selected_activity + 1 < state.activity.len() =>
                {
                    state.selected_activity += 1;
                }
                _ => {}
            },
        },
    }
    false
}

async fn run_playground(engine: &Backend, state: &mut TuiState) {
    let code = state.playground.text.clone();
    state.status_msg = "Executing...".to_string();
    match engine.mcp_execute(code).await {
        Ok(val) => {
            state.playground_output =
                serde_json::to_string_pretty(&val).unwrap_or_else(|_| val.to_string());
            state.playground_scroll = 0;
            state.status_msg = "Execution completed".to_string();
            state.sync(engine).await;
        }
        Err(e) => {
            state.playground_output = format!("Error: {e}");
            state.playground_scroll = 0;
            state.status_msg = "Execution failed".to_string();
        }
    }
}

pub fn render_tui(frame: &mut Frame, state: &TuiState) {
    let area = frame.area();
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(3), // Header & tabs
            Constraint::Min(6),    // Body
            Constraint::Length(1), // Footer status bar
        ])
        .split(area);

    render_header(frame, chunks[0], state);

    match state.tab {
        Tab::Connections => {
            state
                .browser
                .draw(frame, chunks[1], state.remote, state.paired.is_some())
        }
        Tab::Apps => render_apps_tab(frame, chunks[1], state),
        Tab::Playground => render_playground_tab(frame, chunks[1], state),
        Tab::Accounts => render_accounts_tab(frame, chunks[1], state),
        Tab::Approvals => render_approvals_tab(frame, chunks[1], state),
        Tab::Activity => render_activity_tab(frame, chunks[1], state),
    }

    render_footer(frame, chunks[2], state);

    if state.focus == FocusMode::ConfirmDeleteApp || state.focus == FocusMode::ConfirmDeleteAccount
    {
        render_confirm_delete_modal(frame, area, state);
    } else if state.show_help {
        render_help_modal(frame, area);
    }
}

fn render_header(frame: &mut Frame, area: Rect, state: &TuiState) {
    let rss_mb = (state.rss_kb as f64) / 1024.0;
    let titles: Vec<Line> = Tab::ALL
        .iter()
        .map(|t| {
            let label = if area.width < 94 {
                if *t == state.tab {
                    t.title().to_owned()
                } else {
                    (t.index() + 1).to_string()
                }
            } else if *t == Tab::Approvals && !state.approvals.is_empty() {
                format!("4 Approvals ({})", state.approvals.len())
            } else {
                t.title().to_string()
            };
            Line::from(label)
        })
        .collect();

    let header_title = if let Some(label) = &state.paired {
        format!(
            " LINK v{}  ·  Gateway {label}  ·  {} visible apps ",
            env!("CARGO_PKG_VERSION"),
            state.apps.len()
        )
    } else {
        format!(
            " LINK v{}  ·  {} {:.2} MiB  ·  {} apps · {} saved tools · {} accounts ",
            env!("CARGO_PKG_VERSION"),
            if state.remote { "Gateway" } else { "Local" },
            rss_mb,
            state.apps.len(),
            state.total_tools,
            state.accounts.len()
        )
    };

    let tabs = Tabs::new(titles)
        .block(
            Block::default().borders(Borders::ALL).title(Span::styled(
                header_title,
                Style::default()
                    .fg(Color::Cyan)
                    .add_modifier(Modifier::BOLD),
            )),
        )
        .select(state.tab.index())
        .style(Style::default().fg(Color::Gray))
        .highlight_style(
            Style::default()
                .fg(Color::Black)
                .bg(Color::Cyan)
                .add_modifier(Modifier::BOLD),
        );
    frame.render_widget(tabs, area);
}

fn render_apps_tab(frame: &mut Frame, area: Rect, state: &TuiState) {
    let narrow = area.width < 84;
    let panes = Layout::default()
        .direction(if narrow {
            Direction::Vertical
        } else {
            Direction::Horizontal
        })
        .constraints(if narrow {
            [Constraint::Percentage(40), Constraint::Percentage(60)]
        } else {
            [Constraint::Length(30), Constraint::Min(30)]
        })
        .split(area);

    // Left: Apps list
    let items: Vec<ListItem> = state
        .apps
        .iter()
        .map(|a| {
            let badge = match a.kind.as_str() {
                "builtin" => "sys",
                "script" => "ts ",
                "mcp" => "mcp",
                "openapi" => "api",
                "graphql" => "gql",
                _ => "app",
            };
            ListItem::new(Line::from(vec![
                Span::styled(format!("[{badge}] "), Style::default().fg(Color::DarkGray)),
                Span::raw(&a.slug),
            ]))
        })
        .collect();

    let mut list_state = ListState::default();
    if !state.apps.is_empty() {
        list_state.select(Some(state.selected_app));
    }
    let apps_list = List::new(items)
        .block(
            Block::default()
                .borders(Borders::ALL)
                .title(if state.paired.is_none() {
                    " Apps (j/k select, d delete) "
                } else {
                    " Apps (j/k select) "
                }),
        )
        .highlight_style(
            Style::default()
                .bg(Color::DarkGray)
                .fg(Color::White)
                .add_modifier(Modifier::BOLD),
        );
    frame.render_stateful_widget(apps_list, panes[0], &mut list_state);

    // Right: Search bar + Tools list + Signature detail
    let right_chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(3),
            Constraint::Min(5),
            Constraint::Length(6),
        ])
        .split(panes[1]);

    let search_style = if state.focus == FocusMode::SearchInput {
        Style::default().fg(Color::Yellow)
    } else {
        Style::default().fg(Color::Gray)
    };
    let search_box = Paragraph::new(state.search.text.as_str()).block(
        Block::default()
            .borders(Borders::ALL)
            .border_style(search_style)
            .title(" Filter tools (/) "),
    );
    frame.render_widget(search_box, right_chunks[0]);
    if state.focus == FocusMode::SearchInput {
        let cx = (right_chunks[0].x + 1 + state.search.cursor_display_width())
            .min(right_chunks[0].x + right_chunks[0].width.saturating_sub(2));
        frame.set_cursor_position((cx, right_chunks[0].y + 1));
    }

    let app_slug = state
        .apps
        .get(state.selected_app)
        .map(|a| a.slug.as_str())
        .unwrap_or("link");

    let tool_items: Vec<ListItem> = state
        .selected_app_tools
        .iter()
        .map(|t| {
            let (in_ts, _) = render_search_input(&t.input_schema, 48);
            let desc = first_line_summary(&t.description, 60);
            ListItem::new(Line::from(vec![
                Span::styled(
                    format!("tools.{app_slug}.{}", t.name),
                    Style::default().fg(Color::Green),
                ),
                Span::styled(format!(" ({in_ts}) "), Style::default().fg(Color::DarkGray)),
                Span::raw(desc),
            ]))
        })
        .collect();
    let mut tstate = ListState::default();
    if !state.selected_app_tools.is_empty() {
        tstate.select(Some(state.selected_tool));
    }
    let tools_list = List::new(tool_items)
        .block(Block::default().borders(Borders::ALL).title(format!(
            " Tools ({}) — [/] select, Enter run in Execute ",
            state.selected_app_tools.len()
        )))
        .highlight_style(Style::default().bg(Color::Blue).fg(Color::White));
    frame.render_stateful_widget(tools_list, right_chunks[1], &mut tstate);

    let detail_text = if let Some(t) = state.selected_app_tools.get(state.selected_tool) {
        let sig = render_tool_signature(
            &format!("tools.{app_slug}.{}", t.name),
            &t.input_schema,
            t.output_schema.as_ref(),
        );
        format!("{sig}\n\n{}", t.description)
    } else {
        "No tools match the current filter.".to_string()
    };
    let detail = Paragraph::new(detail_text).wrap(Wrap { trim: true }).block(
        Block::default()
            .borders(Borders::ALL)
            .title(" Tool Signature "),
    );
    frame.render_widget(detail, right_chunks[2]);
}

fn render_playground_tab(frame: &mut Frame, area: Rect, state: &TuiState) {
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Length(4), Constraint::Min(6)])
        .split(area);

    let border_style = if state.focus == FocusMode::PlaygroundInput {
        Style::default().fg(Color::Yellow)
    } else {
        Style::default().fg(Color::Gray)
    };
    let input = Paragraph::new(state.playground.text.as_str())
        .wrap(Wrap { trim: false })
        .block(
            Block::default()
                .borders(Borders::ALL)
                .border_style(border_style)
                .title(" Code Mode JS (e edit, Enter / Ctrl+R execute, Esc normal) "),
        );
    frame.render_widget(input, chunks[0]);
    if state.focus == FocusMode::PlaygroundInput {
        let cx = (chunks[0].x + 1 + state.playground.cursor_display_width())
            .min(chunks[0].x + chunks[0].width.saturating_sub(2));
        frame.set_cursor_position((cx, chunks[0].y + 1));
    }

    let output = Paragraph::new(state.playground_output.as_str())
        .scroll((state.playground_scroll, 0))
        .wrap(Wrap { trim: false })
        .block(
            Block::default()
                .borders(Borders::ALL)
                .title(" Output (j/k or PgUp/PgDn scroll) "),
        );
    frame.render_widget(output, chunks[1]);
}

fn render_accounts_tab(frame: &mut Frame, area: Rect, state: &TuiState) {
    let items: Vec<ListItem> = if state.accounts.is_empty() {
        vec![ListItem::new(
            "No saved accounts yet. Add one via: mlink accounts add --provider <prv_...> --label \"My Key\" --fields '{\"token\":\"...\"}'",
        )]
    } else {
        state
            .accounts
            .iter()
            .map(|a| {
                let id = a["id"].as_str().unwrap_or("");
                let label = a["label"].as_str().unwrap_or("");
                let prov = a["provider"].as_str().unwrap_or("");
                let method = a["method"].as_str().unwrap_or("");
                ListItem::new(Line::from(vec![
                    Span::styled(format!("{id}  "), Style::default().fg(Color::Cyan)),
                    Span::styled(
                        format!("{label}  "),
                        Style::default().add_modifier(Modifier::BOLD),
                    ),
                    Span::styled(
                        format!("({prov} · {method})"),
                        Style::default().fg(Color::DarkGray),
                    ),
                ]))
            })
            .collect()
    };
    let mut ls = ListState::default();
    if !state.accounts.is_empty() {
        ls.select(Some(state.selected_account));
    }
    let list = List::new(items)
        .block(
            Block::default()
                .borders(Borders::ALL)
                .title(" Encrypted Downstream Accounts (secrets redacted) "),
        )
        .highlight_style(Style::default().bg(Color::DarkGray));
    frame.render_stateful_widget(list, area, &mut ls);
}

fn render_approvals_tab(frame: &mut Frame, area: Rect, state: &TuiState) {
    let items: Vec<ListItem> = if state.approvals.is_empty() {
        vec![ListItem::new("No pending approvals or input requests.")]
    } else {
        state
            .approvals
            .iter()
            .map(|p| {
                ListItem::new(Line::from(vec![
                    Span::styled(
                        format!("[{}] ", p.request_id),
                        Style::default().fg(Color::Yellow),
                    ),
                    Span::raw(format!("{} :: {} — {}", p.app, p.tool, p.message)),
                ]))
            })
            .collect()
    };
    let mut ls = ListState::default();
    if !state.approvals.is_empty() {
        ls.select(Some(state.selected_approval));
    }
    let list = List::new(items)
        .block(
            Block::default()
                .borders(Borders::ALL)
                .title(" Approvals · a once · s session (1h) · w always · x decline · c clear "),
        )
        .highlight_style(Style::default().bg(Color::DarkGray));
    frame.render_stateful_widget(list, area, &mut ls);
}

fn render_activity_tab(frame: &mut Frame, area: Rect, state: &TuiState) {
    let items: Vec<ListItem> = if state.activity.is_empty() {
        vec![ListItem::new("No tool calls recorded yet.")]
    } else {
        state
            .activity
            .iter()
            .map(|c| {
                let color = match c.outcome.as_str() {
                    "success" => Color::Green,
                    "awaiting-approval" => Color::Yellow,
                    _ => Color::Red,
                };
                let ts = c.created_at.get(11..19).unwrap_or(&c.created_at);
                ListItem::new(Line::from(vec![
                    Span::styled(format!("{ts} "), Style::default().fg(Color::DarkGray)),
                    Span::styled(format!("[{:7}] ", c.outcome), Style::default().fg(color)),
                    Span::raw(format!("tools.{}.{} ", c.app_slug, c.tool)),
                    Span::styled(
                        format!("({}ms)", c.duration_ms),
                        Style::default().fg(Color::DarkGray),
                    ),
                ]))
            })
            .collect()
    };
    let mut ls = ListState::default();
    if !state.activity.is_empty() {
        ls.select(Some(state.selected_activity));
    }
    let list = List::new(items)
        .block(
            Block::default()
                .borders(Borders::ALL)
                .title(" Recent Tool Calls (r refresh) "),
        )
        .highlight_style(Style::default().bg(Color::DarkGray));
    frame.render_stateful_widget(list, area, &mut ls);
}

fn render_footer(frame: &mut Frame, area: Rect, state: &TuiState) {
    if state.tab == Tab::Connections {
        frame.render_widget(
            Paragraph::new(format!(" {}   ·   ? help   ·   q quit", state.status_msg))
                .style(Style::default().fg(Color::Cyan)),
            area,
        );
        return;
    }
    let footer = Paragraph::new(Line::from(vec![
        Span::styled(
            " 1-6 tabs · Tab next · / filter · r refresh · ? help · q quit ",
            Style::default().fg(Color::DarkGray),
        ),
        Span::styled(
            format!(" | {} ", state.status_msg),
            Style::default().fg(Color::Cyan),
        ),
    ]));
    frame.render_widget(footer, area);
}

fn render_confirm_delete_modal(frame: &mut Frame, area: Rect, state: &TuiState) {
    let prompt = if state.focus == FocusMode::ConfirmDeleteAccount {
        let id = state
            .accounts
            .get(state.selected_account)
            .and_then(|a| a["id"].as_str())
            .unwrap_or("?");
        format!(
            "Delete encrypted account '{id}' and unlink it from all apps?\n\nPress [y] to confirm or [n] / Esc to cancel."
        )
    } else {
        let slug = state
            .apps
            .get(state.selected_app)
            .map(|a| a.slug.as_str())
            .unwrap_or("?");
        format!(
            "Delete app '{slug}' and all its deployments?\n\nPress [y] to confirm or [n] / Esc to cancel."
        )
    };
    let modal = centered_rect(58, 7, area);
    frame.render_widget(Clear, modal);
    let p = Paragraph::new(prompt).wrap(Wrap { trim: true }).block(
        Block::default()
            .borders(Borders::ALL)
            .border_style(Style::default().fg(Color::Red))
            .title(" Confirm Delete "),
    );
    frame.render_widget(p, modal);
}

fn render_help_modal(frame: &mut Frame, area: Rect) {
    let modal = centered_rect(72, 19, area);
    frame.render_widget(Clear, modal);
    let help = "\
6              Connections · ←/→ switch panes · p edit access
f              Refresh selected connection's tools
a / b / x      Renew / browser sign-in / cancel pending sign-in
1-5 / Tab      Apps, Execute, Accounts, Approvals, Activity
j/k or Up/Down Move selection
/              Filter tools in selected app
[ / ]          Select tool in Apps tab
Enter          Load selected tool into Execute playground
e / Ctrl+R     Edit / Execute JS code mode program
a / x          Approve / Decline selected pending approval
d              Delete selected app (asks confirmation)
r              Refresh live state & RSS memory
q / Ctrl+C     Quit cleanly";
    let p = Paragraph::new(help).wrap(Wrap { trim: false }).block(
        Block::default()
            .borders(Borders::ALL)
            .border_style(Style::default().fg(Color::Cyan))
            .title(" Link Keybindings (Esc or ? to close) "),
    );
    frame.render_widget(p, modal);
}

fn centered_rect(width: u16, height: u16, r: Rect) -> Rect {
    let w = width.min(r.width.saturating_sub(2));
    let h = height.min(r.height.saturating_sub(2));
    Rect {
        x: r.x + (r.width.saturating_sub(w)) / 2,
        y: r.y + (r.height.saturating_sub(h)) / 2,
        width: w,
        height: h,
    }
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
