mod gateway;
#[cfg(feature = "window-bench")]
#[path = "../bench/journey.rs"]
mod journey;
#[cfg(target_os = "macos")]
mod macos;
mod model;
mod permissions;
mod surface;
mod view;

use async_channel::Sender;
use gateway::Update;
use gpui::{
    App, Bounds, ClipboardItem, Context, FocusHandle, KeyBinding, KeyDownEvent, Role, ScrollDelta,
    Window, WindowBounds, WindowOptions, actions, div, prelude::*, px, size,
};
use model::{Catalog, Description, Rule, Server};
use permissions::Editor;
use serde_json::json;
use std::time::Duration;
use unicode_segmentation::UnicodeSegmentation;
use view::{Layout, Rows};

actions!(
    link,
    [
        Close,
        Quit,
        Find,
        SelectAll,
        Paste,
        Reload,
        Discover,
        CopySelection,
        EditAccess,
        Workspace,
        Minimize,
        HideApp,
        FullScreen
    ]
);
const SHORTCUT: &str = if cfg!(target_os = "macos") {
    "⌘"
} else {
    "Ctrl "
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Target {
    Server(usize),
    Tool(usize, usize),
}
impl Target {
    fn server(self) -> usize {
        match self {
            Self::Server(i) | Self::Tool(i, _) => i,
        }
    }
    fn path(self, model: &Catalog) -> Option<&str> {
        let s = model.servers.get(self.server())?;
        match self {
            Self::Server(_) => Some(&s.address),
            Self::Tool(_, t) => Some(&s.tools.get(t)?.path),
        }
        .map(String::as_str)
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Command {
    Close,
    Hide,
    Zoom,
    Drag,
    Endpoint,
    Reload,
    Search,
    Clear,
    Problems,
    Select(Target),
    Access(Target),
    Copy(Target),
    Refresh(usize),
    Login(usize, bool),
    Actions(usize),
    Choose(usize),
    Ignore,
    Dismiss,
    Save,
    CopyDetails,
}
impl Command {
    fn window_control(self) -> bool {
        matches!(self, Self::Close | Self::Hide | Self::Zoom | Self::Drag)
    }
}
enum Overlay {
    Access(Editor),
    Actions {
        address: String,
        choice: usize,
    },
    Detail {
        path: String,
        content: Option<Description>,
        loading: bool,
        scroll: f32,
        limit: f32,
    },
}
struct Panel {
    focus: FocusHandle,
    tx: Sender<Update>,
    catalog: Catalog,
    online: bool,
    loaded: bool,
    query: String,
    cursor: usize,
    searching: bool,
    select_all: bool,
    attention: bool,
    expanded: Option<usize>,
    selected: Option<Target>,
    keyboard: bool,
    hover: Option<Command>,
    popup: Option<Overlay>,
    rows: Rows,
    scroll: f32,
    viewport: f32,
    message: String,
    toast: Option<gpui::Task<()>>,
    busy: Option<Command>,
}
impl Panel {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        #[cfg(feature = "window-bench")]
        journey::start(window, cx);
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        let (tx, rx) = async_channel::bounded(4);
        gateway::watch(tx.clone());
        cx.spawn(async move |this, cx| {
            while let Ok(update) = rx.recv().await {
                if this
                    .update(cx, |panel, cx| {
                        panel.receive(update, cx);
                        cx.notify()
                    })
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
        Self {
            focus,
            tx,
            catalog: Catalog::default(),
            online: false,
            loaded: false,
            query: String::new(),
            cursor: 0,
            searching: false,
            select_all: false,
            attention: false,
            expanded: None,
            selected: None,
            keyboard: false,
            hover: None,
            popup: None,
            rows: Rows::default(),
            scroll: 0.,
            viewport: 0.,
            message: String::new(),
            toast: None,
            busy: None,
        }
    }
    fn note(&mut self, message: impl Into<String>, cx: &mut Context<Self>) {
        self.message = message.into();
        self.toast = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_secs(4)).await;
            let _ = this.update(cx, |p, cx| {
                p.message.clear();
                cx.notify()
            });
        }));
    }
    fn receive(&mut self, update: Update, cx: &mut Context<Self>) {
        match update {
            Update::SignIn(url) => cx.open_url(&url),
            Update::Catalog(next) => {
                let previous = std::mem::replace(&mut self.catalog, next);
                self.online = true;
                self.loaded = true;
                if self.busy == Some(Command::Reload) {
                    self.busy = None;
                    self.note("Connections reloaded", cx);
                }
                if !gateway::paired()
                    && self.catalog.revision == previous.revision
                    && self.catalog.endpoint == previous.endpoint
                {
                    return;
                }
                self.expanded = self
                    .expanded
                    .and_then(|n| previous.servers.get(n))
                    .and_then(|s| self.server_index(&s.address));
                let selected = self.selected.and_then(|t| t.path(&previous));
                self.rebuild(false);
                self.selected = self
                    .rows
                    .targets()
                    .find(|t| t.path(&self.catalog) == selected)
                    .or(self.selected);
                self.hover = None;
                if let Some(old) = previous.servers.iter().find(|s| s.auth.pending())
                    && let Some(i) = self.server_index(&old.address)
                {
                    let a = &self.catalog.servers[i].auth;
                    if !a.pending() {
                        let status = a
                            .last_failure
                            .as_deref()
                            .map(|s| s.replace('_', " "))
                            .unwrap_or_else(|| "Sign-in complete".into());
                        self.note(format!("{} · {status}", old.label), cx);
                    }
                }
            }
            Update::Offline => {
                if gateway::paired() {
                    self.catalog = Catalog::default();
                    self.selected = None;
                    self.expanded = None;
                    self.rebuild(false);
                }
                self.online = false;
                self.loaded = true;
                self.busy = None;
                self.popup = None;
            }
            Update::Detail(path, result) => {
                if let Some(Overlay::Detail {
                    path: current,
                    content,
                    loading,
                    ..
                }) = &mut self.popup
                    && *current == path
                {
                    *content = result;
                    *loading = false;
                }
            }
            Update::Notice(msg) => {
                self.busy = None;
                self.note(msg, cx);
            }
        }
    }
    fn server_index(&self, address: &str) -> Option<usize> {
        self.catalog
            .servers
            .iter()
            .position(|s| s.address == address)
    }
    fn rebuild(&mut self, reset: bool) {
        self.rows = Rows::from_catalog(&self.catalog, &self.query, self.expanded, self.attention);
        if reset
            || self
                .selected
                .is_none_or(|s| !self.rows.targets().any(|t| t == s))
        {
            self.selected = self.rows.targets().next();
        }
        if reset {
            self.scroll = 0.;
            self.hover = None;
            if self.rows.tools == 1
                && !self.query.is_empty()
                && let Some(tool) = self.rows.targets().find(|t| matches!(t, Target::Tool(..)))
            {
                self.selected = Some(tool);
            }
        }
        self.scroll = self.scroll.min((self.rows.height - self.viewport).max(0.));
    }
    fn reveal(&mut self) {
        if let Some(row) = self.rows.items.iter().find(|r| r.target() == self.selected) {
            if row.top < self.scroll {
                self.scroll = row.top;
            }
            if row.top + row.height > self.scroll + self.viewport {
                self.scroll = row.top + row.height - self.viewport;
            }
            self.scroll = self.scroll.max(0.);
        }
    }
    fn scroll_by(&mut self, dy: f32) {
        if let Some(Overlay::Detail { scroll, limit, .. }) = &mut self.popup {
            *scroll = (*scroll + dy).clamp(0., *limit);
        } else if self.popup.is_none() {
            self.scroll = (self.scroll + dy).clamp(0., (self.rows.height - self.viewport).max(0.));
        }
        self.keyboard = false;
    }
    fn reset_filter(&mut self) {
        self.query.clear();
        self.cursor = 0;
        self.searching = false;
        self.select_all = false;
        self.rebuild(true);
    }
    fn edit(&mut self, chars: &str) {
        if self.popup.is_some() {
            return;
        }
        if !self.searching {
            self.cursor = self.query.len();
        }
        self.searching = true;
        if self.select_all {
            self.query.clear();
            self.cursor = 0;
            self.select_all = false
        }
        let available = 768usize.saturating_sub(self.query.len());
        let mut inserted = 0;
        for cluster in chars.graphemes(true) {
            if cluster.chars().any(char::is_control) {
                continue;
            }
            if inserted + cluster.len() > available {
                break;
            }
            self.query.insert_str(self.cursor, cluster);
            self.cursor += cluster.len();
            inserted += cluster.len();
        }
        // Retain a cluster boundary if the insertion joined with a neighbor.
        self.cursor = self
            .query
            .grapheme_indices(true)
            .map(|(i, _)| i)
            .find(|i| *i >= self.cursor)
            .unwrap_or(self.query.len());
        self.rebuild(true);
    }
    fn edit_key(&mut self, key: &str) {
        let previous = self.query[..self.cursor]
            .grapheme_indices(true)
            .next_back()
            .map(|(i, _)| i)
            .unwrap_or(0);
        let next = self.query[self.cursor..]
            .graphemes(true)
            .next()
            .map(|s| self.cursor + s.len())
            .unwrap_or(self.query.len());
        match key {
            "home" => self.cursor = 0,
            "end" => self.cursor = self.query.len(),
            "left" => self.cursor = if self.select_all { 0 } else { previous },
            "right" => {
                self.cursor = if self.select_all {
                    self.query.len()
                } else {
                    next
                }
            }
            "delete" | "backspace" => {
                if self.select_all {
                    self.query.clear();
                    self.cursor = 0
                } else if key == "delete" {
                    self.query.drain(self.cursor..next);
                } else {
                    self.query.drain(previous..self.cursor);
                    self.cursor = previous;
                }
                self.rebuild(true);
            }
            _ => {}
        }
        self.select_all = false;
    }
    fn show_tool(&mut self, path: String) {
        self.popup = Some(Overlay::Detail {
            path: path.clone(),
            content: None,
            loading: true,
            scroll: 0.,
            limit: 0.,
        });
        gateway::describe(self.tx.clone(), path);
    }
    fn select(&mut self, target: Target) {
        self.selected = Some(target);
        match target {
            Target::Server(n) => {
                self.expanded = (self.expanded != Some(n)).then_some(n);
                self.rebuild(false);
                self.reveal();
                if self.expanded.is_some()
                    && let Some(r) = self.rows.items.iter().find(|r| r.target() == Some(target))
                {
                    self.scroll = self
                        .scroll
                        .max((r.top + r.height + 104. - self.viewport).min(r.top))
                        .min((self.rows.height - self.viewport).max(0.));
                }
            }
            Target::Tool(..) => {
                if let Some(path) = target.path(&self.catalog) {
                    self.show_tool(path.to_owned());
                }
            }
        }
    }
    fn copy(&mut self, value: String, cx: &mut Context<Self>) {
        if !value.is_empty() {
            cx.write_to_clipboard(ClipboardItem::new_string(value));
            self.note("Copied to clipboard", cx);
        }
    }
    fn submit(
        &mut self,
        cmd: Command,
        op: &'static str,
        args: serde_json::Value,
        cx: &mut Context<Self>,
    ) {
        if self.busy.is_some() {
            self.note("Waiting for the current action", cx);
            return;
        }
        if !self.online {
            self.note("Waiting for the gateway", cx);
            return;
        }
        self.busy = Some(cmd);
        self.message.clear();
        self.popup = None;
        gateway::manage(self.tx.clone(), op, args);
    }
    fn perform(&mut self, cmd: Command, w: &mut Window, cx: &mut Context<Self>) {
        self.searching = cmd == Command::Search;
        self.select_all = false;
        self.keyboard = false;
        self.hover = None;
        match cmd {
            Command::Close => w.remove_window(),
            Command::Hide => w.minimize_window(),
            Command::Zoom => w.toggle_fullscreen(),
            Command::Drag | Command::Ignore => {}
            Command::Search => self.cursor = self.query.len(),
            Command::Endpoint => self.copy(self.catalog.endpoint.clone(), cx),
            Command::Reload if self.busy.is_none() => {
                self.busy = Some(cmd);
                gateway::reload(self.tx.clone());
            }
            Command::Reload => {}
            Command::Clear => self.reset_filter(),
            Command::Problems => {
                self.attention = !self.attention;
                self.rebuild(true);
            }
            Command::Select(t) => self.select(t),
            Command::Copy(t) => {
                if let Some(path) = t.path(&self.catalog) {
                    self.copy(path.to_owned(), cx)
                }
                if matches!(self.popup, Some(Overlay::Actions { .. })) {
                    self.popup = None
                }
            }
            Command::Access(_) | Command::Refresh(_) if gateway::paired() => {
                self.note("Use the gateway console to request changes", cx);
            }
            Command::Access(t) => {
                self.selected = Some(t);
                if self.online
                    && self.busy.is_none()
                    && let Some(editor) = Editor::new(t, &self.catalog)
                {
                    self.popup = Some(Overlay::Access(editor));
                }
            }
            Command::Actions(i) => {
                if let Some(s) = self.catalog.servers.get(i) {
                    self.selected = Some(Target::Server(i));
                    self.popup = Some(Overlay::Actions {
                        address: s.address.clone(),
                        choice: 0,
                    });
                }
            }
            Command::Login(i, force) => {
                let Some(s) = self.catalog.servers.get(i) else {
                    return;
                };
                if !s.auth.can_refresh || (s.auth.pending() && !s.auth.waiting()) {
                    return;
                }
                let op = if s.auth.waiting() {
                    "auth/cancel"
                } else {
                    "auth/refresh"
                };
                self.submit(
                    cmd,
                    op,
                    json!({"address":s.address,"mode":if force{"browser"}else{"auto"}}),
                    cx,
                );
            }
            Command::Refresh(i) => {
                if let Some(s) = self.catalog.servers.get(i) {
                    self.submit(cmd, "refresh", json!({"address":s.address}), cx);
                }
            }
            Command::Choose(i) => {
                if let Some(Overlay::Access(editor)) = &mut self.popup {
                    editor.choice = i;
                }
            }
            Command::Dismiss => self.popup = None,
            Command::Save => {
                if let Some(Overlay::Access(editor)) = &self.popup {
                    let Some(payload) = editor.change() else {
                        self.popup = None;
                        return;
                    };
                    self.submit(cmd, "access", payload, cx);
                }
            }
            Command::CopyDetails => {
                if let Some(Overlay::Detail { path, .. }) = &self.popup {
                    self.copy(path.clone(), cx)
                }
            }
        }
    }

    fn move_selection(&mut self, down: bool) {
        self.keyboard = true;
        self.searching = false;
        self.select_all = false;
        {
            let mut it = self.rows.targets();
            let mut next = it.clone().next();
            if let Some(selected) = self.selected {
                for target in it.by_ref() {
                    if target == selected {
                        if down {
                            next = it.next().or(Some(selected));
                        }
                        break;
                    }
                    next = Some(target);
                }
            }
            self.selected = next;
        }
        self.reveal();
    }
    fn key(&mut self, e: &KeyDownEvent, w: &mut Window, cx: &mut Context<Self>) {
        let k = &e.keystroke;
        if k.modifiers.platform || k.modifiers.control {
            return;
        }
        let key = k.key.as_str();
        if self.popup.is_some() {
            self.popup_key(key, w, cx);
            cx.notify();
            return;
        }
        match key {
            "escape" => {
                if self.searching || !self.query.is_empty() {
                    self.reset_filter();
                } else if self.expanded.is_some() {
                    self.selected = self.expanded.take().map(Target::Server);
                    self.rebuild(false);
                    self.reveal();
                } else if self.attention {
                    self.attention = false;
                    self.rebuild(true);
                }
                self.message.clear();
            }
            "left" | "right" | "home" | "end" | "backspace" | "delete" if self.searching => {
                self.edit_key(key)
            }
            "backspace" if !self.query.is_empty() => {
                self.searching = true;
                self.cursor = self.query.len();
                self.edit_key(key);
            }
            "/" if !self.searching => {
                self.searching = true;
                self.select_all = true;
            }
            "up" | "down" => self.move_selection(key == "down"),
            "pageup" => self.scroll_by(-self.viewport * 0.85),
            "pagedown" => self.scroll_by(self.viewport * 0.85),
            "home" => {
                self.selected = self.rows.targets().next();
                self.keyboard = true;
                self.reveal()
            }
            "end" => {
                self.selected = self.rows.targets().last();
                self.keyboard = true;
                self.reveal()
            }
            "enter" | "return" => {
                self.searching = false;
                self.select_all = false;
                self.keyboard = true;
                if let Some(t) = self.selected {
                    self.select(t)
                }
            }
            "left" | "right" | "tab" => {
                self.searching = false;
                self.keyboard = true;
                if let Some(t) = self.selected {
                    let idx = t.server();
                    if key == "left" || matches!(t, Target::Tool(..)) && key == "tab" {
                        self.selected = Some(Target::Server(idx));
                        if matches!(t, Target::Server(_)) {
                            self.expanded = None;
                            self.rebuild(false);
                        }
                    } else if matches!(t, Target::Server(_)) {
                        self.expanded = Some(idx);
                        self.rebuild(false);
                        self.selected = self
                            .rows
                            .targets()
                            .find(|v| matches!(v,Target::Tool(i,_) if *i==idx))
                            .or(Some(t));
                    } else {
                        self.select(t);
                    }
                    self.reveal()
                }
            }
            _ => {
                if let Some(s) = k.key_char.as_deref() {
                    self.edit(s)
                }
            }
        }
        cx.notify();
    }
}

impl Render for Panel {
    fn render(&mut self, win: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let layout = Layout::new(win);
        self.viewport = layout.body.h;
        self.scroll = self
            .scroll
            .clamp(0., (self.rows.height - self.viewport).max(0.));
        let frame = self.frame(layout);
        let modal = self.popup.is_some();
        div()
            .id("link")
            .size_full()
            .role(Role::Application)
            .aria_label("Link connections")
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::key))
            .on_scroll(cx.listener(|p, event: &gpui::ScrollEvent, _, cx| {
                let dy = match event.delta {
                    ScrollDelta::Pixels(d) => f32::from(d.y),
                    ScrollDelta::Lines(d) => d.y * 36.,
                };
                p.scroll_by(-dy);
                cx.notify()
            }))
            .on_action(|_: &Close, w, _| w.remove_window())
            .on_action(|_: &Quit, _, cx| cx.quit())
            .on_action(|_: &Minimize, w, _| w.minimize_window())
            .on_action(|_: &HideApp, _, cx| cx.hide())
            .on_action(|_: &FullScreen, w, _| w.toggle_fullscreen())
            .on_action(cx.listener(|p, _: &Find, _, cx| {
                if p.popup.is_none() {
                    p.searching = true;
                    p.select_all = true;
                    p.keyboard = false;
                    cx.notify()
                }
            }))
            .on_action(cx.listener(|p, _: &SelectAll, _, cx| {
                if p.popup.is_none() {
                    p.searching = true;
                    p.select_all = true;
                    cx.notify()
                }
            }))
            .on_action(cx.listener(|p, _: &Paste, _, cx| {
                if p.popup.is_none()
                    && let Some(s) = cx.read_from_clipboard().and_then(|i| i.text())
                {
                    p.edit(&s);
                    cx.notify();
                }
            }))
            .on_action(cx.listener(|p, _: &Reload, w, cx| {
                if p.popup.is_none() {
                    p.perform(Command::Reload, w, cx);
                    cx.notify();
                }
            }))
            .on_action(cx.listener(|p, _: &Discover, w, cx| {
                if p.popup.is_none()
                    && let Some(t) = p.selected
                {
                    p.perform(Command::Refresh(t.server()), w, cx);
                    cx.notify();
                }
            }))
            .on_action(cx.listener(|p, _: &Workspace, _, cx| {
                if gateway::paired() {
                    if let Some((origin, _)) = p.catalog.endpoint.split_once("/mcp/") {
                        cx.open_url(&format!("{origin}/console"))
                    }
                    return;
                }
                #[cfg(target_os = "macos")]
                gateway::workspace(p.selected.and_then(|t| {
                    if matches!(t, Target::Tool(_, _)) {
                        t.path(&p.catalog)
                    } else {
                        None
                    }
                }));
            }))
            .on_action(cx.listener(|p, _: &EditAccess, w, cx| {
                if p.popup.is_none()
                    && let Some(t) = p.selected
                {
                    p.perform(Command::Access(t), w, cx);
                    cx.notify();
                }
            }))
            .on_action(cx.listener(|p, _: &CopySelection, w, cx| {
                if let Some(Overlay::Detail { .. }) = p.popup {
                    p.perform(Command::CopyDetails, w, cx)
                } else if p.searching && !p.query.is_empty() {
                    p.copy(p.query.clone(), cx)
                } else if let Some(t) = p.selected {
                    p.perform(Command::Copy(t), w, cx)
                }
                cx.notify()
            }))
            .child(frame.view(self, modal, cx))
    }
}

