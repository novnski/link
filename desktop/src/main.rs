mod gateway;
mod permissions;
use gpui::{ScrollStrategy, UniformListScrollHandle, uniform_list};
use permissions::{Editor, policy};

use async_channel::Sender;
use chrono::{DateTime, Local};
use gateway::Update;
use gpui::{
    App, Bounds, ClipboardItem, Context, FocusHandle, FontWeight, KeyBinding, KeyDownEvent, Role,
    ScrollHandle, Window, WindowBounds, WindowOptions, actions, div, prelude::*, px, rgb, size,
};
use serde_json::Value;
use unicode_segmentation::UnicodeSegmentation;

actions!(
    link,
    [
        Close,
        Quit,
        Find,
        Reload,
        CopySelection,
        Paste,
        SelectAll,
        EditAccess,
        Discover
    ]
);
const BG: u32 = 0x15171b;
const SIDE: u32 = 0x101216;
const LINE: u32 = 0x2a2d34;
const TXT: u32 = 0xf0f2f7;
const DIM: u32 = 0xa5adbc;
const QUIET: u32 = 0x888fa1;
const ACCENT: u32 = 0x9cbaff;
const HOVER: u32 = 0x20242d;
const PICK: u32 = 0x202d46;
const AMBER: u32 = 0xf6bb6e;
const GREEN: u32 = 0x5ed7ae;
const SHORTCUT: &str = if cfg!(target_os = "macos") {
    "⌘"
} else {
    "Ctrl "
};
fn text(v: &Value, k: &str) -> String {
    v[k].as_str().unwrap_or_default().to_owned()
}
fn when(v: &Value) -> Option<String> {
    DateTime::parse_from_rfc3339(v.as_str()?).ok().map(|t| {
        t.with_timezone(&Local)
            .format("%b %-d, %H:%M:%S")
            .to_string()
    })
}
fn label(s: impl Into<gpui::SharedString>, color: u32, size: f32) -> gpui::Div {
    div()
        .text_size(px(size))
        .text_color(rgb(color))
        .child(s.into())
}
fn meta(s: impl Into<gpui::SharedString>) -> gpui::Div {
    label(s, QUIET, 11.).font_weight(FontWeight::SEMIBOLD)
}
fn badge(s: String, idx: usize) -> gpui::Div {
    let pairs = [
        (0x21304e, 0xafcaff),
        (0x203734, 0x84dac9),
        (0x3d2e25, 0xf3bf94),
        (0x332945, 0xceaff7),
        (0x343040, 0xf2adc8),
    ];
    let (bg, fg) = pairs[idx % pairs.len()];
    let initials = s
        .split_whitespace()
        .filter_map(|w| w.chars().next())
        .take(2)
        .collect::<String>()
        .to_uppercase();
    div()
        .flex_none()
        .size(px(26.))
        .rounded(px(7.))
        .bg(rgb(bg))
        .text_color(rgb(fg))
        .flex()
        .items_center()
        .justify_center()
        .font_weight(FontWeight::SEMIBOLD)
        .text_size(px(11.))
        .child(initials)
}
fn button(
    id: &'static str,
    title: impl Into<gpui::SharedString>,
    primary: bool,
) -> gpui::Stateful<gpui::Div> {
    let title = title.into();
    div()
        .id(id)
        .role(Role::Button)
        .aria_label(title.clone())
        .flex_none()
        .h(px(30.))
        .px_3()
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(7.))
        .text_size(px(12.))
        .font_weight(FontWeight::MEDIUM)
        .text_color(rgb(if primary { 0x12203b } else { TXT }))
        .bg(rgb(if primary { ACCENT } else { 0x272b33 }))
        .cursor_pointer()
        .hover(move |s| s.bg(rgb(if primary { 0xb2caff } else { 0x373c47 })))
        .child(title)
}
struct Panel {
    focus: FocusHandle,
    tx: Sender<Update>,
    online: bool,
    loaded: bool,
    servers: Vec<Value>,
    shown: Vec<usize>,
    tool_rows: Vec<usize>,
    selected: usize,
    tool: usize,
    query: String,
    searching: bool,
    all_selected: bool,
    in_tools: bool,
    sidebar: ScrollHandle,
    list: UniformListScrollHandle,
    editor: Option<Editor>,
    detail: Option<(String, Value)>,
    message: String,
    endpoint: String,
    version: String,
    busy: Option<String>,
}
impl Panel {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        let (tx, rx) = async_channel::bounded(16);
        gateway::watch(tx.clone());
        cx.spawn(async move |this, cx| {
            while let Ok(update) = rx.recv().await {
                if this
                    .update(cx, |s, cx| {
                        s.receive(update);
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
            online: false,
            loaded: false,
            servers: vec![],
            shown: vec![],
            tool_rows: vec![],
            selected: 0,
            tool: 0,
            query: String::new(),
            searching: false,
            all_selected: false,
            in_tools: false,
            sidebar: ScrollHandle::new(),
            list: UniformListScrollHandle::new(),
            editor: None,
            detail: None,
            message: String::new(),
            endpoint: String::new(),
            version: String::new(),
            busy: None,
        }
    }
    fn receive(&mut self, update: Update) {
        match update {
            Update::Catalog(mut d) => {
                let last = self.server().map(|v| text(v, "address"));
                let path = self.current_path();
                let previous = self.detail.take();
                if !self.online || self.message == "Reloading…" {
                    self.message.clear();
                }
                let same_layout = d["servers"].as_array().is_some_and(|rows| {
                    rows.len() == self.servers.len()
                        && rows.iter().zip(&self.servers).all(|(a, b)| {
                            a["address"] == b["address"]
                                && a["label"] == b["label"]
                                && a["toolCount"] == b["toolCount"]
                                && a["tools"]
                                    .as_array()
                                    .into_iter()
                                    .flatten()
                                    .zip(b["tools"].as_array().into_iter().flatten())
                                    .all(|(x, y)| x["path"] == y["path"])
                        })
                });
                self.online = true;
                self.loaded = true;
                self.endpoint = text(&d, "endpoint");
                self.version = text(&d, "version");
                if let Some(servers) = d["servers"].as_array_mut() {
                    self.servers = std::mem::take(servers)
                }
                if same_layout {
                    self.detail = previous;
                    return;
                }
                self.filter();
                if let Some(last) = last
                    && let Some(i) = self
                        .shown
                        .iter()
                        .position(|index| self.servers[*index]["address"] == last)
                {
                    self.selected = i;
                    self.filter_tools();
                    self.sidebar.scroll_to_item(i);
                    if let Some(row) = self.tool_rows.iter().position(|idx| {
                        self.server()
                            .is_some_and(|s| s["tools"][*idx]["path"] == path)
                    }) {
                        self.tool = row;
                        self.detail = previous;
                        if self.in_tools {
                            self.list.scroll_to_item(row, ScrollStrategy::Nearest);
                        }
                    }
                }
            }
            Update::Status(d) => {
                if let Some(entries) = d["connections"].as_array() {
                    for server in &mut self.servers {
                        if let Some(auth) =
                            entries.iter().find(|a| a["address"] == server["address"])
                        {
                            if server["auth"]["pendingUntil"].is_string()
                                && auth["pendingUntil"].is_null()
                            {
                                self.message = if auth["lastFailure"].is_string() {
                                    text(auth, "lastFailure").replace('_', " ")
                                } else {
                                    "Sign-in complete.".into()
                                };
                            }
                            server["auth"] = auth.clone();
                        }
                    }
                }
            }
            Update::Offline => {
                self.online = false;
                self.editor = None;
                self.loaded = true;
                self.busy = None;
                self.message = "Waiting for the local gateway. Retrying automatically.".into();
            }
            Update::Detail(path, data) => {
                if self.current_path() == path {
                    self.detail = Some((path, data));
                }
            }
            Update::Notice(message) => {
                self.message = message;
                self.busy = None;
            }
        }
    }
    fn server(&self) -> Option<&Value> {
        self.shown
            .get(self.selected)
            .and_then(|i| self.servers.get(*i))
    }
    fn current_path(&self) -> String {
        match (self.server(), self.tool_rows.get(self.tool)) {
            (Some(s), Some(i)) => text(&s["tools"][*i], "path"),
            _ => String::new(),
        }
    }
    fn filter(&mut self) {
        let q = self.query.to_lowercase();
        self.shown = self
            .servers
            .iter()
            .enumerate()
            .filter_map(|(i, s)| {
                let name = format!("{} {}", text(s, "label"), text(s, "address")).to_lowercase();
                let matched = q.split_whitespace().all(|t| name.contains(t))
                    || s["tools"].as_array().is_some_and(|a| {
                        a.iter().any(|tool| {
                            q.split_whitespace().all(|t| {
                                name.contains(t) || text(tool, "path").to_lowercase().contains(t)
                            })
                        })
                    });
                matched.then_some(i)
            })
            .collect();
        self.selected = 0;
        self.sidebar.scroll_to_top_of_item(0);
        self.filter_tools();
    }
    fn filter_tools(&mut self) {
        let q = self.query.to_lowercase();
        self.tool_rows = self
            .server()
            .map(|s| {
                let name = format!("{} {}", text(s, "label"), text(s, "address")).to_lowercase();
                s["tools"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .enumerate()
                    .filter_map(|(i, tool)| {
                        let path = text(tool, "path").to_lowercase();
                        q.split_whitespace()
                            .all(|t| name.contains(t) || path.contains(t))
                            .then_some(i)
                    })
                    .collect()
            })
            .unwrap_or_default();
        self.tool = 0;
        self.detail = None;
        self.list.scroll_to_item_strict(0, ScrollStrategy::Top);
    }
    fn copy(&mut self, value: String, cx: &mut Context<Self>) {
        if !value.is_empty() {
            cx.write_to_clipboard(ClipboardItem::new_string(value));
            self.message = "Copied to clipboard".into();
            cx.notify();
        }
    }
    fn select_tool(&mut self, index: usize) {
        self.in_tools = true;
        self.searching = false;
        self.tool = index;
        let path = self.current_path();
        if self.detail.as_ref().is_some_and(|(p, _)| *p == path) {
            self.detail = None;
            return;
        }
        if !path.is_empty() {
            self.detail = Some((path.clone(), Value::Null));
            gateway::describe(self.tx.clone(), path)
        }
    }
    fn auth(&mut self, mode: &'static str) {
        if !self.online || self.busy.is_some() {
            return;
        }
        if let Some(c) = self.server() {
            let address = text(c, "address");
            if c["auth"]["canRefresh"] != true {
                return;
            }
            self.busy = Some(address.clone());
            self.message = "Contacting the gateway…".into();
            gateway::action(self.tx.clone(), address, mode);
        }
    }
    fn edit(&mut self, chars: &str) {
        self.searching = true;
        self.in_tools = false;
        if self.all_selected {
            self.query.clear();
            self.all_selected = false;
        }
        self.query.extend(
            chars
                .chars()
                .filter(|c| !c.is_control())
                .take(256_usize.saturating_sub(self.query.chars().count())),
        );
        self.filter();
        self.message.clear();
    }
    fn key(&mut self, e: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let k = &e.keystroke;
        if k.modifiers.platform || k.modifiers.control {
            return;
        }
        if self.editor.is_some() {
            self.editor_key(k.key.as_str());
            cx.notify();
            return;
        }
        match k.key.as_str() {
            "escape" => {
                if self.detail.is_some() {
                    self.detail = None
                } else {
                    self.query.clear();
                    self.searching = false;
                    self.in_tools = false;
                    self.filter();
                }
                self.all_selected = false;
                self.message.clear();
            }
            "backspace" if self.searching || !self.query.is_empty() => {
                if self.all_selected {
                    self.query.clear();
                    self.all_selected = false
                } else if let Some((i, _)) = self.query.grapheme_indices(true).next_back() {
                    self.query.truncate(i);
                }
                self.filter();
            }
            "/" if !self.searching => {
                self.searching = true;
                self.all_selected = true;
            }
            "tab" | "left" | "right" => {
                self.searching = false;
                self.in_tools = match k.key.as_str() {
                    "left" => false,
                    "right" => true,
                    _ => !self.in_tools,
                };
            }
            "up" | "down" => {
                let up = k.key == "up";
                self.searching = false;
                let step = |n: usize, total: usize| {
                    if up {
                        n.saturating_sub(1)
                    } else {
                        (n + 1).min(total.saturating_sub(1))
                    }
                };
                if self.in_tools {
                    self.tool = step(self.tool, self.tool_rows.len());
                    self.detail = None;
                    self.list.scroll_to_item(self.tool, ScrollStrategy::Nearest);
                } else {
                    self.selected = step(self.selected, self.shown.len());
                    self.filter_tools();
                    self.sidebar.scroll_to_item(self.selected);
                }
            }
            "enter" | "return" => {
                if self.in_tools {
                    self.select_tool(self.tool)
                } else {
                    self.searching = false;
                    self.in_tools = true;
                }
            }
            _ => {
                if let Some(s) = &k.key_char {
                    self.edit(s)
                } else if k.key.len() == 1 {
                    self.edit(&k.key)
                } else {
                    return;
                }
            }
        }
        cx.notify();
    }
    fn sidebar(&self, compact: bool, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let rows = self
            .shown
            .iter()
            .enumerate()
            .map(|(i, index)| {
                let item = &self.servers[*index];
                let name = text(item, "label");
                let chosen = i == self.selected;
                let tools = item["toolCount"].as_u64().unwrap_or(0);
                let warn = item["auth"]["state"] == "sign_in_required"
                    || item["auth"]["state"] == "expired";
                div()
                    .id(("server", i))
                    .role(Role::Button)
                    .aria_label(name.clone())
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap_2()
                    .px_2()
                    .h(px(39.))
                    .rounded(px(7.))
                    .bg(rgb(if chosen { PICK } else { SIDE }))
                    .cursor_pointer()
                    .hover(move |v| v.bg(rgb(if chosen { 0x253653 } else { HOVER })))
                    .child(badge(name.clone(), *index))
                    .child(
                        label(name, if chosen { 0xe2ebff } else { 0xc5cbd7 }, 13.)
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .font_weight(if chosen {
                                FontWeight::SEMIBOLD
                            } else {
                                FontWeight::NORMAL
                            }),
                    )
                    .when(warn, |d| {
                        d.child(div().size(px(6.)).rounded_full().bg(rgb(AMBER)))
                    })
                    .child(label(
                        tools.to_string(),
                        if chosen { ACCENT } else { QUIET },
                        11.,
                    ))
                    .on_click(cx.listener(move |s, _, _, cx| {
                        s.selected = i;
                        s.in_tools = false;
                        s.searching = false;
                        s.filter_tools();
                        s.message.clear();
                        cx.notify()
                    }))
            })
            .collect::<Vec<_>>();
        div()
            .w(px(if compact { 232. } else { 276. }))
            .flex_none()
            .h_full()
            .flex()
            .flex_col()
            .bg(rgb(SIDE))
            .border_r_1()
            .border_color(rgb(LINE))
            .child(
                div()
                    .px_4()
                    .py_4()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .size(px(28.))
                            .flex()
                            .justify_center()
                            .items_center()
                            .rounded(px(8.))
                            .bg(rgb(ACCENT))
                            .child(label("L", 0x142649, 18.).font_weight(FontWeight::BOLD)),
                    )
                    .child(label("Link", TXT, 19.).font_weight(FontWeight::SEMIBOLD))
                    .child(label(
                        format!(
                            "v{}",
                            if self.version.is_empty() {
                                env!("CARGO_PKG_VERSION")
                            } else {
                                &self.version
                            }
                        ),
                        QUIET,
                        11.,
                    )),
            )
            .child(
                div()
                    .id("search")
                    .role(Role::Search)
                    .aria_label("Search servers and tools")
                    .mx_3()
                    .mb_4()
                    .h(px(34.))
                    .px_2()
                    .rounded(px(7.))
                    .border_1()
                    .border_color(rgb(if self.searching { ACCENT } else { LINE }))
                    .bg(rgb(0x1a1e25))
                    .flex()
                    .items_center()
                    .gap_1()
                    .cursor_text()
                    .child(
                        label(
                            if self.query.is_empty() {
                                "Search servers and tools".into()
                            } else {
                                format!("{}{}", self.query, if self.searching { "│" } else { "" })
                            },
                            if self.query.is_empty() { DIM } else { TXT },
                            12.,
                        )
                        .flex_1()
                        .min_w_0()
                        .truncate(),
                    )
                    .child(label(format!("{SHORTCUT}F"), QUIET, 11.))
                    .on_click(cx.listener(|s, _, _, cx| {
                        s.searching = true;
                        s.in_tools = false;
                        s.all_selected = false;
                        cx.notify()
                    })),
            )
            .child(
                div()
                    .px_4()
                    .mb_2()
                    .flex()
                    .justify_between()
                    .child(meta("CONNECTIONS"))
                    .child(meta(format!(
                        "{} / {}",
                        self.shown.len(),
                        self.servers.len()
                    ))),
            )
            .child(
                div()
                    .id("sidebar")
                    .px_2()
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .track_scroll(&self.sidebar)
                    .children(rows),
            )
            .child(
                div()
                    .border_t_1()
                    .border_color(rgb(LINE))
                    .py_3()
                    .px_4()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(div().size(px(7.)).rounded_full().bg(rgb(if self.online {
                        GREEN
                    } else {
                        AMBER
                    })))
                    .child(label(
                        if self.online {
                            "Gateway online"
                        } else {
                            "Connecting…"
                        },
                        DIM,
                        12.,
                    ))
                    .child(div().flex_1())
                    .child(button("reload", "Reload", false).on_click(cx.listener(
                        |s, _, _, cx| {
                            s.message = "Reloading…".into();
                            gateway::reload(s.tx.clone());
                            cx.notify()
                        },
                    ))),
            )
    }
}

impl Panel {
    fn detail_view(&self, compact: bool, cx: &mut Context<Self>) -> gpui::AnyElement {
        let Some(server) = self.server() else {
            let (title, body) = if !self.loaded {
                ("Opening Link…", "Reading the local gateway.")
            } else if !self.online {
                (
                    "Gateway offline",
                    "Run link service start in a terminal. This window will reconnect.",
                )
            } else if !self.query.is_empty() {
                (
                    "No matching tools",
                    "Try a shorter search or press Escape to clear it.",
                )
            } else {
                (
                    "No saved servers",
                    "Connect to a configured Link gateway or import a profile from the CLI.",
                )
            };
            return div()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .flex_col()
                .gap_3()
                .child(label(title, TXT, 22.).font_weight(FontWeight::SEMIBOLD))
                .child(label(body, DIM, 13.))
                .into_any_element();
        };
        let title = text(server, "label");
        let address = text(server, "address");
        let namespace = address.clone();
        let auth = &server["auth"];
        let state = text(auth, "state");
        let waiting = state == "waiting_for_browser";
        let pending = auth["pendingUntil"].is_string();
        let verified = when(&auth["lastVerifiedAt"]);
        let refreshed = when(&auth["lastRefreshedAt"]);
        let badge_text = if waiting {
            "Waiting for browser"
        } else if pending {
            "Refreshing…"
        } else if state == "sign_in_required" {
            "Sign in required"
        } else if state == "expired" {
            "Token expired"
        } else if state == "failed" {
            "Last attempt failed"
        } else if refreshed.is_some() {
            "Last refreshed"
        } else if verified.is_some() {
            "Last verified"
        } else {
            "Last refreshed"
        };
        let auth_color = if matches!(state.as_str(), "failed" | "expired" | "sign_in_required") {
            AMBER
        } else {
            DIM
        };
        let renewal = refreshed
            .or(verified)
            .unwrap_or_else(|| "Not recorded".into());
        let active = self.busy.as_ref() == Some(&address);
        let button_text = if active {
            "Starting…"
        } else if waiting {
            "Cancel"
        } else if pending {
            "Working…"
        } else if auth["canRefreshSilently"] == true {
            "Refresh token"
        } else {
            "Sign in"
        };
        let can_refresh = auth["canRefresh"] == true;
        let count = self.tool_rows.len();
        let tools = uniform_list(
            "visible_tools",
            count,
            cx.processor(move |panel, range: std::ops::Range<usize>, _, cx| {
                let Some(server) = panel.server() else {
                    return vec![];
                };
                range
                    .filter(|i| *i < panel.tool_rows.len())
                    .map(|i| {
                        let idx = panel.tool_rows[i];
                        let t = &server["tools"][idx];
                        let access = policy(&t["policy"]);
                        let tint = match access {
                            "Block" => 0xef9a9f,
                            "Require approval" => AMBER,
                            _ => GREEN,
                        };
                        let edit_name = format!("Edit access for {} · {access}", text(t, "name"));
                        let path = text(t, "path");
                        let name = text(t, "name");
                        let selected = panel.tool == i && panel.in_tools;
                        let label_color = if selected { 0xd9e6ff } else { 0xe0e4ed };
                        div()
                            .w_full()
                            .flex_none()
                            .flex()
                            .items_center()
                            .gap_3()
                            .border_b_1()
                            .border_color(rgb(LINE))
                            .px_2()
                            .h(px(40.))
                            .bg(rgb(if selected { PICK } else { BG }))
                            .hover(|s| s.bg(rgb(HOVER)))
                            .child(
                                div()
                                    .id(("tool", i))
                                    .role(Role::Button)
                                    .aria_label(format!("Inspect {name}"))
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .items_center()
                                    .gap_3()
                                    .cursor_pointer()
                                    .h_full()
                                    .child(label(
                                        if selected { "▸" } else { "›" },
                                        if selected { ACCENT } else { QUIET },
                                        15.,
                                    ))
                                    .child(
                                        label(name, label_color, 12.)
                                            .font_family("Menlo")
                                            .truncate()
                                            .flex_1()
                                            .min_w_0(),
                                    )
                                    .on_click(cx.listener(move |s, _, _, cx| {
                                        s.select_tool(i);
                                        cx.notify()
                                    })),
                            )
                            .when(!compact, |d| {
                                d.child(
                                    label(
                                        if t["kind"] == "query" {
                                            "Read"
                                        } else {
                                            "Action"
                                        },
                                        QUIET,
                                        11.,
                                    )
                                    .w(px(47.))
                                    .flex_none(),
                                )
                            })
                            .child(
                                div()
                                    .id(("policy", i))
                                    .flex_none()
                                    .role(Role::Button)
                                    .aria_label(edit_name)
                                    .cursor_pointer()
                                    .w(px(if compact { 109. } else { 136. }))
                                    .h(px(26.))
                                    .px_2()
                                    .rounded_md()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .gap_1()
                                    .hover(|s| s.bg(rgb(0x303642)))
                                    .child(label(
                                        if compact && access == "Require approval" {
                                            "Ask first"
                                        } else {
                                            access
                                        },
                                        tint,
                                        11.,
                                    ))
                                    .child(label(
                                        if t["override"].is_null() {
                                            "⌄"
                                        } else {
                                            "• ⌄"
                                        },
                                        DIM,
                                        11.,
                                    ))
                                    .on_click(cx.listener(move |s, _, _, cx| {
                                        s.open_editor(Some(i));
                                        cx.notify()
                                    })),
                            )
                            .child(
                                div()
                                    .id(("copy", i))
                                    .flex_none()
                                    .role(Role::Button)
                                    .aria_label(format!("Copy {path}"))
                                    .px_2()
                                    .py_1()
                                    .rounded_md()
                                    .cursor_pointer()
                                    .text_size(px(12.))
                                    .text_color(rgb(DIM))
                                    .hover(|s| s.text_color(rgb(ACCENT)).bg(rgb(PICK)))
                                    .child("Copy path")
                                    .on_click(
                                        cx.listener(move |s, _, _, cx| s.copy(path.clone(), cx)),
                                    ),
                            )
                    })
                    .collect::<Vec<_>>()
            }),
        )
        .size_full()
        .track_scroll(&self.list);
        let available = self.online && self.busy.is_none();
        let namespace_copy = namespace.clone();
        let mut right = div()
            .flex()
            .flex_col()
            .px(px(if compact { 18. } else { 28. }))
            .pt(px(25.))
            .size_full()
            .min_w_0()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_3()
                    .child(
                        label(title, TXT, 24.)
                            .font_weight(FontWeight::SEMIBOLD)
                            .truncate()
                            .flex_1()
                            .min_w_0(),
                    )
                    .child(meta(if server["transport"] == "stdio" {
                        "STDIO"
                    } else if server["transport"] == "remote" {
                        "HTTP"
                    } else {
                        "APP"
                    })),
            )
            .child(
                div()
                    .mt_2()
                    .mb_4()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        label(namespace, DIM, 12.)
                            .font_family("Menlo")
                            .truncate()
                            .flex_1()
                            .min_w_0(),
                    )
                    .child(button("copy_namespace", "Copy namespace", false).on_click(
                        cx.listener(move |s, _, _, cx| s.copy(namespace_copy.clone(), cx)),
                    )),
            );
        if can_refresh {
            right = right.child(
                div()
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap_3()
                    .justify_between()
                    .py_3()
                    .px_4()
                    .rounded_lg()
                    .border_1()
                    .border_color(rgb(0x323844))
                    .bg(rgb(0x1c2028))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .flex_1()
                            .min_w_0()
                            .child(
                                label(badge_text, auth_color, 12.).font_weight(FontWeight::MEDIUM),
                            )
                            .child(
                                label(
                                    if waiting {
                                        "Complete sign-in on this Mac".into()
                                    } else {
                                        renewal
                                    },
                                    TXT,
                                    13.,
                                )
                                .truncate(),
                            ),
                    )
                    .when(!compact && auth["expiresAt"].is_string(), |d| {
                        d.child(
                            div()
                                .flex()
                                .flex_col()
                                .gap_1()
                                .mr_3()
                                .child(label("Expires", DIM, 12.))
                                .child(label(
                                    when(&auth["expiresAt"]).unwrap_or_default(),
                                    TXT,
                                    13.,
                                )),
                        )
                    })
                    .when(
                        !compact && auth["canRefreshSilently"] == true && !pending,
                        |d| {
                            d.child(
                                button("reauth", "Sign in again", false).on_click(cx.listener(
                                    |s, _, _, cx| {
                                        s.auth("browser");
                                        cx.notify()
                                    },
                                )),
                            )
                        },
                    )
                    .child(button("auth", button_text, !active && !pending).when(
                        available && (!pending || waiting),
                        |b| {
                            b.on_click(cx.listener(move |s, _, _, cx| {
                                s.auth(if waiting { "cancel" } else { "auto" });
                                cx.notify()
                            }))
                        },
                    )),
            );
        }
        right = right
            .child(
                div()
                    .flex_none()
                    .mt_5()
                    .mb_2()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(meta(format!("TOOLS   {count}")))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(
                                button(
                                    "default_policy",
                                    format!("Default · {}  ▾", policy(&server["override"])),
                                    false,
                                )
                                .on_click(cx.listener(
                                    |s, _, _, cx| {
                                        s.open_editor(None);
                                        cx.notify()
                                    },
                                )),
                            )
                            .child(
                                button(
                                    "discover",
                                    if self.busy.as_deref() == Some("#discovery") {
                                        "Refreshing…"
                                    } else {
                                        "Refresh tools"
                                    },
                                    false,
                                )
                                .on_click(cx.listener(
                                    |s, _, _, cx| {
                                        s.discover();
                                        cx.notify()
                                    },
                                )),
                            ),
                    ),
            )
            .child(
                div()
                    .id("tools")
                    .flex_1()
                    .min_h_0()
                    .border_t_1()
                    .border_color(rgb(LINE))
                    .overflow_hidden()
                    .when(count > 0, |d| d.child(tools))
                    .when(count == 0, |d| {
                        d.child(label("No matching tools", DIM, 14.).py_4())
                    }),
            );
        if let Some((path, detail)) = &self.detail {
            let info = &detail["items"][0];
            let description = text(info, "description");
            let signature = text(info, "signature");
            let copy_path = path.clone();
            right = right.child(
                div()
                    .id("signature")
                    .flex_none()
                    .max_h(px(178.))
                    .overflow_y_scroll()
                    .py_3()
                    .border_t_1()
                    .border_color(rgb(LINE))
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(meta("TOOL DETAILS"))
                            .child(button("copy_detail", "Copy path", false).on_click(
                                cx.listener(move |s, _, _, cx| s.copy(copy_path.clone(), cx)),
                            )),
                    )
                    .child(
                        label(
                            if signature.is_empty() {
                                path.clone()
                            } else {
                                signature
                            },
                            ACCENT,
                            12.,
                        )
                        .font_family("Menlo"),
                    )
                    .child(label(
                        if detail.is_null() {
                            "Reading tool…".into()
                        } else {
                            description
                        },
                        DIM,
                        13.,
                    )),
            );
        }
        let url = self.endpoint.clone();
        right
            .child(
                div()
                    .flex_none()
                    .h(px(46.))
                    .border_t_1()
                    .border_color(rgb(LINE))
                    .flex()
                    .items_center()
                    .gap_2()
                    .justify_between()
                    .child(
                        label(
                            if self.message.is_empty() {
                                format!("↑ ↓  Navigate    Tab  Pane    {SHORTCUT}P  Access    {SHORTCUT}C  Copy")
                            } else {
                                self.message.clone()
                            },
                            DIM,
                            11.,
                        )
                        .min_w_0()
                        .flex_1()
                        .truncate(),
                    )
                    .child(
                        div()
                            .id("endpoint")
                            .role(Role::Button)
                            .aria_label("Copy MCP endpoint")
                            .text_size(px(11.))
                            .text_color(rgb(QUIET))
                            .hover(|s| s.text_color(rgb(ACCENT)))
                            .cursor_pointer()
                            .child(url.clone())
                            .on_click(cx.listener(move |s, _, _, cx| s.copy(url.clone(), cx))),
                    ),
            )
            .into_any_element()
    }
}
impl Render for Panel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let compact = window.viewport_size().width < px(960.);
        div()
            .id("link")
            .role(Role::Application)
            .aria_label("Link gateway")
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::key))
            .on_action(|_: &Close, w, _| w.remove_window())
            .on_action(|_: &Quit, _, cx| cx.quit())
            .on_action(cx.listener(|s, _: &EditAccess, _, cx| {
                s.open_editor(s.in_tools.then_some(s.tool));
                cx.notify()
            }))
            .on_action(cx.listener(|s, _: &Discover, _, cx| {
                s.discover();
                cx.notify()
            }))
            .on_action(cx.listener(|s, _: &Find, _, cx| {
                if s.editor.is_some() {
                    return;
                }
                s.searching = true;
                s.all_selected = true;
                s.in_tools = false;
                cx.notify()
            }))
            .on_action(cx.listener(|s, _: &SelectAll, _, cx| {
                s.searching = true;
                s.all_selected = true;
                cx.notify()
            }))
            .on_action(cx.listener(|s, _: &Reload, _, cx| {
                gateway::reload(s.tx.clone());
                s.message = "Reloading…".into();
                cx.notify()
            }))
            .on_action(cx.listener(|s, _: &CopySelection, _, cx| {
                let val = if s.searching && !s.query.is_empty() {
                    s.query.clone()
                } else if s.in_tools {
                    s.current_path()
                } else {
                    s.server().map(|v| text(v, "address")).unwrap_or_default()
                };
                s.copy(val, cx);
            }))
            .on_action(cx.listener(|s, _: &Paste, _, cx| {
                if s.editor.is_some() {
                    return;
                }
                if let Some(t) = cx.read_from_clipboard().and_then(|i| i.text()) {
                    s.edit(&t);
                    cx.notify()
                }
            }))
            .size_full()
            .relative()
            .flex()
            .bg(rgb(BG))
            .text_color(rgb(TXT))
            .font_family(".SystemUIFont")
            .child(self.sidebar(compact, cx))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .child(self.detail_view(compact, cx)),
            )
            .when_some(self.editor.as_ref(), |d, editor| d.child(editor.view(cx)))
    }
}
fn main() {
    gpui_platform::application().run(|cx: &mut App| {
        cx.bind_keys([
            KeyBinding::new("cmd-w", Close, None),
            KeyBinding::new("cmd-q", Quit, None),
            KeyBinding::new("cmd-f", Find, None),
            KeyBinding::new("cmd-k", Find, None),
            KeyBinding::new("cmd-r", Reload, None),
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
        cx.on_window_closed(|cx, _| {
            if cx.windows().is_empty() {
                cx.quit()
            }
        })
        .detach();
        let bounds = Bounds::centered(None, size(px(1088.), px(734.)), cx);
        cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                window_min_size: Some(size(px(764.), px(498.))),
                ..Default::default()
            },
            |window, cx| {
                window.set_window_title("Link");
                cx.new(|cx| Panel::new(window, cx))
            },
        )
        .detach_and_log_err(cx);
        cx.activate(true);
    });
}
