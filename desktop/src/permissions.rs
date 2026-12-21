use super::*;
use crate::surface::{Icon, Layer, Rect, font, rect};
use crate::view::fade;
use serde_json::Value;

pub struct Editor {
    target: String,
    name: String,
    expected: Option<Rule>,
    inherited: Option<Rule>,
    tool: bool,
    pub choice: usize,
}
impl Editor {
    pub fn new(target: Target, model: &Catalog) -> Option<Self> {
        let s = model.servers.get(target.server())?;
        let (expected, inherited, name) = match target {
            Target::Server(_) => (s.custom, None, s.label.clone()),
            Target::Tool(_, i) => {
                let t = s.tools.get(i)?;
                (
                    t.custom,
                    t.inherited,
                    format!("{}  /  {}", s.label, t.label()),
                )
            }
        };
        Some(Self {
            target: target.path(model)?.into(),
            name,
            tool: matches!(target, Target::Tool(..)),
            expected,
            inherited,
            choice: Rule::CHOICES.iter().position(|r| *r == expected)?,
        })
    }
    pub fn change(&self) -> Option<Value> {
        let new = Rule::CHOICES[self.choice];
        (new!=self.expected).then(||json!({"target":self.target,"action":new.map(Rule::name).unwrap_or("inherit"),"expected":self.expected}))
    }
}

struct Action {
    cmd: Command,
    title: &'static str,
    icon: Icon,
}
fn actions(server: &Server, index: usize, online: bool) -> Vec<Action> {
    let mut items = Vec::with_capacity(5);
    if online {
        if !gateway::paired() {
            items.push(Action {
                cmd: Command::Refresh(index),
                title: "Refresh tools",
                icon: Icon::Reload,
            });
        }
        let a = &server.auth;
        if a.can_refresh && (!a.pending() || a.waiting()) {
            items.push(Action {
                cmd: Command::Login(index, false),
                title: a.action(),
                icon: if a.waiting() {
                    Icon::Close
                } else {
                    Icon::External
                },
            });
            if a.can_refresh_silently && !a.pending() {
                items.push(Action {
                    cmd: Command::Login(index, true),
                    title: "Sign in again",
                    icon: Icon::Lock,
                });
            }
        }
        if !gateway::paired() {
            items.push(Action {
                cmd: Command::Access(Target::Server(index)),
                title: "Default tool access",
                icon: Icon::Shield,
            });
        }
    }
    items.push(Action {
        cmd: Command::Copy(Target::Server(index)),
        title: "Copy namespace",
        icon: Icon::Copy,
    });
    items
}
fn option_key(current: &mut usize, k: &str, len: usize) -> bool {
    if len == 0 {
        return false;
    }
    *current = (*current).min(len - 1);
    match k {
        "up" => *current = (*current + len - 1) % len,
        "down" | "tab" => *current = (*current + 1) % len,
        "1" | "2" | "3" | "4" | "5" => {
            *current = (usize::from(k.as_bytes()[0] - b'1')).min(len - 1)
        }
        "enter" | "return" => return true,
        _ => {}
    }
    false
}
fn centered(l: Layout, w: f32, h: f32) -> Rect {
    let w = w.min(l.window.w - 38.);
    let h = h.min(l.window.h - 28.);
    rect(
        ((l.window.w - w) / 2.).round(),
        ((l.window.h - h) / 2.).round(),
        w,
        h,
    )
}
fn backdrop(d: &mut Layer, l: Layout, panel: Rect, menu: bool) {
    let alpha = if menu {
        20
    } else if l.p.dark {
        158
    } else {
        78
    };
    d.block(l.window, fade(0x090a13ff, alpha), 0., 0);
    d.hit(l.window, "Dismiss", Command::Dismiss);
    d.block(panel, l.p.bg, 16., l.p.edge);
    d.hit(panel, "Dialog", Command::Ignore);
}

