//! A terminal-cell layout shared by painting, focus, scrolling and mouse hits.
use super::*;
use ratatui::{
    style::{Color, Style, Stylize},
    widgets::{Block, Clear},
};
use views::Part;

const fn rgb(n: u32) -> Color {
    Color::Rgb((n >> 16) as u8, (n >> 8) as u8, n as u8)
}
const BASE: Color = rgb(0x101820);
const SIDE: Color = rgb(0x0e161e);
const FOCUS: Color = rgb(0x183747);
const BORDER: Color = rgb(0x2c3c4b);
const QUOTE: Color = rgb(0x172430);
const WHITE: Color = rgb(0xf7f6ff);
const DIM: Color = rgb(0xa4b6c6);
const CYAN: Color = rgb(0x80e0f6);
const GREEN: Color = rgb(0x8ddab3);
const WARN: Color = rgb(0xffc588);

fn ink(color: Color) -> Style {
    Style::default().fg(color)
}
fn strong(c: Color) -> Style {
    ink(c).bold()
}
fn tone(t: Tone) -> Color {
    match t {
        Tone::Good => GREEN,
        Tone::Warn => WARN,
        Tone::Accent => CYAN,
        _ => DIM,
    }
}
fn width(s: &str) -> usize {
    UnicodeWidthStr::width(s)
}
pub(crate) fn clean(s: &str) -> String {
    s.chars()
        .map(|c| match c {
            '\n' | '\r' | '\t' => ' ',
            '\u{061c}'
            | '\u{200e}'
            | '\u{200f}'
            | '\u{202a}'..='\u{202e}'
            | '\u{2066}'..='\u{2069}' => '�',
            c if c.is_control() => '�',
            c => c,
        })
        .collect()
}
fn truncate(s: &str, w: usize) -> String {
    let s = clean(s);
    if width(&s) <= w {
        return s;
    }
    let mut out = String::new();
    let mut used = 0;
    for g in s.graphemes(true) {
        let len = width(g);
        if used + len >= w {
            break;
        }
        out.push_str(g);
        used += len;
    }
    if w > 0 {
        out.push('…');
    }
    out
}
fn wrap(s: &str, w: usize) -> Vec<String> {
    let w = w.max(1);
    let mut lines = vec![];
    for line in s.split('\n') {
        let line = clean(line);
        let mut rest = line.as_str();
        while !rest.is_empty() {
            let mut used = 0;
            let (mut end, mut boundary) = (0, 0);
            for (i, g) in rest.grapheme_indices(true) {
                if used + width(g) > w {
                    break;
                }
                used += width(g);
                end = i + g.len();
                if g == " " {
                    boundary = end;
                }
            }
            if end == rest.len() {
                break;
            }
            if end == 0 {
                end = rest.graphemes(true).next().unwrap().len();
            }
            if boundary > w / 3 && boundary < end {
                end = boundary;
            }
            lines.push(rest[..end].trim_end().to_owned());
            rest = rest[end..].trim_start();
        }
        lines.push(rest.to_owned())
    }
    lines
}

