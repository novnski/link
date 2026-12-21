use super::*;
use surface::{Frame, Icon, Ink, Layer, Rect, font, rect};

#[derive(Clone, Copy)]
pub struct Palette {
    pub bg: Ink,
    pub header: Ink,
    pub field: Ink,
    pub text: Ink,
    pub secondary: Ink,
    pub muted: Ink,
    pub line: Ink,
    pub edge: Ink,
    pub hover: Ink,
    pub selected: Ink,
    pub accent: Ink,
    pub primary: Ink,
    pub ok: Ink,
    pub warning: Ink,
    pub danger: Ink,
    pub terminal: Ink,
    pub network: Ink,
    pub dark: bool,
}
impl Palette {
    fn new(dark: bool) -> Self {
        if dark {
            Self {
                bg: 0x18191cff,
                header: 0x1d1e22ff,
                field: 0x222329ff,
                text: 0xf3f3f7ff,
                secondary: 0xc7c9d1ff,
                muted: 0x989ba7ff,
                line: 0x303137ff,
                edge: 0x42434bff,
                hover: 0x26272eff,
                selected: 0x302d46ff,
                accent: 0xb3a8ffff,
                primary: 0x6954dfff,
                ok: 0x69d7adff,
                warning: 0xffc375ff,
                danger: 0xff9191ff,
                network: 0x8bc8ffff,
                terminal: 0xc2acffff,
                dark,
            }
        } else {
            Self {
                bg: 0xfefeffff,
                header: 0xf7f7faff,
                field: 0xf4f5f8ff,
                text: 0x20212aff,
                secondary: 0x424551ff,
                muted: 0x676c7bff,
                line: 0xe8e9edff,
                edge: 0xd9dbe3ff,
                hover: 0xf2f3f8ff,
                selected: 0xeeecffff,
                accent: 0x614bcaff,
                primary: 0x624ed7ff,
                ok: 0x117b58ff,
                warning: 0x975009ff,
                danger: 0xb82832ff,
                network: 0x2369b4ff,
                terminal: 0x7052c4ff,
                dark,
            }
        }
    }
}
pub fn fade(ink: Ink, opacity: u8) -> Ink {
    (ink & 0xffffff00) | opacity as u32
}
#[derive(Clone, Copy)]
pub struct Layout {
    pub window: Rect,
    pub body: Rect,
    pub p: Palette,
    pub pad: f32,
    pub small: bool,
    pub active: bool,
    pub full: bool,
    pub tools: f32,
    pub access: f32,
    pub renewed: f32,
    pub action: f32,
    pub namespace: Option<f32>,
}
impl Layout {
    pub fn new(window: &Window) -> Self {
        let viewport = window.viewport_size();
        let width: f32 = viewport.width.into();
        let height: f32 = viewport.height.into();
        let small = width < 855.;
        let pad = if small {
            18.
        } else {
            30.0_f32.max(((width - 1350.) / 2.).floor())
        };
        let right = width - pad;
        let action = right - 34.;
        let renewed = action - if small { 166. } else { 200. };
        let access = renewed - if small { 144. } else { 178. };
        let tools = access - if small { 60. } else { 80. };
        let namespace = (width >= 1060.).then_some(pad + ((tools - pad) * 0.50).round());
        let body = rect(0., 153., width, (height - 153. - 44.).max(0.));
        let p = Palette::new(matches!(
            window.appearance(),
            gpui::WindowAppearance::Dark | gpui::WindowAppearance::VibrantDark
        ));
        Self {
            window: rect(0., 0., width, height),
            body,
            p,
            pad,
            small,
            namespace,
            active: window.is_window_active(),
            full: window.is_fullscreen(),
            tools,
            access,
            renewed,
            action,
        }
    }
}
pub enum Kind {
    Connection(usize),
    Settings(usize),
    Tool(usize, usize),
}
pub struct Row {
    pub top: f32,
    pub height: f32,
    pub kind: Kind,
}
impl Row {
    pub fn target(&self) -> Option<Target> {
        match self.kind {
            Kind::Connection(i) => Some(Target::Server(i)),
            Kind::Settings(_) => None,
            Kind::Tool(i, t) => Some(Target::Tool(i, t)),
        }
    }
}
#[derive(Default)]
pub struct Rows {
    pub items: Vec<Row>,
    pub height: f32,
    pub count: usize,
    pub tools: usize,
}
impl Rows {
    fn push(&mut self, kind: Kind, height: f32) {
        self.items.push(Row {
            top: self.height,
            height,
            kind,
        });
        self.height += height;
    }
    pub fn targets(&self) -> impl Iterator<Item = Target> + Clone + '_ {
        self.items.iter().filter_map(|r| r.target())
    }
    pub fn from_catalog(
        catalog: &Catalog,
        query: &str,
        expanded: Option<usize>,
        attention: bool,
    ) -> Self {
        let mut rows = Rows::default();
        let q = query.trim().to_lowercase();
        for (i, s) in catalog.servers.iter().enumerate() {
            if attention && !s.auth.warning() {
                continue;
            }
            let mut matching = Vec::new();
            let mut whole = true;
            if !q.is_empty() {
                let name = format!("{} {} {}", s.label, s.address, s.transport()).to_lowercase();
                let missing = q
                    .split_whitespace()
                    .filter(|term| !name.contains(*term))
                    .collect::<Vec<_>>();
                if !missing.is_empty() {
                    whole = false;
                    for (j, t) in s.tools.iter().enumerate() {
                        let path = t.path.to_lowercase();
                        if missing.iter().all(|term| path.contains(term)) {
                            matching.push(j);
                        }
                    }
                    if matching.is_empty() {
                        continue;
                    }
                }
            }
            rows.count += 1;
            rows.tools += if whole { s.tools.len() } else { matching.len() };
            rows.push(Kind::Connection(i), 56.);
            if expanded == Some(i) || !whole {
                rows.push(Kind::Settings(i), 46.);
                if whole {
                    for j in 0..s.tools.len() {
                        rows.push(Kind::Tool(i, j), 38.);
                    }
                } else {
                    for j in matching {
                        rows.push(Kind::Tool(i, j), 38.);
                    }
                }
            }
        }
        rows
    }
}

