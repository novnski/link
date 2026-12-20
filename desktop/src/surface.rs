//! A small drawing vocabulary shared by the GPUI view and both presenters.
//! Each command uses logical points. Only visible controls enter the frame.
use crate::{Command, Panel};
use gpui::{prelude::*, *};

pub type Ink = u32;
#[derive(Clone, Copy, Debug, Default)]
#[repr(C)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}
pub fn rect(x: f32, y: f32, w: f32, h: f32) -> Rect {
    Rect { x, y, w, h }
}
impl Rect {
    pub fn right(self) -> f32 {
        self.x + self.w
    }
    pub fn bottom(self) -> f32 {
        self.y + self.h
    }
    pub fn clip(self, b: Self) -> Option<Self> {
        let x = self.x.max(b.x);
        let y = self.y.max(b.y);
        let w = self.right().min(b.right()) - x;
        let h = self.bottom().min(b.bottom()) - y;
        (w > 0. && h > 0.).then_some(rect(x, y, w, h))
    }
}

#[derive(Clone, Copy, PartialEq)]
#[repr(u32)]
pub enum Face {
    Regular,
    Medium,
    Bold,
    Code,
}
#[derive(Clone, Copy)]
#[repr(u32)]
pub enum Align {
    Left,
    Center,
    Right,
}
#[derive(Clone, Copy)]
pub struct Font {
    pub size: f32,
    pub face: Face,
    pub align: Align,
}
impl Font {
    pub fn medium(self) -> Self {
        Self {
            face: Face::Medium,
            ..self
        }
    }
    pub fn bold(self) -> Self {
        Self {
            face: Face::Bold,
            ..self
        }
    }
    pub fn code(self) -> Self {
        Self {
            face: Face::Code,
            ..self
        }
    }
    pub fn center(self) -> Self {
        Self {
            align: Align::Center,
            ..self
        }
    }
    pub fn right(self) -> Self {
        Self {
            align: Align::Right,
            ..self
        }
    }
}
pub fn font(size: f32) -> Font {
    Font {
        size,
        face: Face::Regular,
        align: Align::Left,
    }
}
pub enum Paint {
    Box { radius: f32, border: Ink },
    Label { font: Font, text: String },
    Icon(Icon),
}
pub struct Item {
    pub bounds: Rect,
    pub color: Ink,
    pub paint: Paint,
}
pub struct Hit {
    pub bounds: Rect,
    pub name: String,
    pub command: Command,
}
#[derive(Default)]
pub struct Layer {
    pub items: Vec<Item>,
    pub hits: Vec<Hit>,
    pub clip: Rect,
}
impl Layer {
    pub fn block(&mut self, bounds: Rect, color: Ink, radius: f32, border: Ink) {
        self.items.push(Item {
            bounds,
            color,
            paint: Paint::Box { radius, border },
        })
    }
    pub fn text(&mut self, bounds: Rect, text: impl Into<String>, font: Font, color: Ink) {
        let text = text.into();
        if !text.is_empty() && bounds.w > 0. {
            self.items.push(Item {
                bounds,
                color,
                paint: Paint::Label { font, text },
            })
        }
    }
    pub fn icon(&mut self, x: f32, center: f32, size: f32, icon: Icon, color: Ink) {
        self.items.push(Item {
            bounds: rect(x, center - size / 2., size, size),
            color,
            paint: Paint::Icon(icon),
        })
    }
    pub fn hit(&mut self, bounds: Rect, name: impl Into<String>, command: Command) {
        if let Some(bounds) = bounds.clip(self.clip) {
            self.hits.push(Hit {
                bounds,
                name: name.into(),
                command,
            });
        }
    }
}