fn main() {
    #[cfg(target_os = "macos")]
    macos::compact_allocations();
    #[cfg(target_os = "macos")]
    let surface = macos::paint::Surface::default();
    #[cfg(target_os = "macos")]
    let app = macos::application(surface.clone());
    #[cfg(not(target_os = "macos"))]
    let app = gpui_platform::application();
    app.run(move |cx: &mut App| {
        #[cfg(target_os = "macos")]
        cx.set_global(surface);
        #[cfg(feature = "window-bench")]
        if std::env::var_os("LINK_BENCH_LIGHT").is_some() {
            cx.set_window_appearance(Some(gpui::WindowAppearance::Light));
        }
        cx.bind_keys([
            KeyBinding::new("cmd-w", Close, None),
            KeyBinding::new("cmd-q", Quit, None),
            KeyBinding::new("cmd-m", Minimize, None),
            KeyBinding::new("cmd-h", HideApp, None),
            KeyBinding::new("ctrl-cmd-f", FullScreen, None),
            KeyBinding::new("cmd-f", Find, None),
            KeyBinding::new("cmd-k", Find, None),
            KeyBinding::new("cmd-r", Reload, None),
            KeyBinding::new("cmd-j", Workspace, None),
            KeyBinding::new("cmd-p", EditAccess, None),
            KeyBinding::new("cmd-shift-r", Discover, None),
            KeyBinding::new("cmd-a", SelectAll, None),
            KeyBinding::new("cmd-c", CopySelection, None),
            KeyBinding::new("cmd-v", Paste, None),
            KeyBinding::new("ctrl-f", Find, None),
            KeyBinding::new("ctrl-r", Reload, None),
            KeyBinding::new("ctrl-c", CopySelection, None),
            KeyBinding::new("ctrl-v", Paste, None),
        ]);
        #[cfg(target_os = "macos")]
        menus(cx);
        cx.on_window_closed(|cx, _| {
            if cx.windows().is_empty() {
                cx.quit()
            }
        })
        .detach();
        let bounds = Bounds::centered(None, size(px(970.), px(714.)), cx);
        let foreground = !std::env::args_os().any(|arg| arg == "--background");
        cx.open_window(
            WindowOptions {
                focus: foreground,
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                window_min_size: Some(size(px(690.), px(468.))),
                ..Default::default()
            },
            |w, cx| {
                w.set_window_title("Link");
                cx.new(|cx| Panel::new(w, cx))
            },
        )
        .detach_and_log_err(cx);
        #[cfg(target_os = "macos")]
        if std::env::args().any(|arg| arg == "--workspace") {
            gateway::workspace(None);
        }
        if foreground {
            cx.activate(true);
        }
    });
}
#[cfg(target_os = "macos")]
fn menus(cx: &App) {
    use gpui::{Menu, MenuItem as Item};
    cx.set_menus([
        Menu::new("Link").items([
            Item::action("Hide Link", HideApp),
            Item::separator(),
            Item::action("Quit Link", Quit),
        ]),
        Menu::new("Edit").items([
            Item::action("Copy", CopySelection),
            Item::action("Paste", Paste),
            Item::action("Select All", SelectAll),
            Item::separator(),
            Item::action("Find", Find),
        ]),
        Menu::new("Connections").items([
            Item::action("Reload Connections", Reload),
            Item::action("Refresh Tools", Discover),
            Item::action("Open Workspace…", Workspace),
            Item::action("Edit Access…", EditAccess),
        ]),
        Menu::new("Window").items([
            Item::action("Minimize", Minimize),
            Item::action("Toggle Full Screen", FullScreen),
            Item::separator(),
            Item::action("Close Window", Close),
        ]),
    ]);
}