impl Panel {
    pub fn frame(&mut self, l: Layout) -> Frame {
        let mut f = Frame::new(l.window, l.body);
        self.header(&mut f.chrome, l);
        if self.rows.items.is_empty() {
            self.empty(&mut f.body, l);
        } else {
            let start = self
                .rows
                .items
                .partition_point(|r| r.top + r.height <= self.scroll);
            for (index, row) in self.rows.items.iter().enumerate().skip(start) {
                let y = l.body.y + (row.top - self.scroll).round();
                if y >= l.body.bottom() {
                    break;
                }
                match row.kind {
                    Kind::Connection(i) => {
                        let open = self
                            .rows
                            .items
                            .get(index + 1)
                            .is_some_and(|r| matches!(r.kind, Kind::Settings(_)));
                        self.connection(&mut f.body, l, y, i, open)
                    }
                    Kind::Settings(i) => self.settings(&mut f.body, l, y, i),
                    Kind::Tool(i, j) => self.tool(&mut f.body, l, y, i, j),
                }
            }
            if self.rows.height > l.body.h {
                let height = (l.body.h * l.body.h / self.rows.height).max(28.);
                let top =
                    l.body.y + (l.body.h - height) * self.scroll / (self.rows.height - l.body.h);
                f.body.block(
                    rect(l.window.w - 6., top, 3., height),
                    fade(l.p.muted, 105),
                    1.5,
                    0,
                );
            }
        }
        self.footer(&mut f.chrome, l);
        self.draw_overlay(&mut f.overlay, l);
        f
    }
    fn header(&self, d: &mut Layer, l: Layout) {
        let p = l.p;
        let width = l.window.w;
        d.block(l.window, p.bg, 0., 0);
        d.block(rect(0., 0., width, 48.), p.header, 0., 0);
        d.block(rect(0., 48., width, 1.), p.line, 0., 0);
        #[cfg(target_os = "macos")]
        {
            d.hit(
                rect(87., 0., width - 284., 47.),
                "Move window",
                Command::Drag,
            );
            let highlight = self
                .hover
                .is_some_and(|c| c.window_control() && c != Command::Drag);
            if !l.full {
                for (i, (label, cmd, ink, icon)) in [
                    ("Close", Command::Close, 0xff5f57ff, Icon::Close),
                    ("Minimize", Command::Hide, 0xffbd2eff, Icon::Minimize),
                    ("Full screen", Command::Zoom, 0x28c840ff, Icon::Expand),
                ]
                .into_iter()
                .enumerate()
                {
                    let x = 17. + i as f32 * 20.;
                    d.block(
                        rect(x, 18., 12., 12.),
                        if l.active || highlight {
                            ink
                        } else {
                            fade(p.muted, 98)
                        },
                        6.,
                        0,
                    );
                    if highlight {
                        d.icon(x + 0.5, 24., 11., icon, 0x411b16d0);
                    }
                    d.hit(rect(x - 4., 10., 20., 28.), label, cmd);
                }
            } else {
                d.icon(17., 24., 16., Icon::Expand, p.secondary);
                d.hit(rect(9., 7., 35., 34.), "Exit full screen", Command::Zoom);
            }
        }
        if let Some(context) = &self.catalog.context {
            d.text(
                rect(130., 0., width - 316., 48.),
                context,
                font(13.).medium().center(),
                p.text,
            );
        } else {
            let mark = (width / 2. - 28.).floor();
            d.icon(mark, 24., 21., Icon::LinkBase, p.accent);
            d.icon(
                mark,
                24.,
                21.,
                Icon::LinkTop,
                if p.dark { 0x93cfffff } else { 0x2376caff },
            );
            d.text(
                rect(mark + 27., 0., 70., 48.),
                "Link",
                font(15.).bold(),
                p.text,
            );
        }
        let status = if self.online {
            "Gateway online"
        } else if self.loaded {
            "Reconnecting"
        } else {
            "Connecting…"
        };
        let color = if self.online { p.ok } else { p.warning };
        d.block(rect(width - 172., 21., 7., 7.), color, 3.5, 0);
        d.text(
            rect(width - 158., 0., 98., 48.),
            status,
            font(12.).medium(),
            p.secondary,
        );
        d.block(rect(width - 58., 15., 1., 18.), p.edge, 0., 0);
        self.icon_button(
            d,
            rect(width - 48., 8., 32., 32.),
            Icon::Reload,
            "Reload connections",
            Command::Reload,
            p,
        );
        d.text(
            rect(l.pad, 63., 184., 46.),
            "Connections",
            font(26.).bold(),
            p.text,
        );
        let count = self.rows.count.to_string();
        let badge = if self.rows.count > 99 { 43. } else { 33. };
        d.block(rect(l.pad + 163., 75., badge, 23.), p.field, 7., 0);
        d.text(
            rect(l.pad + 163., 75., badge, 23.),
            count,
            font(13.).medium().center(),
            p.secondary,
        );
        let has_warning = self.catalog.servers.iter().any(|s| s.auth.warning()) || self.attention;
        let width_search = if l.small { 222. } else { 270. };
        let x = width - l.pad - width_search;
        if has_warning {
            let field = rect(x - 46., 69., 35., 35.);
            let hover = self.hover == Some(Command::Problems);
            d.block(
                field,
                if self.attention {
                    p.selected
                } else if hover {
                    p.hover
                } else {
                    p.bg
                },
                9.,
                if self.attention { p.accent } else { p.edge },
            );
            d.icon(
                field.x + 8.,
                86.5,
                19.,
                Icon::Filter,
                if self.attention {
                    p.accent
                } else {
                    p.secondary
                },
            );
            d.block(rect(field.x + 24., 74., 6., 6.), p.warning, 3., 0);
            d.hit(
                field,
                "Filter connections that need attention",
                Command::Problems,
            )
        }
        let search = rect(x, 69., width_search, 35.);
        d.block(
            search,
            p.field,
            9.,
            if self.searching { p.accent } else { p.edge },
        );
        d.icon(x + 10., 86., 17., Icon::Search, p.muted);
        let area = rect(x + 34., 69., width_search - 64., 35.);
        if self.query.is_empty() {
            if self.searching {
                d.block(rect(area.x - 2., 78., 1., 17.), p.accent, 0., 0);
            }
            d.text(
                area,
                if l.small {
                    "Search"
                } else {
                    "Search connections and tools"
                },
                font(13.),
                p.muted,
            );
            d.text(
                rect(search.right() - 36., 69., 28., 35.),
                format!("{SHORTCUT}F"),
                font(12.).center(),
                p.muted,
            );
        } else {
            if self.select_all {
                d.block(
                    rect(area.x - 1., 75., area.w, 22.),
                    fade(p.accent, 70),
                    3.,
                    0,
                );
            }
            if self.searching && !self.select_all {
                let before = &self.query[..self.cursor];
                let after = &self.query[self.cursor..];
                let n = (area.w / 7.8) as usize;
                let skip = before
                    .graphemes(true)
                    .count()
                    .saturating_sub(n.saturating_sub(2));
                let start = before
                    .grapheme_indices(true)
                    .nth(skip)
                    .map(|(i, _)| i)
                    .unwrap_or(0);
                d.text(
                    area,
                    format!("{}│{after}", &before[start..]),
                    font(12.5).code(),
                    p.text,
                );
            } else {
                d.text(area, &self.query, font(13.), p.text);
            }
            self.icon_button(
                d,
                rect(search.right() - 30., 74., 24., 24.),
                Icon::Close,
                "Clear search",
                Command::Clear,
                p,
            );
        }
        d.hit(
            rect(
                x,
                69.,
                width_search - if self.query.is_empty() { 0. } else { 30. },
                35.,
            ),
            "Search connections and tools",
            Command::Search,
        );
        let heading = font(12.).medium();
        d.text(
            rect(l.pad + 22., 116., l.tools - l.pad - 28., 36.),
            "Name",
            heading,
            p.muted,
        );
        if let Some(x) = l.namespace {
            d.text(
                rect(x, 116., l.tools - x - 12., 36.),
                "Namespace",
                heading,
                p.muted,
            );
        }
        d.text(rect(l.tools, 116., 60., 36.), "Tools", heading, p.muted);
        d.text(rect(l.access, 116., 130., 36.), "Access", heading, p.muted);
        d.text(
            rect(l.renewed, 116., 150., 36.),
            "Last refresh",
            heading,
            p.muted,
        );
        d.block(rect(l.pad, 152., width - 2. * l.pad, 1.), p.edge, 0., 0);
    }
    pub fn icon_button(
        &self,
        d: &mut Layer,
        b: Rect,
        icon: Icon,
        name: impl Into<String>,
        cmd: Command,
        p: Palette,
    ) {
        let hover = self.hover == Some(cmd);
        d.block(b, if hover { p.hover } else { 0 }, 7., 0);
        d.icon(
            b.x + (b.w - 16.) / 2.,
            b.y + b.h / 2.,
            16.,
            icon,
            if hover { p.text } else { p.secondary },
        );
        d.hit(b, name, cmd);
    }
    fn footer(&self, d: &mut Layer, l: Layout) {
        let p = l.p;
        let y = l.body.bottom();
        let w = l.window.w;
        d.block(rect(0., y, w, 44.), p.header, 0., 0);
        d.block(rect(0., y, w, 1.), p.line, 0., 0);
        if !self.message.is_empty() {
            d.text(
                rect(l.pad, y, w - 2. * l.pad, 44.),
                &self.message,
                font(12.).medium(),
                p.secondary,
            );
        } else if !self.online {
            d.text(
                rect(l.pad, y, w - 2. * l.pad, 44.),
                if gateway::paired() {
                    "Waiting for the selected gateway…"
                } else {
                    "Waiting for the local gateway…"
                },
                font(12.),
                p.warning,
            );
        } else {
            d.icon(l.pad, y + 22., 15., Icon::Copy, p.muted);
            d.text(
                rect(l.pad + 23., y, 290., 44.),
                &self.catalog.endpoint,
                font(11.5).code(),
                if self.hover == Some(Command::Endpoint) {
                    p.accent
                } else {
                    p.secondary
                },
            );
            d.hit(
                rect(l.pad - 5., y, 264., 44.),
                "Copy gateway endpoint",
                Command::Endpoint,
            );
            let right = match self.hover {
                Some(Command::Problems) => {
                    if self.attention {
                        "Show all connections".into()
                    } else {
                        "Show only connections that need attention".into()
                    }
                }
                Some(Command::Reload) => format!("Reload connections  {SHORTCUT}R"),
                Some(Command::Endpoint) => {
                    format!("Copy MCP endpoint  ·  Gateway v{}", self.catalog.version)
                }
                Some(Command::Access(target)) => {
                    let explicit = match target {
                        Target::Server(i) => self.catalog.servers[i].custom.is_some(),
                        Target::Tool(i, t) => self.catalog.servers[i].tools[t].custom.is_some(),
                    };
                    format!(
                        "{}  ·  Edit access  {SHORTCUT}P",
                        if explicit { "Custom rule" } else { "Inherited" }
                    )
                }
                Some(Command::Refresh(_)) => format!("Refresh tools  ⇧{SHORTCUT}R"),
                Some(Command::Login(i, force)) => self
                    .catalog
                    .servers
                    .get(i)
                    .map(|s| {
                        let action = if force && !s.auth.pending() {
                            "Sign in again"
                        } else {
                            s.auth.action()
                        };
                        format!("{action} · {}", s.label)
                    })
                    .unwrap_or_default(),
                Some(Command::Copy(Target::Tool(..))) => "Copy tool path".into(),
                Some(Command::Copy(Target::Server(_))) => "Copy namespace".into(),
                Some(Command::Actions(_)) => "More actions".into(),
                _ => format!(
                    "{}   ·   {}",
                    quantity(self.rows.tools, "tool"),
                    quantity(self.rows.count, "connection")
                ),
            };
            d.text(
                rect(l.pad + 277., y, w - 277. - l.pad * 2., 44.),
                right,
                font(12.).right(),
                p.muted,
            );
        }
    }
    fn empty(&self, d: &mut Layer, l: Layout) {
        let p = l.p;
        let y = l.body.y + l.body.h / 2.;
        let w = l.window.w;
        let (title, note) = if !self.loaded {
            ("Opening Link", "Reading the local catalog…")
        } else if !self.online {
            (
                "Gateway offline",
                "Run mlink service start. This window reconnects automatically.",
            )
        } else if !self.query.is_empty() {
            ("No results", "Try a different name or clear the search.")
        } else if self.attention {
            ("All clear", "No connections need attention.")
        } else {
            (
                "No saved connections",
                "Connect to a configured gateway or import a profile with the CLI.",
            )
        };
        d.icon(
            w / 2. - 14.,
            y - 47.,
            28.,
            if !self.online {
                Icon::Warning
            } else if self.attention {
                Icon::Check
            } else {
                Icon::Search
            },
            p.accent,
        );
        d.text(
            rect(0., y - 23., w, 32.),
            title,
            font(19.).bold().center(),
            p.text,
        );
        d.text(rect(0., y + 11., w, 26.), note, font(13.).center(), p.muted);
        if !self.query.is_empty() || self.attention {
            let cmd = if self.query.is_empty() {
                Command::Problems
            } else {
                Command::Clear
            };
            self.button(
                d,
                rect(w / 2. - 62., y + 55., 124., 32.),
                if self.query.is_empty() {
                    "Show all"
                } else {
                    "Clear search"
                },
                cmd,
                false,
                p,
            );
        }
    }