#[derive(Default)]
pub(super) struct Screen {
    pub actions: Vec<Action>,
    pub images: Vec<graphics::Image>,
    pub hits: Vec<(Rect, Action)>,
    pub top: usize,
    pub max: usize,
    pub height: usize,
    pub horizontal: bool,
    pub reveal: bool,
}
impl Screen {
    fn add(&mut self, x: usize, y: usize, w: usize, h: usize, action: Action) {
        if w > 0 && h > 0 {
            self.hits
                .push((Rect::new(x as u16, y as u16, w as u16, h as u16), action));
        }
    }
    pub fn click(&self, x: u16, y: u16) -> Option<Action> {
        self.hits
            .iter()
            .rev()
            .find(|(r, _)| r.contains((x, y).into()))
            .map(|(_, a)| a.clone())
    }
}
#[derive(Default)]
struct Strip {
    bg: Option<Color>,
    spans: Vec<(usize, String, Style)>,
}
struct Canvas {
    w: usize,
    compact: bool,
    tight: bool,
    tall: bool,
    roomy: bool,
    lines: Vec<Strip>,
    areas: Vec<(usize, usize, usize, usize, usize)>,
    cursor: Option<(usize, usize)>,
    focus: Option<(usize, usize)>,
    active: usize,
}
impl Canvas {
    fn new(w: usize, h: usize, at: usize) -> Self {
        Self {
            w,
            compact: w < 58,
            tight: h <= 18,
            tall: h >= 24,
            roomy: h >= 28,
            lines: Vec::new(),
            areas: Vec::new(),
            cursor: None,
            focus: None,
            active: at,
        }
    }
    fn y(&self) -> usize {
        self.lines.len()
    }
    fn line(&mut self) -> usize {
        let n = self.y();
        self.lines.push(Strip::default());
        n
    }
    fn put(&mut self, y: usize, x: usize, s: impl AsRef<str>, style: Style) {
        if x < self.w {
            self.lines[y]
                .spans
                .push((x, truncate(s.as_ref(), self.w - x), style))
        }
    }
    fn text(&mut self, x: usize, s: &str, style: Style) {
        let y = self.line();
        self.put(y, x, s, style)
    }
    fn para(&mut self, x: usize, s: &str, style: Style) {
        for line in wrap(s, self.w.saturating_sub(x)) {
            self.text(x, &line, style)
        }
    }
    fn gap(&mut self) {
        if !self.tight && self.lines.last().is_some_and(|l| !l.spans.is_empty()) {
            self.line();
        }
    }
    fn area(&mut self, x: usize, y: usize, w: usize, h: usize, idx: usize) {
        self.areas.push((x, y, w, h, idx));
        if self.active == idx {
            self.focus = Some((y, y + h))
        }
    }
    fn input(&mut self, label: &str, buf: &GraphemeInput, editing: bool) {
        self.gap();
        let color = if editing { CYAN } else { BORDER };
        let outline = "─".repeat(self.w.saturating_sub(2));
        if !self.tight {
            self.text(0, &format!("┌{outline}┐"), ink(color));
        }
        let y = self.line();
        let indicator = if label.starts_with("Search") {
            "/"
        } else {
            "›"
        };
        self.put(y, 0, "│", ink(color));
        self.put(y, 2, indicator, strong(CYAN));
        let hint = if self.w > 65 && indicator == "/" {
            "Esc to close"
        } else {
            ""
        };
        let room = self.w.saturating_sub(7 + width(hint));
        let front = clean(&buf.text[..buf.cursor_byte_index()]);
        let mut start = front.len();
        let mut cursor = 0;
        for (i, g) in front.grapheme_indices(true).rev() {
            if cursor + width(g) >= room {
                break;
            }
            cursor += width(g);
            start = i;
        }
        let text = if buf.text.is_empty() {
            label.into()
        } else {
            format!(
                "{}{}",
                &front[start..],
                clean(&buf.text[buf.cursor_byte_index()..])
            )
        };
        self.put(
            y,
            4,
            truncate(&text, room),
            ink(if buf.text.is_empty() { DIM } else { WHITE }),
        );
        if !hint.is_empty() {
            self.put(y, self.w - width(hint) - 2, hint, ink(DIM));
        }
        self.put(y, self.w - 1, "│", ink(color));
        if editing {
            self.cursor = Some((4 + cursor, y));
            self.focus = Some((y, y + 1));
        }
        if !self.tight {
            self.text(0, &format!("└{outline}┘"), ink(color));
        }
    }
    fn row(&mut self, idx: usize, row: (&str, &str, &str, &str, &str, Tone)) {
        let (icon, kind, title, desc, tag, state) = row;
        let active = idx == self.active;
        let y = self.line();
        let left = if self.compact { 3 } else { 4 };
        let mut x = left;
        if !kind.is_empty() {
            self.put(y, x, kind, ink(if kind == "Request" { WARN } else { DIM }));
            if !self.compact {
                x += 13;
            }
        }
        let title_y = if self.compact && !kind.is_empty() {
            self.line()
        } else {
            y
        };
        let stack = !tag.is_empty() && (self.compact || width(tag) + x + 20 > self.w);
        let end = if tag.is_empty() || stack {
            self.w - 1
        } else {
            self.w - width(tag) - 3
        };
        let space = end.saturating_sub(x);
        self.put(
            title_y,
            x,
            truncate(title, space),
            strong(if active { rgb(0xb5f2ff) } else { WHITE }),
        );
        if !desc.is_empty() {
            let style = ink(if active { rgb(0xc0d7e1) } else { DIM });
            if self.compact && !self.tight {
                let lines = wrap(desc, space);
                let n = lines.len().min(3);
                for (i, l) in lines.iter().take(n).enumerate() {
                    if i == n - 1 && lines.len() > n {
                        self.text(x, &truncate(&lines[i..].join(" "), space), style)
                    } else {
                        self.text(x, l, style)
                    }
                }
            } else {
                self.text(x, &truncate(desc, space), style);
            }
        }
        if !tag.is_empty() {
            let c = match state {
                Tone::Good | Tone::Warn => tone(state),
                _ if active => CYAN,
                _ => tone(state),
            };
            if stack {
                self.text(left, tag, ink(c));
            } else {
                self.put(y, self.w - width(tag) - 1, tag, ink(c));
            }
        }
        let last = self.y();
        if active {
            for line in y..last {
                self.lines[line].bg = Some(FOCUS);
                self.put(line, 0, "▌", ink(CYAN))
            }
        }
        let marker = if active { "❯" } else { icon };
        self.put(
            y,
            if self.compact { 1 } else { 2 },
            marker,
            strong(if icon == "!" { WARN } else { CYAN }),
        );
        self.area(0, y, self.w, last - y, idx);
        if self.tall && (!kind.is_empty() && !self.compact || !desc.is_empty()) {
            self.line();
        }
    }
    fn buttons(&mut self, b: &[(usize, String, bool)]) {
        self.gap();
        let mut start = 0;
        let mut y = self.line();
        for (idx, name, primary) in b {
            let active = *idx == self.active;
            let size = (width(name) + 4).min(self.w);
            if start + size > self.w {
                start = 0;
                y = self.line();
            }
            let text = truncate(name, size.saturating_sub(4));
            let color = if active { CYAN } else { rgb(0xc0d0dc) };
            let (v, style) = if active && *primary {
                (format!("  {text}  "), strong(BASE).bg(CYAN))
            } else {
                (
                    format!("[ {text} ]"),
                    if active {
                        strong(color).bg(FOCUS)
                    } else {
                        ink(color)
                    },
                )
            };
            self.put(y, start, &v, style);
            self.area(start, y, size, 1, *idx);
            start += size + if self.compact { 1 } else { 2 };
        }
    }

