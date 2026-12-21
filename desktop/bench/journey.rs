//! Opt-in end-to-end exercise for the synthetic macOS profile. This module
//! and its environment hook aren't part of the distributed app.
use super::*;
use std::path::PathBuf;

pub fn start(window: &Window, cx: &Context<Panel>) {
    if let Some(file) = std::env::var_os("LINK_CONSOLE_SNAPSHOT") {
        let root = PathBuf::from(std::env::var_os("LINK_DATA_DIR").expect("synthetic profile"));
        let file = PathBuf::from(file);
        assert_eq!(file, root.join("console-proof"));
        assert_eq!(
            std::fs::read_to_string(root.join("fixture")).unwrap(),
            "link-window-test"
        );
        cx.spawn_in(window,async move|this,cx|{
            let mut opened=false;
            for _ in 0..100 {
                cx.background_executor().timer(Duration::from_millis(140)).await;
                if this.update_in(cx,|p,w,cx|{
                    if !p.online{return false}
                    let Some(index)=p.catalog.servers.iter().position(|s|s.address=="tools.notes") else{return false};
                    if !opened{
                        p.perform(Command::Select(Target::Server(index)),w,cx);
                        opened=true;
                        cx.notify();
                        return false
                    }
                    let frame=p.frame(Layout::new(w));
                    let controls=frame.chrome.hits.iter().chain(&frame.body.hits).map(|h| &h.name).collect::<Vec<_>>();
                    let labels=frame.chrome.items.iter().chain(&frame.body.items).filter_map(|item| {
                        if let crate::surface::Paint::Label{text,..}=&item.paint{Some(text)}else{None}
                    }).collect::<Vec<_>>();
                    assert_eq!(p.expanded,Some(index));
                    assert!(labels.iter().any(|s|s.contains("read")));
                    if gateway::paired(){
                        assert!(!controls.iter().any(|s|s.contains("Edit access")||s.contains("Refresh tools")))
                    }
                    let proof=json!({"controls":controls,"visibleText":labels,"activeRemote":gateway::paired(),"expanded":"tools.notes"});
                    std::fs::write(&file,proof.to_string()).unwrap();
                    p.perform(Command::Close,w,cx);
                    true
                }).unwrap_or(true){return}
            }
            panic!("No synthetic console fixture");
        }).detach();
        return;
    }
    let Some(marker) = std::env::var_os("LINK_WINDOW_JOURNEY") else {
        return;
    };
    let proof = PathBuf::from(marker);
    let root = PathBuf::from(std::env::var_os("LINK_DATA_DIR").expect("synthetic profile"));
    assert_eq!(proof, root.join("journey"));
    assert_eq!(
        std::fs::read_to_string(root.join("fixture")).unwrap(),
        "link-window-test"
    );
    cx.spawn_in(window, async move |this, cx| {
        let pause = std::env::var("LINK_BENCH_PAUSE")
            .ok()
            .and_then(|v| v.parse::<i32>().ok());
        let mut step = 0;
        let extra = std::env::var("LINK_BENCH_FRAMES")
            .ok()
            .and_then(|s| s.parse::<i32>().ok())
            .unwrap_or(0)
            .clamp(0, 10000);
        let end = 82 + extra;
        for _ in 0..180 + extra {
            cx.background_executor()
                .timer(Duration::from_millis(if step == 0 {
                    350
                } else if step > 82 {
                    22
                } else {
                    85
                }))
                .await;
            if pause == Some(step) {
                cx.background_executor()
                    .timer(Duration::from_secs(40))
                    .await;
            }
            // Exercise GPUI's actual hit-test tree after the size changes,
            // without synthesizing input into another application.
            if matches!(step, 26 | 28 | 31 | 32 | 35 | 37 | 39 | 41 | 43 | 45) {
                cx.update(|w, app| {
                    use gpui::{
                        MouseButton, MouseDownEvent, MouseUpEvent, PlatformInput, ScrollEvent,
                        point,
                    };
                    let at = |x: f32, y: f32| point(px(x), px(y));
                    match step {
                        26 | 28 => {
                            let position = at(1640. - 145. - 270. - 29., 86.);
                            w.dispatch_event(
                                PlatformInput::MouseDown(MouseDownEvent {
                                    button: MouseButton::Left,
                                    position,
                                    click_count: 1,
                                    ..Default::default()
                                }),
                                app,
                            );
                            w.dispatch_event(
                                PlatformInput::MouseUp(MouseUpEvent {
                                    button: MouseButton::Left,
                                    position,
                                    click_count: 1,
                                    ..Default::default()
                                }),
                                app,
                            );
                        }
                        31 | 32 => {
                            let amount = if step == 31 { -245. } else { 245. };
                            w.dispatch_event(
                                PlatformInput::Scroll(ScrollEvent {
                                    position: at(540., 435.),
                                    delta: ScrollDelta::Pixels(at(0., amount)),
                                    ..Default::default()
                                }),
                                app,
                            );
                        }
                        _ => {
                            let key = match step {
                                35 => "cmd-f",
                                37 => "z",
                                39 => "backspace",
                                41 => "escape",
                                43 => "right",
                                _ => "left",
                            };
                            w.dispatch_keystroke(gpui::Keystroke::parse(key).unwrap(), app);
                        }
                    }
                })
                .unwrap();
            }
            let advance = this.update_in(cx, |p, w, cx| {
                if matches!(step, 24 | 25 | 26 | 79 | 80 | 82) {
                    let (width, height) = match step {
                        24 | 80 => (715., 501.),
                        25 | 79 => (1096., 792.),
                        26 => (1640., 1000.),
                        _ => (970., 714.),
                    };
                    if step >= 79 {
                        assert_eq!(
                            p.expanded,
                            Some(0),
                            "keep the expanded tools while resizing"
                        );
                        assert!(p.selected.is_some_and(|t| matches!(t, Target::Tool(0, _))));
                    }
                    let actual = w.viewport_size();
                    assert_eq!(
                        actual,
                        size(px(width), px(height)),
                        "GPUI viewport did not track native size at step {step}"
                    );
                    assert_eq!(
                        p.viewport,
                        height - 197.,
                        "Rendered scroll viewport did not reflow"
                    );
                    #[cfg(target_os = "macos")]
                    {
                        use raw_window_handle::{HasWindowHandle, RawWindowHandle};
                        unsafe extern "C" {
                            fn link_covers_view(
                                view: *mut std::ffi::c_void,
                                width: f32,
                                height: f32,
                            ) -> bool;
                        }
                        let handle = HasWindowHandle::window_handle(w).unwrap();
                        let RawWindowHandle::AppKit(view) = handle.as_raw() else {
                            panic!("Expected an AppKit window")
                        };
                        // SAFETY: The GPUI window is live during this main-thread callback.
                        assert!(
                            unsafe { link_covers_view(view.ns_view.as_ptr(), width, height) },
                            "Visible canvas mismatch at {width}x{height}"
                        );
                    }
                    eprintln!("verified resize {width}x{height} at {}x", w.scale_factor());
                }
                if !p.online || p.busy.is_some() {
                    return false;
                }
                let first = &p.catalog.servers[0];
                assert_eq!(first.address, "tools.atlas_design.user.default");
                let tool = Target::Tool(0, 0);
                let target = Target::Server(0);
                let command = match step {
                    0 => None,
                    1 => Some(Command::Select(target)),
                    2 => Some(Command::Select(tool)),
                    3 => {
                        if !matches!(
                            p.popup,
                            Some(Overlay::Detail {
                                content: Some(_),
                                ..
                            })
                        ) {
                            return false;
                        }
                        None
                    }
                    4 => Some(Command::Dismiss),
                    5 => Some(Command::Access(tool)),
                    6 => Some(Command::Choose(2)),
                    7 => Some(Command::Save),
                    8 => {
                        if first.tools[0].custom != Some(Rule::Block) {
                            return false;
                        }
                        Some(Command::Access(tool))
                    }
                    9 => Some(Command::Choose(3)),
                    10 => Some(Command::Save),
                    11 => {
                        if first.tools[0].custom.is_some() {
                            return false;
                        }
                        Some(Command::Refresh(0))
                    }
                    12 => Some(Command::Login(0, true)),
                    13 => {
                        if !first.auth.waiting() {
                            return false;
                        }
                        Some(Command::Login(0, false))
                    }
                    14 => {
                        if first.auth.pending() {
                            return false;
                        }
                        Some(Command::Login(0, false))
                    }
                    15 => Some(Command::Select(target)),
                    16 => Some(Command::Problems),
                    17 => {
                        assert_eq!(p.rows.count, 1);
                        Some(Command::Problems)
                    }
                    18 => {
                        p.edit("team chat archive");
                        None
                    }
                    19 => {
                        assert_eq!(p.rows.tools, p.catalog.servers.len() / 13);
                        Some(Command::Clear)
                    }
                    20 => Some(Command::Actions(0)),
                    21 => Some(Command::Dismiss),
                    22 => Some(Command::Reload),
                    23 => {
                        w.resize(size(px(715.), px(501.)));
                        None
                    }
                    24 => {
                        w.resize(size(px(1096.), px(792.)));
                        None
                    }
                    25 => {
                        w.resize(size(px(1640.), px(1000.)));
                        None
                    }
                    27 => {
                        assert!(p.attention, "wide filter hit testing");
                        None
                    }
                    29 => {
                        assert!(!p.attention);
                        None
                    }
                    30 => {
                        w.resize(size(px(970.), px(714.)));
                        None
                    }
                    31 => {
                        assert!(p.rows.height > p.viewport);
                        assert!(p.scroll > 0., "scroll wheel must move the visible list");
                        None
                    }
                    33 => {
                        assert_eq!(p.scroll, 0.);
                        None
                    }
                    36 => {
                        assert!(p.searching);
                        None
                    }
                    38 => {
                        assert_eq!(p.query, "z");
                        None
                    }
                    40 => {
                        assert!(p.query.is_empty());
                        None
                    }
                    42 => {
                        assert!(!p.searching);
                        None
                    }
                    44 => {
                        assert_eq!(p.selected, Some(tool));
                        None
                    }
                    46 => {
                        assert_eq!(p.selected, Some(target));
                        Some(Command::Select(target))
                    }
                    26..=47 => None,
                    48 => {
                        p.scroll_by(-p.rows.height);
                        Some(Command::Select(target))
                    }
                    78 => {
                        p.selected = Some(Target::Tool(0, 1));
                        p.reveal();
                        w.resize(size(px(1096.), px(792.)));
                        None
                    }
                    79 => {
                        w.resize(size(px(715.), px(501.)));
                        None
                    }
                    80 => None,
                    49..=77 => {
                        p.move_selection(step % 12 < 6);
                        None
                    }
                    81 => {
                        w.resize(size(px(970.), px(714.)));
                        None
                    }
                    n if n >= 82 && n < end => match (n - 82) % 90 {
                        0 => Some(Command::Access(tool)),
                        1..=3 => Some(Command::Choose(n as usize % 4)),
                        4 => Some(Command::Dismiss),
                        5 => {
                            p.edit("team chat archive");
                            None
                        }
                        6 => Some(Command::Clear),
                        7 => Some(Command::Reload),
                        8..=48 => {
                            p.scroll_by(75.);
                            None
                        }
                        _ => {
                            p.scroll_by(-75.);
                            None
                        }
                    },
                    n if n == end => {
                        std::fs::write(&proof, "completed").unwrap();
                        Some(Command::Close)
                    }
                    _ => unreachable!(),
                };
                if let Some(cmd) = command {
                    p.perform(cmd, w, cx)
                }
                cx.notify();
                true
            });
            match advance {
                Ok(true) => {
                    step += 1;
                    if step > end {
                        return;
                    }
                }
                Ok(false) => {}
                Err(_) => return,
            }
        }
        panic!("Journey stopped at step {step}");
    })
    .detach();
}
