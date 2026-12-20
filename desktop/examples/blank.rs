use gpui::{
    App, Bounds, Context, Render, Window, WindowBounds, WindowOptions, div, prelude::*, px, rgb,
    size,
};
use std::sync::Once;
fn measure(name: &str) {
    #[cfg(target_os = "macos")]
    {
        unsafe extern "C" {
            fn proc_pid_rusage(pid: i32, flavor: i32, buffer: *mut u64) -> i32;
        }
        let mut info = [0u64; 128];
        // SAFETY: the aligned, zeroed array is longer than macOS rusage_info_v4.
        if unsafe { proc_pid_rusage(std::process::id() as i32, 4, info.as_mut_ptr()) } == 0 {
            eprintln!(
                "{name:>17} {:7.2} {:7.2} {:7.2}",
                info[9] as f64 / 1e6,
                info[30] as f64 / 1e6,
                info[8] as f64 / 1e6
            );
        }
    }
}
struct Blank;
impl Render for Blank {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        static FIRST: Once = Once::new();
        FIRST.call_once(|| measure("first render"));
        div()
            .size_full()
            .bg(rgb(0x15171b))
            .when(std::env::var_os("PROBE_TEXT").is_some(), |v| {
                v.child("Link")
            })
    }
}
fn main() {
    measure("main");
    let app = gpui_platform::application();
    measure("created");
    app.run(|cx: &mut App| {
        measure("run");
        let size_for = |key: &str, base| {
            std::env::var(key)
                .ok()
                .and_then(|v| v.parse().ok())
                .unwrap_or(base)
        };
        let bounds = Bounds::centered(
            None,
            size(
                px(size_for("PROBE_W", 1088.)),
                px(size_for("PROBE_H", 734.)),
            ),
            cx,
        );
        measure("bounds");
        cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                focus: false,
                ..Default::default()
            },
            |w, cx| {
                measure("window opened");
                w.set_window_title("Link — GPUI baseline");
                cx.new(|_| Blank)
            },
        )
        .detach_and_log_err(cx);
        measure("open returned");
        cx.spawn(async move |cx| {
            for _ in 0..4 {
                cx.background_executor()
                    .timer(std::time::Duration::from_millis(250))
                    .await;
                measure("tick");
            }
            cx.update(|cx| cx.quit());
        })
        .detach();
    });
}