    fn compose(&mut self, parts: &[Part], s: &TuiState) {
        let mut facts = false;
        for part in parts {
            match part {
                Part::Title(title, sub) => {
                    if self.y() > 0 {
                        self.gap()
                    }
                    self.para(0, title, strong(WHITE));
                    if !sub.is_empty() {
                        self.para(0, sub, ink(DIM));
                    }
                }
                Part::Group(name) => {
                    self.gap();
                    let label = name.to_uppercase();
                    let y = self.line();
                    self.put(y, 0, &label, strong(rgb(0xa1b8c9)));
                    let from = width(&label) + 2;
                    self.put(
                        y,
                        from,
                        "─".repeat(self.w.saturating_sub(from)),
                        ink(BORDER),
                    );
                    if self.roomy && !self.compact && !matches!(s.tab, Tab::Apps | Tab::Playground)
                    {
                        self.line();
                    }
                }
                Part::Crumb(first, second) => {
                    let y = self.line();
                    self.put(y, 0, first, ink(DIM));
                    if !second.is_empty() {
                        self.put(y, width(first) + 3, "/", ink(DIM));
                        self.put(y, width(first) + 7, second, strong(CYAN));
                    }
                }
                Part::Fact(name, v) => {
                    if !facts {
                        self.gap()
                    }
                    let x = if self.compact {
                        width(name) + 3
                    } else {
                        14.max(width(name) + 2)
                    };
                    let y = self.line();
                    self.put(
                        y,
                        0,
                        if self.compact {
                            format!("{name} ·")
                        } else {
                            name.clone()
                        },
                        ink(DIM),
                    );
                    if x >= self.w - 5 {
                        self.para(2, v, ink(WHITE));
                    } else {
                        for (i, l) in wrap(v, self.w - x).iter().enumerate() {
                            if i > 0 {
                                self.line();
                            }
                            self.put(y + i, x, l, ink(WHITE))
                        }
                    }
                }
                Part::Quote(t, body) => {
                    self.gap();
                    let start = self.y();
                    let pad = if self.compact { 2 } else { 3 };
                    let padded = self.roomy
                        && !self.compact
                        && matches!(
                            s.view.page,
                            Page::Test | Page::Review(_) | Page::Confirm(_) | Page::Ready
                        );
                    if padded {
                        self.line();
                    }
                    for (text, style) in [(t, strong(WHITE)), (body, ink(DIM))] {
                        if !text.is_empty() {
                            for line in wrap(text, self.w - pad - 1) {
                                self.text(pad, &line, style)
                            }
                        }
                    }
                    if padded {
                        self.line();
                    }
                    for i in start..self.y() {
                        self.lines[i].bg = Some(QUOTE);
                        self.put(i, 0, "▌", ink(rgb(0x4c7388)));
                    }
                }
                Part::Note(text, t) => {
                    self.gap();
                    self.para(0, text, ink(tone(*t)));
                }
                Part::Progress(step) => {
                    let mut x = 0;
                    let y = self.line();
                    for (i, label) in ["Choose a service", "Pick a client", "Test connection"]
                        .iter()
                        .enumerate()
                    {
                        if i > 0 {
                            self.put(y, x, " ── ", ink(rgb(0x567586)));
                            x += 4;
                        }
                        let mark = if i < *step {
                            "✓".into()
                        } else {
                            (i + 1).to_string()
                        };
                        let label = if *step == i || self.w >= 60 {
                            format!("{mark} {label}")
                        } else {
                            mark
                        };
                        self.put(y, x, &label, ink(if i == *step { CYAN } else { DIM }));
                        x += width(&label);
                    }
                }
                Part::Input(hint, buf) => self.input(hint, buf, s.editing()),
                Part::Row {
                    idx,
                    icon,
                    kind,
                    title,
                    description,
                    tag,
                    tone,
                } => self.row(*idx, (icon, kind, title, description, tag, *tone)),
                Part::Buttons(buttons) => self.buttons(buttons),
                Part::Code(text) => self.para(0, text, ink(WHITE)),
            }
            facts = matches!(part, Part::Fact(..));
        }
    }
}
fn write(f: &mut Frame, x: usize, y: usize, w: usize, text: &str, style: Style) {
    let area = f.area();
    if y >= area.height as usize || x >= area.width as usize {
        return;
    }
    let limit = w.min(area.width as usize - x);
    f.buffer_mut()
        .set_stringn(x as u16, y as u16, truncate(text, limit), limit, style);
}
fn fill(f: &mut Frame, r: Rect, color: Color) {
    f.render_widget(Block::default().style(Style::default().bg(color)), r);
}
pub(super) use super::graphics::supported as images_supported;