#[derive(Default)]
pub struct Frame {
    pub chrome: Layer,
    pub body: Layer,
    pub overlay: Layer,
}
impl Frame {
    pub fn new(size: Rect, list: Rect) -> Self {
        let mut frame = Self::default();
        frame.chrome.clip = size;
        frame.body.clip = list;
        frame.overlay.clip = size;
        frame
    }
    pub fn view(mut self, panel: &Panel, modal: bool, cx: &mut Context<Panel>) -> AnyElement {
        let mut hits = std::mem::take(&mut self.chrome.hits);
        if modal {
            hits.retain(|h| h.command.window_control());
        } else {
            hits.append(&mut self.body.hits);
        }
        hits.append(&mut self.overlay.hits);
        // All actions continue through GPUI hit-testing and AccessKit, including
        // when only a clipped portion of a scrolling row is visible.
        let controls =
            hits.into_iter()
                .enumerate()
                .map(|(i, hit)| {
                    let b = hit.bounds;
                    let command = hit.command;
                    let mut control = div()
                        .id(("control", i))
                        .absolute()
                        .left(px(b.x))
                        .top(px(b.y))
                        .w(px(b.w))
                        .h(px(b.h))
                        .aria_label(hit.name);
                    match command {
                        Command::Search => {
                            control = control
                                .aria_value(panel.query.clone())
                                .aria_keyshortcuts("Meta+F")
                        }
                        Command::Access(t) => {
                            if let Some(path) = t.path(&panel.catalog) {
                                control = control
                                    .aria_description(path.to_owned())
                                    .aria_keyshortcuts("Meta+P");
                            }
                        }
                        Command::Choose(n) => {
                            if let Some(crate::Overlay::Access(edit)) = &panel.popup {
                                control = control.aria_selected(edit.choice == n);
                            }
                        }
                        Command::Problems => control = control.aria_selected(panel.attention),
                        Command::Select(crate::Target::Server(i)) => control = control
                            .aria_expanded(
                            panel.expanded == Some(i)
                                || panel.rows.items.iter().any(
                                    |r| matches!(r.kind,crate::view::Kind::Settings(idx) if i==idx),
                                ),
                        ),
                        _ => {}
                    }
                    if command == Command::Drag {
                        return control.on_mouse_down(MouseButton::Left, |event, win, _| {
                            if event.click_count == 2 {
                                win.zoom_window()
                            } else {
                                win.start_window_move()
                            }
                        });
                    }
                    if !(matches!(command, Command::Ignore)
                        || command == Command::Dismiss && b.w > 260.)
                    {
                        control = control
                            .role(if command == Command::Search {
                                Role::TextInput
                            } else {
                                Role::Button
                            })
                            .cursor(if command == Command::Search {
                                CursorStyle::IBeam
                            } else {
                                CursorStyle::PointingHand
                            });
                    }
                    control
                        .on_hover(cx.listener(move |panel, on, _, cx| {
                            if *on && panel.hover == Some(command) {
                                return;
                            }
                            if *on {
                                panel.hover = Some(command);
                            } else if panel.hover == Some(command) {
                                panel.hover = None;
                            } else {
                                return;
                            }
                            cx.notify();
                        }))
                        .on_click(cx.listener(move |panel, _, window, cx| {
                            panel.perform(command, window, cx);
                            cx.notify();
                        }))
                })
                .collect::<Vec<_>>();
        #[cfg(target_os = "macos")]
        let contents = crate::macos::paint::canvas(self, cx);
        #[cfg(not(target_os = "macos"))]
        let contents = self.portable();
        div()
            .size_full()
            .relative()
            .child(contents)
            .children(controls)
            .into_any_element()
    }
    #[cfg(not(target_os = "macos"))]
    fn portable(self) -> AnyElement {
        let layers = [self.chrome, self.body, self.overlay]
            .into_iter()
            .map(|part| {
                let clip = part.clip;
                div()
                    .absolute()
                    .left(px(clip.x))
                    .top(px(clip.y))
                    .w(px(clip.w))
                    .h(px(clip.h))
                    .overflow_hidden()
                    .children(part.items.into_iter().map(move |i| {
                        let b = i.bounds;
                        let d = div()
                            .absolute()
                            .left(px(b.x - clip.x))
                            .top(px(b.y - clip.y))
                            .w(px(b.w))
                            .h(px(b.h))
                            .text_color(rgba(i.color))
                            .whitespace_nowrap()
                            .overflow_hidden();
                        match i.paint {
                            Paint::Box { radius, border } => d
                                .bg(rgba(i.color))
                                .rounded(px(radius))
                                .when(border != 0, |d| d.border_1().border_color(rgba(border))),
                            Paint::Icon(icon) => d
                                .text_center()
                                .text_size(px(b.h * 0.85))
                                .line_height(px(b.h))
                                .child(icon.fallback()),
                            Paint::Label { font, text } => d
                                .text_size(px(font.size))
                                .line_height(px(b.h))
                                .map(|v| match font.face {
                                    Face::Medium => v.font_weight(FontWeight::MEDIUM),
                                    Face::Bold => v.font_weight(FontWeight::SEMIBOLD),
                                    Face::Code => v.font_family("monospace"),
                                    _ => v,
                                })
                                .map(|v| match font.align {
                                    Align::Center => v.text_center(),
                                    Align::Right => v.text_right(),
                                    _ => v,
                                })
                                .child(text),
                        }
                    }))
            });
        div()
            .relative()
            .size_full()
            .children(layers)
            .into_any_element()
    }
}

#[derive(Clone, Copy)]
#[repr(u32)]
pub enum Icon {
    LinkTop,
    LinkBase,
    Search,
    Reload,
    Right,
    Down,
    Copy,
    External,
    Terminal,
    Globe,
    Check,
    Close,
    Minimize,
    Expand,
    More,
    Lock,
    Shield,
    Block,
    Filter = 20,
    Warning,
    Code,
}
#[cfg(not(target_os = "macos"))]
impl Icon {
    fn fallback(self) -> &'static str {
        use Icon::*;
        match self {
            LinkTop => "↗",
            LinkBase => "↙",
            Search => "⌕",
            Reload => "↻",
            Right => "›",
            Down => "⌄",
            Copy => "⧉",
            External => "↗",
            Terminal => ">_",
            Globe => "◎",
            Check => "✓",
            Close => "×",
            Minimize => "−",
            Expand => "↗",
            More => "•••",
            Lock => "▣",
            Shield => "◇",
            Block => "⊘",
            Filter => "≡",
            Warning => "!",
            Code => "‹›",
        }
    }
}
