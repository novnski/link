//! GPUI canvas with a retained macOS backing. Frames have three clipping
//! regions. Offscreen rows never allocate text, bitmap or interaction layers.
use crate::surface::{Frame, Paint, Rect};
use gpui::{AnyElement, App, IntoElement, Styled};
use std::{cell::RefCell, ffi::c_void, rc::Rc};

type Native = *mut c_void;
unsafe extern "C" {
    fn link_begin(host: Native);
    fn link_region(host: Native, index: u32, clip: Rect);
    fn link_box(host: Native, frame: Rect, fill: u32, radius: f32, stroke: u32);
    fn link_text(
        host: Native,
        frame: Rect,
        bytes: *const u8,
        len: usize,
        ink: u32,
        size: f32,
        weight: u32,
        align: u32,
    );
    fn link_symbol(host: Native, frame: Rect, icon: u32, ink: u32);
    fn link_end(host: Native);
}

#[derive(Default, Clone)]
pub struct Surface(Rc<RefCell<Option<Frame>>>);
impl gpui::Global for Surface {}
pub fn canvas(frame: Frame, cx: &App) -> AnyElement {
    let target = cx.global::<Surface>().clone();
    gpui::canvas(
        |_, _, _| (),
        move |_, _, _, _| {
            target.0.replace(Some(frame));
        },
    )
    .size_full()
    .into_any_element()
}
impl Surface {
    pub fn present(&self, host: Native) {
        let Some(frame) = self.0.take() else { return };
        // SAFETY: the native window owns its layer tree until Host::drop.
        // Strings are copied synchronously while the frame owns the bytes.
        unsafe {
            link_begin(host);
            for (index, region) in [&frame.chrome, &frame.body, &frame.overlay]
                .iter()
                .enumerate()
            {
                link_region(host, index as u32, region.clip);
                for item in &region.items {
                    let b = item.bounds;
                    let ink = item.color;
                    match &item.paint {
                        Paint::Box { radius, border } => link_box(host, b, ink, *radius, *border),
                        Paint::Icon(icon) => link_symbol(host, b, *icon as u32, ink),
                        Paint::Label { font, text } => link_text(
                            host,
                            b,
                            text.as_ptr(),
                            text.len(),
                            ink,
                            font.size,
                            font.face as u32,
                            font.align as u32,
                        ),
                    }
                }
            }
            link_end(host);
        }
    }
}