fn top(f: &mut Frame, s: &TuiState, screen: &mut Screen, y: usize, w: usize) {
    let brand = if w < 50 { " LINK" } else { "  ▞ LINK" };
    write(f, 0, y, w, brand, strong(WHITE));
    screen.add(0, y, width(brand), 1, Action::Go(Tab::Connections));
    let start = width(brand) + 2;
    let scope = if s.paired() {
        format!("{} / {}", s.workspace(), s.profile)
    } else {
        s.workspace().into()
    };
    let mut right = w - 1;
    let mut controls = vec![];
    if w >= 61 {
        controls.push(("? Help", Action::Open(Page::Help)))
    }
    if w >= 50 {
        controls.push(("/ Find", Action::Open(Page::Find)))
    }
    if w >= 93 {
        controls.push((
            if s.graphics && images_supported() {
                "Icons on"
            } else {
                "Text only"
            },
            Action::Icons,
        ))
    }
    controls.push((
        if !s.online {
            "Offline"
        } else if !s.gateway {
            "Local"
        } else {
            "Online"
        },
        Action::Reload,
    ));
    for (label, action) in controls {
        right = right.saturating_sub(width(label) + 2);
        write(
            f,
            right,
            y,
            width(label),
            label,
            if action == Action::Reload && !s.online {
                strong(WARN)
            } else {
                ink(DIM)
            },
        );
        screen.add(right, y, width(label), 1, action);
    }
    write(
        f,
        start,
        y,
        right.saturating_sub(start + 1),
        &format!("/  {scope}"),
        ink(DIM),
    );
    screen.add(
        start,
        y,
        right.saturating_sub(start),
        1,
        Action::Open(Page::Workspaces),
    );
}
fn tabs(f: &mut Frame, s: &TuiState, screen: &mut Screen, y: usize, w: usize) {
    let mut x = if w >= 70 { 2 } else { 1 };
    let entries = &Tab::ALL[1..7];
    let total: usize = entries.iter().map(|t| width(t.title()) + 3).sum();
    let start = if total > w {
        entries
            .iter()
            .position(|v| *v == s.tab)
            .unwrap_or_default()
            .saturating_sub(usize::from(w >= 47))
    } else {
        0
    };
    for tab in entries.iter().skip(start) {
        let current = s.tab == *tab;
        let mut name = tab.title().to_owned();
        if *tab == Tab::Approvals && !s.approvals.is_empty() && w > 82 {
            name.push_str(&format!(" ({})", s.approvals.len()))
        }
        let len = width(&name);
        if x + len >= w {
            break;
        }
        write(
            f,
            x,
            y,
            len,
            &name,
            if current { strong(WHITE) } else { ink(DIM) },
        );
        if current {
            write(f, x, y + 1, len, &"━".repeat(len), ink(WHITE))
        }
        screen.add(x.saturating_sub(1), y, len + 2, 2, Action::Go(*tab));
        x += len + if w > 86 { 4 } else { 2 };
    }
    if w > 87 && !entries.contains(&s.tab) {
        let label = s.tab.title();
        write(
            f,
            w - width(label) - 2,
            y,
            width(label),
            label,
            strong(WHITE),
        );
    }
}
// Map semantic ink to the user's chosen appearance in one pass. The same
// cell coordinates and hit targets are used by both themes and NO_COLOR.
fn appearance(f: &mut Frame, s: &TuiState) {
    let plain = std::env::var_os("NO_COLOR").is_some_and(|s| !s.is_empty());
    let (bg, fg, dim, edge, panel, good, warn) = if s.light {
        (
            rgb(0xffffff),
            rgb(0x171717),
            rgb(0x626262),
            rgb(0xe5e5e5),
            rgb(0xf5f5f5),
            rgb(0x06764e),
            rgb(0x904500),
        )
    } else {
        (
            rgb(0x111111),
            rgb(0xf5f5f5),
            rgb(0xaaaaaa),
            rgb(0x404040),
            rgb(0x1c1c1c),
            rgb(0x6fdbad),
            rgb(0xffc476),
        )
    };
    for cell in &mut f.buffer_mut().content {
        let selected = cell.bg == FOCUS || cell.bg == CYAN;
        if plain {
            if selected {
                cell.modifier.insert(ratatui::style::Modifier::REVERSED)
            }
            cell.bg = Color::Reset;
            cell.fg = Color::Reset;
        } else if selected {
            cell.bg = fg;
            cell.fg = bg
        } else {
            cell.fg = match cell.fg {
                DIM => dim,
                BORDER => edge,
                GREEN => good,
                WARN => warn,
                _ => fg,
            };
            cell.bg = if matches!(cell.bg, QUOTE | SIDE) {
                panel
            } else {
                bg
            };
        }
    }
}
/// All six main views share the same cell grid. Rows are indexed by the
/// existing document so mouse targets, confirmation IDs and keys stay in sync.
struct Listing<'a> {
    name: &'a str,
    source: &'a str,
    account: &'a str,
    status: &'a str,
    detail: &'a str,
    hint: &'a str,
    mark: &'a str,
    count: Option<String>,
    color: Color,
}
fn listing<'a>(s: &'a TuiState, doc: &'a Document) -> Option<Vec<Listing<'a>>> {
    use views::{rows, val};
    if !matches!(
        s.tab,
        Tab::Connections
            | Tab::Skills
            | Tab::Agents
            | Tab::Approvals
            | Tab::Activity
            | Tab::Settings
    ) || doc.actions.is_empty()
        || (s.tab == Tab::Connections && s.services.is_empty())
    {
        return None;
    }
    let base = if s.paired() {
        s.workspace()
    } else if s.library["shared"] == true {
        "Workspace"
    } else {
        "Personal"
    };
    let mut group = "";
    let mut output = Vec::new();
    for part in &doc.parts {
        match part {
            Part::Group(name) => group = name,
            Part::Row {
                idx,
                title,
                description,
                tag,
                tone: state,
                ..
            } => {
                if output.len() != *idx {
                    return None;
                }
                let action = doc.actions.get(*idx)?;
                let mut row = Listing {
                    name: title,
                    source: base,
                    account: description,
                    status: tag,
                    detail: description,
                    hint: "",
                    mark: "",
                    count: None,
                    color: tone(*state),
                };
                match (s.tab, action) {
                    (Tab::Connections, Action::Open(Page::Service(address))) => {
                        let svc = s.services.get(*idx).filter(|v| &v["address"] == address)?;
                        row.name = val(svc, "label");
                        row.mark = val(svc, "brand");
                        row.account = library::account(svc);
                        row.status = library::state(svc);
                        row.count = Some(if connections::paused(svc) {
                            "—".to_string()
                        } else {
                            rows(svc, "tools")
                                .iter()
                                .filter(|v| v["policy"] != "block")
                                .count()
                                .to_string()
                        });
                        row.color = if row.status == "Ready" { WHITE } else { WARN };
                        row.detail = if s.technical {
                            address
                        } else if s.paired() {
                            s.profile.as_str()
                        } else if s.library["shared"] == true {
                            "Workspace  /  Gateway operator"
                        } else {
                            "Only you  /  On this computer"
                        };
                        row.hint = if connections::paused(svc) {
                            connections::reason(svc)
                        } else if row.status == "Ready" {
                            "Test this connection directly in Link."
                        } else {
                            "Refresh tools or review changes before use."
                        };
                    }
                    (Tab::Connections, _) => {
                        row.name = "+ Add a connection";
                        row.account = "Client setup is optional.";
                    }
                    (Tab::Skills, Action::Open(Page::Skill(key))) => {
                        let skill = s.skills.get(*idx).filter(|v| &v["key"] == key)?;
                        if !s.technical {
                            row.name = val(skill, "name");
                        }
                        if let Some(source) = skill["app"]["slug"].as_str() {
                            row.source = source;
                        }
                        row.account = if s.paired() {
                            &s.profile
                        } else if s.library["shared"] == true {
                            "Workspace"
                        } else {
                            "Only you"
                        };
                        row.hint =
                            "AVAILABLE INSTRUCTIONS  ·  A skill never grants access to a tool.";
                    }
                    (Tab::Agents, Action::Library("observed", v)) => {
                        row.mark = val(v, "brand");
                        row.source = "Reported";
                        row.hint = "RECENT CLIENT ACTIVITY  ·  Client names are self-reported.";
                    }
                    (Tab::Agents, Action::Open(Page::Agent(id))) => {
                        row.source = "This computer";
                        row.mark = crate::library::marks::client(id);
                        row.hint = "RECENT CLIENT ACTIVITY  ·  Configuration does not imply use.";
                    }
                    (Tab::Agents, _) => {
                        row.source = "Setup";
                        row.account = if matches!(action, Action::Library("manual", _)) {
                            "stdio / HTTP"
                        } else {
                            "Optional"
                        };
                        row.hint = if rows(&s.library, "seen").is_empty() {
                            "RECENT CLIENT ACTIVITY  ·  No requests seen."
                        } else {
                            "RECENT CLIENT ACTIVITY  ·  Select a reported request for details."
                        };
                    }
                    (Tab::Approvals, Action::Open(Page::Review(id))) => {
                        let context = s.requesters.get(id).unwrap_or(&s.identity);
                        row.account = rows(context, "accounts")
                            .first()
                            .and_then(Value::as_str)
                            .or_else(|| context["subject"].as_str())
                            .unwrap_or("Not recorded");
                        row.status = if s.request(id).is_some_and(|p| p.status == "input-required")
                        {
                            "Input required"
                        } else {
                            "Pending"
                        };
                        row.hint = if s.paired() {
                            "An independent reviewer must confirm this request."
                        } else {
                            "Enter to review  ·  c to clear session approvals."
                        };
                    }
                    (Tab::Activity, _) => {
                        row.source = group;
                        row.hint = "Enter to inspect the complete activity record."
                    }
                    (Tab::Settings, _) => {
                        row.source = group;
                        row.hint = "Press ? for all keyboard shortcuts.";
                        row.account = match action {
                            Action::Open(Page::Workspaces) => "Current gateway",
                            Action::Technical => "Tool names and rules",
                            Action::Open(Page::Help) => "Navigation and actions",
                            Action::Open(Page::Diagnostics) => "Health and memory",
                            Action::Theme => "Appearance",
                            Action::Icons => "Service marks",
                            Action::Go(_) => "Developer tools",
                            Action::Library("admin", _) => "Access and membership",
                            _ => description,
                        };
                    }
                    (Tab::Skills, Action::Library("new-skill", _)) => {
                        row.account = if s.library["shared"] == true {
                            "For review"
                        } else {
                            "Only you"
                        };
                        row.status = "Create";
                    }
                    _ => {}
                }
                output.push(row);
            }
            Part::Note(_, Tone::Warn) | Part::Buttons(_) | Part::Input(..) | Part::Code(_) => {
                return None;
            }
            _ => {}
        }
    }
    (output.len() == doc.actions.len()).then_some(output)
}