    pub fn button(
        &self,
        d: &mut Layer,
        b: Rect,
        title: &str,
        cmd: Command,
        primary: bool,
        p: Palette,
    ) {
        let hover = self.hover == Some(cmd);
        d.block(
            b,
            match (primary, hover) {
                (true, true) => 0x7966e7ff,
                (true, _) => p.primary,
                (_, true) => p.hover,
                _ => p.field,
            },
            7.,
            if primary { 0 } else { p.edge },
        );
        d.text(
            b,
            title,
            font(12.5).medium().center(),
            if primary { 0xffffffff } else { p.text },
        );
        d.hit(b, title, cmd);
    }
    fn policy(
        &self,
        d: &mut Layer,
        slot: Rect,
        target: Target,
        rule: Option<Rule>,
        label: &str,
        p: Palette,
    ) {
        let cmd = Command::Access(target);
        let hover = self.hover == Some(cmd);
        let (icon, color) = match rule {
            Some(Rule::Block) => (Icon::Block, p.danger),
            Some(Rule::Ask) => (Icon::Lock, p.warning),
            Some(Rule::Approve) => (Icon::Check, p.ok),
            None => (Icon::Shield, p.muted),
        };
        d.block(slot, if hover { p.hover } else { 0 }, 7., 0);
        let cy = slot.y + slot.h / 2.;
        d.icon(slot.x + 6., cy, 15., icon, color);
        let display = if label == "Require approval" && slot.w < 150. {
            "Ask first"
        } else {
            label
        };
        d.text(
            rect(slot.x + 27., slot.y, slot.w - 46., slot.h),
            display,
            font(12.5).medium(),
            p.secondary,
        );
        if gateway::paired() {
            return;
        }
        d.icon(
            slot.right() - 18.,
            cy,
            13.,
            Icon::Down,
            if hover { p.text } else { p.muted },
        );
        if self.online {
            d.hit(slot, format!("Edit access · {label}"), cmd);
        }
    }
    fn connection(&self, d: &mut Layer, l: Layout, y: f32, i: usize, open: bool) {
        let p = l.p;
        let s = &self.catalog.servers[i];
        let a = &s.auth;
        let target = Target::Server(i);
        let sel = Command::Select(target);
        let keyboard = self.selected == Some(target) && self.keyboard;
        let active = self.hover == Some(sel);
        let middle = y + 28.;
        let x = l.pad;
        let zone = rect(x - 10., y + 2., l.window.w - 2. * x + 20., 52.);
        d.block(
            zone,
            if open || keyboard {
                p.selected
            } else if active {
                p.hover
            } else {
                0
            },
            8.,
            if keyboard { p.accent } else { 0 },
        );
        d.icon(
            x,
            middle,
            14.,
            if open { Icon::Down } else { Icon::Right },
            if open { p.accent } else { p.muted },
        );
        let local = s.transport == "stdio";
        let icon = if local { Icon::Terminal } else { Icon::Globe };
        let tint = if local { p.terminal } else { p.network };
        d.block(
            rect(x + 23., y + 12., 32., 32.),
            fade(tint, if p.dark { 29 } else { 22 }),
            9.,
            0,
        );
        d.icon(x + 29., middle, 20., icon, tint);
        let start = x + 67.;
        let width = l.namespace.unwrap_or(l.tools) - start - 14.;
        d.text(
            rect(start, y + 6., width, 23.),
            &s.label,
            font(14.).medium(),
            p.text,
        );
        let slug = s.address.strip_prefix("tools.").unwrap_or(&s.address);
        if let Some(ns) = l.namespace {
            d.text(
                rect(start, y + 28., width, 21.),
                s.transport(),
                font(11.5),
                p.muted,
            );
            d.text(
                rect(ns, y, l.tools - ns - 12., 56.),
                slug,
                font(11.5).code(),
                p.muted,
            );
        } else {
            d.text(
                rect(start, y + 28., width, 21.),
                format!("{}  ·  {slug}", s.transport()),
                font(11.5),
                p.muted,
            );
        }
        d.text(
            rect(l.tools + 1., y, 51., 56.),
            s.tools.len().to_string(),
            font(13.).medium(),
            p.secondary,
        );
        d.hit(
            rect(x - 7., y, l.access - x - 6., 56.),
            format!(
                "{}, {}, {}",
                s.label,
                quantity(s.tools.len(), "tool"),
                if open { "expanded" } else { "collapsed" }
            ),
            sel,
        );
        let first = s.tools.first().map(|t| t.policy);
        let uniform = first.filter(|r| s.tools.iter().all(|t| t.policy == *r));
        let rule = uniform;
        let label = rule.map(Rule::title).unwrap_or(if s.tools.is_empty() {
            "Inherit"
        } else {
            "Mixed"
        });
        self.policy(
            d,
            rect(
                l.access - 7.,
                y + 12.,
                if l.small { 137. } else { 157. },
                32.,
            ),
            target,
            rule,
            label,
            p,
        );
        if s.custom.is_some() {
            d.block(rect(l.access - 10., middle - 2., 4., 4.), p.accent, 2., 0);
        }
        let busy = matches!(self.busy,Some(Command::Login(n,_)) if n==i);
        let (caption, time) = a.receipt();
        let value = if !a.can_refresh {
            "—".into()
        } else if a.waiting() {
            "In progress".into()
        } else if busy || a.pending() {
            "Refreshing…".into()
        } else if a.warning() {
            if a.state == "failed" {
                "Retry needed".into()
            } else {
                "Sign in required".into()
            }
        } else if caption == "Last verified" {
            "Verified".into()
        } else {
            model::local_time(time).unwrap_or_else(|| "Not recorded".into())
        };
        d.text(
            rect(l.renewed, y, l.action - l.renewed - 44., 56.),
            value,
            font(12.5),
            if a.warning() { p.warning } else { p.secondary },
        );
        if a.can_refresh && self.online {
            let cmd = Command::Login(i, false);
            let b = rect(l.action - 38., y + 12., 32., 32.);
            d.block(b, if self.hover == Some(cmd) { p.hover } else { 0 }, 7., 0);
            let icon = if a.waiting() {
                Icon::Close
            } else if a.warning() || !a.can_refresh_silently {
                Icon::External
            } else {
                Icon::Reload
            };
            d.icon(
                b.x + 8.,
                middle,
                16.,
                icon,
                if a.warning() { p.warning } else { p.secondary },
            );
            if !busy && (!a.pending() || a.waiting()) {
                d.hit(b, format!("{} · {}", a.action(), s.label), cmd);
            }
        }
        self.icon_button(
            d,
            rect(l.action + 1., y + 12., 32., 32.),
            Icon::More,
            format!("Actions for {}", s.label),
            Command::Actions(i),
            p,
        );
        d.block(
            rect(x, y + 55., l.window.w - x * 2., 1.),
            if open { 0 } else { p.line },
            0.,
            0,
        );
    }
    fn settings(&self, d: &mut Layer, l: Layout, y: f32, i: usize) {
        let s = &self.catalog.servers[i];
        let p = l.p;
        let x = l.pad + 30.;
        let right = l.window.w - l.pad;
        let visible = self
            .rows
            .items
            .iter()
            .filter(|r| matches!(r.kind,Kind::Tool(n,_) if n==i))
            .count();
        let info = if s.tools.is_empty() {
            "No tools discovered".to_string()
        } else if visible < s.tools.len() {
            format!("{} of {} tools", visible, s.tools.len())
        } else {
            quantity(s.tools.len(), "tool")
        };
        let when = if s.auth.warning() || s.auth.last_verified_at.is_some() {
            let (caption, t) = s.auth.receipt();
            model::local_time(t).map(|v| format!("{caption} {v}"))
        } else {
            model::local_time(s.auth.expires_at.as_deref()).map(|v| format!("Expires {v}"))
        };
        d.text(
            rect(x, y, right - x - 299., 46.),
            if let Some(when) = when {
                format!("{info}    ·    {when}")
            } else {
                info
            },
            font(12.).medium(),
            p.secondary,
        );
        if self.online {
            if !gateway::paired() {
                self.button(
                    d,
                    rect(right - 115., y + 8., 115., 30.),
                    "Refresh tools",
                    Command::Refresh(i),
                    false,
                    p,
                );
            }
            if s.auth.can_refresh {
                let title = if s.auth.can_refresh_silently && !s.auth.pending() {
                    "Sign in again"
                } else {
                    s.auth.action()
                };
                self.button(
                    d,
                    rect(right - 234., y + 8., 110., 30.),
                    title,
                    Command::Login(i, true),
                    false,
                    p,
                );
            }
        }
        self.icon_button(
            d,
            rect(right - 275., y + 7., 32., 32.),
            Icon::Copy,
            "Copy namespace",
            Command::Copy(Target::Server(i)),
            p,
        );
    }
    fn tool(&self, d: &mut Layer, l: Layout, y: f32, i: usize, t: usize) {
        let tool = &self.catalog.servers[i].tools[t];
        let p = l.p;
        let target = Target::Tool(i, t);
        let cmd = Command::Select(target);
        let selected = self.keyboard && self.selected == Some(target);
        let left = l.pad + 24.;
        let b = rect(left, y, l.window.w - l.pad - left, 37.);
        d.block(
            b,
            if selected {
                p.selected
            } else if self.hover == Some(cmd) {
                p.hover
            } else {
                p.header
            },
            5.,
            if selected { p.accent } else { 0 },
        );
        d.icon(left + 12., y + 19., 15., Icon::Code, p.muted);
        d.text(
            rect(left + 37., y, l.access - left - 55., 38.),
            tool.label(),
            font(12.5).code(),
            p.text,
        );
        d.hit(
            rect(left, y, l.access - left - 10., 38.),
            format!("Inspect {}", tool.label()),
            cmd,
        );
        self.policy(
            d,
            rect(
                l.access - 7.,
                y + 4.,
                if l.small { 137. } else { 157. },
                30.,
            ),
            target,
            Some(tool.policy),
            tool.policy.title(),
            p,
        );
        if tool.custom.is_some() {
            d.block(rect(l.access - 10., y + 17., 4., 4.), p.accent, 2., 0);
        }
        d.text(
            rect(l.renewed, y, 90., 38.),
            if tool.kind == "query" {
                "Read"
            } else {
                "Action"
            },
            font(12.),
            p.muted,
        );
        self.icon_button(
            d,
            rect(l.action - 36., y + 4., 30., 30.),
            Icon::Copy,
            "Copy tool path",
            Command::Copy(target),
            p,
        );
        self.icon_button(
            d,
            rect(l.action + 2., y + 4., 30., 30.),
            Icon::Right,
            "Show details",
            cmd,
            p,
        );
    }
}
fn quantity(n: usize, noun: &str) -> String {
    format!("{n} {noun}{}", if n == 1 { "" } else { "s" })
}