impl Panel {
    pub fn popup_key(&mut self, k: &str, window: &mut Window, cx: &mut Context<Self>) {
        if k == "escape" {
            self.popup = None;
            return;
        }
        let mut cmd = None;
        match &mut self.popup {
            Some(Overlay::Access(edit)) => {
                if option_key(&mut edit.choice, k, 4) {
                    cmd = Some(Command::Save);
                }
            }
            Some(Overlay::Actions { address, choice }) => {
                self.keyboard = true;
                if let Some(i) = self
                    .catalog
                    .servers
                    .iter()
                    .position(|s| s.address == *address)
                {
                    let opts = actions(&self.catalog.servers[i], i, self.online);
                    if option_key(choice, k, opts.len()) {
                        cmd = Some(opts[*choice].cmd)
                    }
                } else {
                    self.popup = None;
                }
            }
            Some(Overlay::Detail { .. }) => match k {
                "up" => self.scroll_by(-34.),
                "down" => self.scroll_by(34.),
                "pageup" => self.scroll_by(-180.),
                "pagedown" => self.scroll_by(180.),
                "enter" => self.popup = None,
                _ => {}
            },
            None => {}
        }
        if let Some(cmd) = cmd {
            self.perform(cmd, window, cx);
        }
    }
    pub fn draw_overlay(&mut self, d: &mut Layer, l: Layout) {
        let p = l.p;
        match &self.popup {
            Some(Overlay::Access(edit)) => {
                let b = centered(l, 452., 402.);
                backdrop(d, l, b, false);
                let x = b.x + 22.;
                d.text(
                    rect(x, b.y + 14., b.w - 58., 34.),
                    if edit.tool {
                        "Tool access"
                    } else {
                        "Connection default"
                    },
                    font(19.).bold(),
                    p.text,
                );
                d.text(
                    rect(x, b.y + 48., b.w - 44., 22.),
                    &edit.name,
                    font(13.).medium(),
                    p.accent,
                );
                self.icon_button(
                    d,
                    rect(b.right() - 47., b.y + 15., 31., 31.),
                    Icon::Close,
                    "Cancel access edit",
                    Command::Dismiss,
                    p,
                );
                for (index, rule) in Rule::CHOICES.iter().enumerate() {
                    let y = b.y + 83. + index as f32 * 62.;
                    let slot = rect(x, y, b.w - 44., 56.);
                    let selected = edit.choice == index;
                    let cmd = Command::Choose(index);
                    let title = rule.map(Rule::title).unwrap_or("Inherit");
                    let explanation = match index {
                        0 => "Run immediately when requested.".into(),
                        1 => "Pause each request for a decision.".into(),
                        2 => "Reject calls before contacting the provider.".into(),
                        _ => match edit.inherited {
                            Some(r) => format!("Use the connection rule · {}", r.title()),
                            None => "Use the original rule for each tool.".into(),
                        },
                    };
                    d.block(
                        slot,
                        if selected {
                            p.selected
                        } else if self.hover == Some(cmd) {
                            p.hover
                        } else {
                            p.bg
                        },
                        9.,
                        if selected { p.accent } else { p.line },
                    );
                    d.block(
                        rect(x + 14., y + 21., 14., 14.),
                        0,
                        7.,
                        if selected { p.accent } else { p.muted },
                    );
                    if selected {
                        d.block(rect(x + 17., y + 24., 8., 8.), p.accent, 4., 0);
                    }
                    d.text(
                        rect(x + 40., y + 7., 300., 21.),
                        title,
                        font(13.).bold(),
                        if selected { p.accent } else { p.text },
                    );
                    d.text(
                        rect(x + 40., y + 27., slot.w - 60., 22.),
                        explanation,
                        font(12.),
                        p.secondary,
                    );
                    d.text(
                        rect(slot.right() - 34., y, 24., 56.),
                        (index + 1).to_string(),
                        font(12.).center(),
                        p.muted,
                    );
                    d.hit(slot, title, cmd);
                }
                let note = if edit.tool {
                    "Applies to one tool"
                } else {
                    "Tool overrides stay in place"
                };
                d.text(
                    rect(x, b.bottom() - 55., 189., 32.),
                    note,
                    font(11.5),
                    p.muted,
                );
                self.button(
                    d,
                    rect(b.right() - 214., b.bottom() - 55., 76., 32.),
                    "Cancel",
                    Command::Dismiss,
                    false,
                    p,
                );
                self.button(
                    d,
                    rect(b.right() - 130., b.bottom() - 55., 108., 32.),
                    "Save access",
                    Command::Save,
                    true,
                    p,
                );
            }
            Some(Overlay::Actions { address, choice }) => {
                let Some(i) = self.server_index(address) else {
                    self.popup = None;
                    return;
                };
                let server = &self.catalog.servers[i];
                let opts = actions(server, i, self.online);
                let y = self
                    .rows
                    .items
                    .iter()
                    .find(|r| r.target() == Some(Target::Server(i)))
                    .map(|r| r.top + l.body.y - self.scroll + 46.)
                    .unwrap_or(l.body.y);
                let h = 54. + opts.len() as f32 * 35.;
                let b = rect(
                    l.window.w - l.pad - 234.,
                    y.clamp(49., l.window.h - h - 10.),
                    234.,
                    h,
                );
                backdrop(d, l, b, true);
                d.text(
                    rect(b.x + 17., b.y + 5., b.w - 34., 34.),
                    &server.label,
                    font(12.).medium(),
                    p.muted,
                );
                d.block(rect(b.x + 12., b.y + 38., b.w - 24., 1.), p.line, 0., 0);
                for (n, action) in opts.into_iter().enumerate() {
                    let r = rect(b.x + 7., b.y + 44. + 35. * n as f32, b.w - 14., 33.);
                    let selected = self.hover == Some(action.cmd) || self.keyboard && *choice == n;
                    if selected {
                        d.block(r, p.selected, 7., 0);
                    }
                    d.icon(r.x + 10., r.y + 16., 16., action.icon, p.secondary);
                    d.text(
                        rect(r.x + 36., r.y, r.w - 42., r.h),
                        action.title,
                        font(13.),
                        p.text,
                    );
                    d.hit(r, action.title, action.cmd);
                }
            }
            Some(Overlay::Detail {
                path,
                content,
                loading,
                scroll,
                ..
            }) => {
                let mut lines = Vec::new();
                if let Some(data) = content {
                    wrap(&mut lines, &data.description, false);
                    lines.push((false, String::new()));
                    wrap(&mut lines, &data.signature, true);
                } else {
                    lines.push((
                        false,
                        if *loading {
                            "Reading tool…"
                        } else {
                            "Tool details unavailable. Reload and try again."
                        }
                        .into(),
                    ));
                }
                let h = 170. + (lines.len().clamp(4, 14) * 20) as f32;
                let b = centered(l, 652., h);
                backdrop(d, l, b, false);
                let x = b.x + 24.;
                d.text(
                    rect(x, b.y + 14., b.w - 84., 28.),
                    path.rsplit('.').next().unwrap_or(path),
                    font(18.).bold(),
                    p.text,
                );
                d.text(
                    rect(x, b.y + 41., b.w - 72., 21.),
                    path.rsplit_once('.').map(|(ns, _)| ns).unwrap_or(""),
                    font(11.5).code(),
                    p.muted,
                );
                self.icon_button(
                    d,
                    rect(b.right() - 47., b.y + 15., 31., 31.),
                    Icon::Close,
                    "Close details",
                    Command::Dismiss,
                    p,
                );
                d.block(rect(x, b.y + 74., b.w - 48., 1.), p.line, 0., 0);
                let available = ((b.h - 160.) / 20.) as usize;
                let max_scroll = lines.len().saturating_sub(available) as f32 * 20.;
                let initial = ((*scroll).min(max_scroll) / 20.).round() as usize;
                for (index, (code, line)) in
                    lines.into_iter().skip(initial).take(available).enumerate()
                {
                    d.text(
                        rect(x, b.y + 87. + index as f32 * 20., b.w - 48., 20.),
                        line,
                        if code { font(12.5).code() } else { font(13.) },
                        if code { p.accent } else { p.secondary },
                    );
                }
                if max_scroll > 0. {
                    d.text(
                        rect(x, b.bottom() - 51., 180., 28.),
                        "↑ ↓  Scroll details",
                        font(12.),
                        p.muted,
                    );
                }
                self.button(
                    d,
                    rect(b.right() - 207., b.bottom() - 55., 102., 32.),
                    "Copy path",
                    Command::CopyDetails,
                    false,
                    p,
                );
                self.button(
                    d,
                    rect(b.right() - 96., b.bottom() - 55., 72., 32.),
                    "Done",
                    Command::Dismiss,
                    true,
                    p,
                );
                if let Some(Overlay::Detail { limit, .. }) = &mut self.popup {
                    *limit = max_scroll
                }
            }
            None => {}
        }
    }
}
fn wrap(out: &mut Vec<(bool, String)>, s: &str, code: bool) {
    // Prefer a word boundary. Preserve all graphemes, even identifiers or
    // CJK runs longer than a full line.
    for line in s.lines() {
        let mut row = String::new();
        let mut columns = 0;
        for word in line.split_inclusive(char::is_whitespace) {
            let width = word
                .graphemes(true)
                .map(|g| if g.is_ascii() { 1 } else { 2 })
                .sum::<usize>();
            if columns > 0 && columns + width > 74 {
                out.push((code, std::mem::take(&mut row)));
                columns = 0;
            }
            for cluster in word.graphemes(true) {
                let width = if cluster.is_ascii() { 1 } else { 2 };
                if columns + width > 74 {
                    out.push((code, std::mem::take(&mut row)));
                    columns = 0;
                }
                row.push_str(cluster);
                columns += width;
            }
            if out.len() >= 512 {
                out.push((
                    false,
                    "More detail available through mlink describe.".into(),
                ));
                return;
            }
        }
        out.push((code, row));
    }
}