fn list_table(
    f: &mut Frame,
    s: &TuiState,
    screen: &mut Screen,
    start: usize,
    footer: usize,
    w: usize,
    items: &[Listing],
) {
    let services = s.tab == Tab::Connections;
    let left = if w < 60 { 1 } else { 2 };
    let room = w - 2 * left;
    let status_w = if room >= 67 { 16 } else { 12 };
    let status_x = w - left - status_w;
    let tools_x = status_x.saturating_sub(if services && w >= 58 { 9 } else { 0 });
    let source = (w >= 78).then_some(left + room * 27 / 100);
    let account = (w >= 58).then_some(left + room * if w >= 78 { 49 } else { 33 } / 100);
    let name_x = left + 3;
    let name_end = source.or(account).unwrap_or(status_x);
    let area = footer.saturating_sub(start);
    let preview = if area >= 13 {
        6
    } else if area >= 8 {
        4
    } else {
        0
    };
    let active = s.view.at.min(items.len() - 1);
    // The add shortcut is always available in the key bar. Reveal its extra
    // keyboard row on selection, including after End and cycling upward.
    let n = if services && active < s.services.len() {
        s.services.len()
    } else {
        items.len()
    };
    let header_height = if area >= 19 { 2 } else { 1 };
    let list_height = area.saturating_sub(preview + header_height);
    let stride = if list_height >= 12 && n <= list_height / 2 {
        2
    } else {
        1
    };
    let visible = (list_height / stride).max(1);
    let first = active
        .saturating_sub(visible - 1)
        .min(n.saturating_sub(visible));
    let header = if services {
        "SERVICE".into()
    } else {
        s.tab.title().to_ascii_uppercase()
    };
    write(f, name_x, start, room, &header, ink(DIM));
    if let Some(x) = source {
        write(f, x, start, room, "SOURCE", ink(DIM));
    }
    if let Some(x) = account {
        let heading = match s.tab {
            Tab::Settings => "SETTING",
            Tab::Agents => "DETAILS",
            Tab::Activity => "WHEN / DETAILS",
            Tab::Skills => "ACCESS",
            _ => "ACCOUNT",
        };
        write(
            f,
            x,
            start,
            tools_x.saturating_sub(x + 1),
            heading,
            ink(DIM),
        );
        if services {
            write(f, tools_x, start, 8, "TOOLS", ink(DIM));
        }
    }
    write(f, status_x, start, status_w, "STATUS", ink(DIM));
    let graphics = s.graphics && images_supported();
    for (i, item) in items.iter().enumerate().take(n).skip(first).take(visible) {
        let y = start + header_height + (i - first) * stride;
        if i == active {
            fill(f, Rect::new(left as u16, y as u16, room as u16, 1), FOCUS);
            write(f, left + 1, y, 1, "›", strong(WHITE));
        }
        let mut x = name_x;
        if graphics && crate::library::marks::names().get(item.mark).is_some() {
            screen.images.push((item.mark.to_owned(), name_x, y));
            x += 3;
        }
        write(
            f,
            x,
            y,
            name_end.saturating_sub(x + 1),
            item.name,
            strong(WHITE),
        );
        if let Some(x) = source {
            write(
                f,
                x,
                y,
                account.unwrap_or(status_x).saturating_sub(x + 1),
                item.source,
                ink(DIM),
            );
        }
        if let Some(x) = account {
            write(
                f,
                x,
                y,
                tools_x.saturating_sub(x + 1),
                item.account,
                ink(WHITE),
            );
            if let Some(n) = &item.count {
                write(f, tools_x, y, 8, n, ink(DIM));
            }
        }
        write(f, status_x, y, status_w, item.status, ink(item.color));
        screen.add(left, y, room, 1, Action::Select(i));
    }
    screen.top = first;
    screen.max = n.saturating_sub(visible);
    screen.height = visible;
    if first > 0 {
        write(f, w - 1, start + header_height, 1, "↑", ink(DIM));
    }
    if first + visible < n {
        write(f, w - 1, footer - preview - 1, 1, "↓", ink(DIM));
    }
    if preview > 0 {
        let y = footer - preview;
        let item = &items[active];
        write(f, 0, y, w, &"─".repeat(w), ink(BORDER));
        let extra = if item.account == item.detail || item.account.is_empty() {
            item.source
        } else {
            item.account
        };
        write(
            f,
            left,
            y + 1,
            room,
            &format!("{}  /  {}", item.name, extra),
            strong(WHITE),
        );
        let description = if services && s.paired() && !s.technical {
            format!("{}  /  {} · {}", s.workspace(), s.name, s.profile)
        } else {
            item.detail.to_string()
        };
        write(f, left, y + 2, room, &description, ink(DIM));
        if preview >= 6 {
            write(f, left, y + 3, room, item.hint, ink(WHITE));
            if s.tab == Tab::Agents
                && s.clients
                    .iter()
                    .any(|c| c["connected"] == true && c["current"] != true)
            {
                write(
                    f,
                    left,
                    y + 4,
                    room,
                    "Unmanaged or modified client entries will be preserved.",
                    ink(DIM),
                );
            }
        }
    }
}
fn bottom(f: &mut Frame, s: &TuiState, screen: &mut Screen, y: usize, w: usize, show_menu: bool) {
    let mut x = if w < 55 { 1 } else { 2 };
    let mut hints = Vec::new();
    let page = &s.view.page;
    let main = *page == Page::Main && s.delete.is_none();
    let editing = s.editing();
    let selected = if s.view.filtering || s.focus == FocusMode::SearchInput {
        Action::Filter
    } else if main && s.tab == Tab::Apps {
        Action::LoadTool(s.selected_tool)
    } else {
        screen
            .actions
            .get(s.view.at)
            .cloned()
            .unwrap_or(Action::Back)
    };
    let primary = if main && s.tab == Tab::Playground {
        if editing {
            Action::Execute
        } else {
            Action::Edit
        }
    } else {
        selected
    };
    if show_menu && (!editing || *page == Page::Find) {
        hints.push(("≡", "Menu", Action::Open(Page::Menu)));
    }
    if !show_menu && (!editing || *page == Page::Find) && !screen.actions.is_empty() {
        hints.push((
            if screen.horizontal {
                "← →"
            } else {
                "↑ ↓"
            },
            "Select",
            Action::Scroll(1),
        ));
    }
    if screen.reveal {
        hints.push(("Enter", "Read more", Action::ReadMore));
    } else if main && s.tab == Tab::Playground {
        if !editing {
            hints.push(("e", "Edit", Action::Edit));
        }
        hints.push(("Ctrl+R", "Run", Action::Execute));
    } else if !screen.actions.is_empty() || editing {
        hints.push((
            "Enter",
            if s.view.filtering || s.focus == FocusMode::SearchInput {
                "Apply"
            } else if screen.horizontal {
                "Choose"
            } else {
                "Open"
            },
            primary,
        ));
    }
    if main && !editing {
        if s.tab == Tab::Connections {
            if let Some((service, _)) = s.selection() {
                if connections::paused(service) {
                    hints.push((
                        "a",
                        "Sign in",
                        Action::Open(Page::SignIn(views::val(service, "address").into())),
                    ))
                } else {
                    hints.push((
                        "a",
                        "Test access",
                        Action::Library("probe", service["address"].clone()),
                    ))
                }
            }
            hints.push(("+", "Add", Action::Open(Page::Setup)));
        } else if s.tab == Tab::Skills && s.library["publish"] == true {
            hints.push(("+", "Add", Action::Library("new-skill", Value::Null)))
        } else if s.tab == Tab::Agents {
            hints.push(("+", "Add", Action::Library("guides", Value::Null)))
        }
        hints.push((
            "m",
            if w < 85 { "Menu" } else { "More" },
            Action::Open(Page::Menu),
        ));
    }
    if !main || s.tab == Tab::Home || editing {
        hints.push(("Esc", "Back", Action::Back));
    }
    if !editing
        && matches!(page, Page::Main | Page::Tool(_) | Page::Service(_))
        && s.tab == Tab::Connections
    {
        if let Some((service, _)) = s.selection() {
            let id = views::val(service, "address");
            if !s.paired() && service["capabilities"]["access"] == true {
                hints.push(("p", "Access", Action::Access));
            }
            if !s.paired() && service["capabilities"]["refresh"] == true {
                hints.push(("f", "Refresh", Action::Manage(id.into(), "refresh")));
            }
            if service["auth"]["canRefresh"] == true && s.gateway {
                if service["auth"]["pendingUntil"].is_string() {
                    hints.push(("x", "Cancel", Action::Manage(id.into(), "cancel")));
                } else {
                    hints.push(("u", "Renew", Action::Manage(id.into(), "auto")));
                    hints.push(("b", "Sign in", Action::Manage(id.into(), "browser")));
                }
            }
        }
        if !matches!(page, Page::Tool(_)) {
            hints.push(("Ctrl+F", "Filter", Action::Filter));
        }
    }
    if !editing && main && matches!(s.tab, Tab::Skills | Tab::Apps) {
        hints.push(("Ctrl+F", "Filter", Action::Filter));
    }
    if !editing && main && matches!(s.tab, Tab::Apps | Tab::Accounts) && !s.paired() {
        hints.push(("d", "Delete", Action::Remove));
    }
    let right = if w >= 42 { w - 8 } else { w - 2 };
    for (k, label, a) in hints {
        let len = width(k) + 1 + width(label);
        if x + len > right {
            continue;
        }
        write(f, x, y, w, k, strong(CYAN));
        write(f, x + width(k) + 1, y, w, label, ink(DIM));
        screen.add(x, y, len, 1, a);
        x += len + if w < 54 { 1 } else { 3 };
    }
    if w >= 42 && *page != Page::Help {
        write(f, right, y, 1, "?", strong(CYAN));
        write(f, right + 2, y, 4, "Help", ink(DIM));
        screen.add(right, y, 6, 1, Action::Open(Page::Help));
    }
}

pub(super) fn draw(f: &mut Frame, s: &TuiState) -> Screen {
    let area = f.area();
    let w = area.width as usize;
    let h = area.height as usize;
    f.render_widget(Clear, area);
    fill(f, area, BASE);
    let mut screen = Screen::default();
    if w < 32 || h < 10 {
        write(f, 0, 0, w, "LINK · Resize to 32 × 10", strong(CYAN));
        write(f, 0, 1, w, "Ctrl+C to quit", ink(DIM));
        return screen;
    }
    let top_y = usize::from(h >= 27);
    top(f, s, &mut screen, top_y, w);
    write(f, 0, top_y + 1, w, &"─".repeat(w), ink(BORDER));
    let bottom_y = h - 1 - usize::from(h >= 27);
    let message = !s.status_msg.is_empty();
    let footer = bottom_y - 1 - usize::from(message);
    write(f, 0, footer, w, &"─".repeat(w), ink(BORDER));
    let nav = 0;
    let has_tabs = h >= 14;
    if has_tabs {
        write(f, 0, top_y + 3, w, &"─".repeat(w), ink(BORDER));
        tabs(f, s, &mut screen, top_y + 2, w);
    }
    let horizontal_pad = if w >= 102 {
        4
    } else if w >= 55 {
        2
    } else {
        1
    };
    let mut left = nav + horizontal_pad;
    let start = top_y + 2 + usize::from(h >= 18) + if has_tabs { 2 } else { 0 };
    let doc = s.document();
    if s.view.page == Page::Main
        && !s.show_help
        && !s.view.filtering
        && s.view.query.text.is_empty()
        && s.delete.is_none()
        && s.online
        && let Some(items) = listing(s, &doc)
    {
        list_table(f, s, &mut screen, start, footer, w, &items);
        screen.actions = doc.actions;
        if message {
            write(f, 1, footer + 1, w - 2, &s.status_msg, ink(WARN));
        }
        bottom(f, s, &mut screen, bottom_y, w, false);
        appearance(f, s);
        return screen;
    }
    if s.tab == Tab::Apps && s.view.page == Page::Main && s.delete.is_none() && w >= 108 && h >= 16
    {
        // The application and selected tool remain visible together on wide terminals.
        let side = (w / 5).min(34);
        write(f, left, start, side, "INSTALLED APPS", strong(DIM));
        let visible = (footer - start - 2) / 2;
        let first = s
            .selected_app
            .saturating_sub(visible / 2)
            .min(s.apps.len().saturating_sub(visible));
        for (i, app) in s.apps.iter().enumerate().skip(first).take(visible) {
            let y = start + 2 + (i - first) * 2;
            let active = s.selected_app == i;
            if active {
                fill(f, Rect::new(left as u16, y as u16, side as u16, 2), FOCUS);
            }
            write(
                f,
                left,
                y,
                side,
                &format!("{} {}", if active { "❯" } else { " " }, app.name),
                strong(if active { CYAN } else { WHITE }),
            );
            write(f, left + 2, y + 1, side - 2, &app.slug, ink(DIM));
            screen.add(left, y, side, 2, Action::SelectApp(i));
        }
        left += side + 3;
    }
    let active = if s.tab == Tab::Apps && s.view.page == Page::Main {
        doc.actions
            .iter()
            .position(|a| matches!(a,Action::LoadTool(i) if *i==s.selected_tool))
            .unwrap_or(0)
    } else {
        s.view.at.min(doc.actions.len().saturating_sub(1))
    };
    let mut c = Canvas::new(w - left - horizontal_pad, h, active);
    c.compose(&doc.parts, s);
    screen.actions = doc.actions;
    screen.horizontal = doc.horizontal;
    let height = footer - start;
    screen.height = height;
    screen.max = c.y().saturating_sub(height);
    let auto = c
        .focus
        .map(|(a, b)| b.saturating_sub(height).min(a))
        .unwrap_or_default();
    let auto = if screen.horizontal && !s.editing() && s.view.at == 0 && !s.view.more {
        0
    } else {
        auto
    };
    let mut scroll = s.view.scroll.unwrap_or(auto).min(screen.max);
    if s.tab == Tab::Playground && s.view.page == Page::Main {
        scroll = (s.playground_scroll as usize).min(screen.max);
    }
    if s.editing()
        && let Some((x, y)) = c.cursor
    {
        if y < scroll || y >= scroll + height {
            scroll = y.saturating_sub(1);
        }
        f.set_cursor_position(((left + x) as u16, (start + y - scroll) as u16));
    }
    screen.top = scroll;
    screen.reveal = screen.horizontal
        && !s.editing()
        && c.focus
            .is_some_and(|(a, b)| a < scroll || b > scroll + height);
    for (i, line) in c.lines.iter().skip(scroll).take(height).enumerate() {
        let y = start + i;
        if let Some(bg) = line.bg {
            fill(f, Rect::new(left as u16, y as u16, c.w as u16, 1), bg)
        }
        for (x, text, style) in &line.spans {
            write(f, left + *x, y, c.w.saturating_sub(*x), text, *style);
        }
    }
    for (x, y, len, tall, idx) in c.areas {
        let first = y.max(scroll);
        let last = (y + tall).min(scroll + height);
        if last > first {
            screen.add(
                left + x,
                start + first - scroll,
                len,
                last - first,
                Action::Select(idx),
            )
        }
    }
    if scroll > 0 {
        write(f, w - 1, start, 1, "↑", ink(CYAN));
    }
    if scroll < screen.max {
        write(f, w - 1, footer - 1, 1, "↓", ink(CYAN));
    }
    if message {
        write(f, 1, footer + 1, w - 2, &s.status_msg, ink(WARN));
    }
    bottom(f, s, &mut screen, bottom_y, w, false);
    appearance(f, s);
    screen
}

pub(super) fn waiting(f: &mut Frame, workspace: &str, title: &str, cancel: bool, leaving: bool) {
    let area = f.area();
    fill(f, area, BASE);
    let w = area.width.saturating_sub(3) as usize;
    let y = area.height.saturating_sub(3) as usize / 2;
    write(f, 2, 0, w, &format!("LINK  │  {workspace}"), strong(CYAN));
    write(f, 2, y, w, title, strong(WHITE));
    write(
        f,
        2,
        y + 2,
        w,
        if leaving {
            "Finishing this action before closing…"
        } else if cancel {
            "Esc to cancel"
        } else {
            "Waiting for confirmation from the gateway…"
        },
        ink(DIM),
    );
}
