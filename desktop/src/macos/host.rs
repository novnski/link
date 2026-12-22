//! Native window plumbing. AppKit only calls back on its main thread. The
//! host is detached before GPUI releases the final owner of its callbacks.
use super::paint;
use anyhow::{Result, ensure};
use futures_channel::oneshot;
use gpui::*;
use raw_window_handle as rwh;
use std::{
    cell::{Cell, RefCell},
    ffi::{CStr, CString, c_char, c_void},
    ptr::NonNull,
    rc::Rc,
    sync::Arc,
};

#[repr(C)]
#[derive(Default)]
struct Geometry {
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    scale: f32,
    mouse_x: f32,
    mouse_y: f32,
    flags: u32,
    screen: u32,
    active: bool,
    visible: bool,
    zoomed: bool,
    fullscreen: bool,
}
#[repr(C)]
struct Event {
    kind: u32,
    flags: u32,
    x: f32,
    y: f32,
    dx: f32,
    dy: f32,
    count: i32,
    key: *const c_char,
    chars: *const c_char,
}

type Native = *mut c_void;
unsafe extern "C" {
    fn link_window_new(w: f32, h: f32, min_w: f32, min_h: f32) -> Native;
    fn link_window_attach(native: Native, state: *const c_void, show: bool, focus: bool);
    fn link_window_release(native: Native);
    fn link_window_object(native: Native) -> Native;
    fn link_window_view(native: Native) -> Native;
    fn link_window_geometry(native: Native, out: *mut Geometry);
    fn link_window_resize(native: Native, width: f32, height: f32);
    fn link_window_title(native: Native, title: *const c_char);
    fn link_window_action(native: Native, what: u32);
    fn link_window_invalidate(native: Native);
    fn link_window_active() -> bool;
    fn link_cursor(style: u32);
}
pub fn active() -> bool {
    // SAFETY: Platform methods run on the main thread.
    unsafe { link_window_active() }
}
pub fn cursor(style: CursorStyle) {
    let n = match style {
        CursorStyle::PointingHand => 1,
        CursorStyle::IBeam => 2,
        _ => 0,
    };
    // SAFETY: AppKit cursor operations are confined to the UI thread.
    unsafe { link_cursor(n) }
}
type Callback<T> = RefCell<Option<Box<T>>>;

// AppKit may dispatch another event synchronously, including re-registering
// this callback. Never hold a RefMut while crossing into GPUI.
fn with_callback<T: ?Sized, R>(slot: &Callback<T>, invoke: impl FnOnce(&mut T) -> R) -> Option<R> {
    let mut callback = slot.try_borrow_mut().ok()?.take()?;
    let result = invoke(&mut *callback);
    if let Ok(mut current) = slot.try_borrow_mut()
        && current.is_none()
    {
        *current = Some(callback);
    }
    Some(result)
}

#[derive(Default)]
struct Events {
    frame: Callback<dyn FnMut(RequestFrameOptions)>,
    input: Callback<dyn FnMut(PlatformInput) -> DispatchEventResult>,
    focus: Callback<dyn FnMut(bool)>,
    visible: Callback<dyn FnMut(WindowVisibility)>,
    hover: Callback<dyn FnMut(bool)>,
    resize: Callback<dyn FnMut(Size<Pixels>, f32)>,
    moved: Callback<dyn FnMut()>,
    display: Callback<dyn FnMut()>,
    appearance: Callback<dyn FnMut()>,
    close: Callback<dyn FnOnce()>,
    may_close: Callback<dyn FnMut() -> bool>,
    controls: Callback<dyn FnMut() -> Option<WindowControlArea>>,
}
struct State {
    native: Cell<Native>,
    events: Events,
    hovered: Cell<bool>,
    checking_close: Cell<bool>,
}
impl State {
    fn geometry(&self) -> Geometry {
        let mut g = Geometry::default();
        // SAFETY: valid between attach and detach on this thread.
        if !self.native.get().is_null() {
            unsafe { link_window_geometry(self.native.get(), &mut g) };
        }
        g
    }
    fn wake(&self) {
        // SAFETY: schedules one coalesced frame, never draws recursively.
        if !self.native.get().is_null() {
            unsafe { link_window_invalidate(self.native.get()) };
        }
    }
    fn action(&self, what: u32) {
        // SAFETY: the host keeps its NSWindow alive until detach.
        if !self.native.get().is_null() {
            unsafe { link_window_action(self.native.get(), what) }
        }
    }
    fn send(&self, input: PlatformInput) -> bool {
        with_callback(&self.events.input, |cb| cb(input))
            .is_some_and(|res| !res.propagate || res.default_prevented)
    }
    fn dispatch(&self, e: &Event) -> bool {
        let h = &self.events;
        let position = point(px(e.x), px(e.y));
        let modifiers = modifiers(e.flags);
        let button = if e.flags & 32 != 0 {
            MouseButton::Right
        } else {
            MouseButton::Left
        };
        let click_count = e.count.max(1) as usize;
        macro_rules! emit {
            ($field:ident $(,$arg:expr)*) => {{ let _=with_callback(&h.$field,|cb|cb($($arg),*)); }};
        }
        match e.kind {
            1 => emit!(
                frame,
                RequestFrameOptions {
                    force_render: e.count != 0,
                    require_presentation: e.count != 0,
                    ..Default::default()
                }
            ),
            2 => emit!(resize, size(px(e.x), px(e.y)), e.dx),
            3 => emit!(focus, e.count != 0),
            4 => emit!(visible, visibility(e.count != 0)),
            5 => {
                self.hovered.set(e.count != 0);
                emit!(hover, self.hovered.get());
            }
            6 => emit!(moved),
            7 => emit!(display),
            8 => emit!(appearance),
            9 => {
                let close = h
                    .close
                    .try_borrow_mut()
                    .ok()
                    .and_then(|mut slot| slot.take());
                if let Some(cb) = close {
                    cb();
                }
            }
            10 => {
                if self.checking_close.get() {
                    return false;
                }
                let Ok(current) = h.may_close.try_borrow() else {
                    return false;
                };
                if current.is_none() {
                    return true;
                }
                drop(current);
                self.checking_close.set(true);
                let allow = with_callback(&h.may_close, |cb| cb()).unwrap_or(false);
                self.checking_close.set(false);
                return allow;
            }
            11 | 12 => {
                let string = |p: *const c_char| -> Option<String> {
                    if p.is_null() {
                        None
                    } else {
                        // SAFETY: the synchronous sender holds NSString's UTF8String
                        // pointer valid for the duration of the event call.
                        Some(unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned())
                    }
                };
                let keystroke = Keystroke {
                    modifiers,
                    key: string(e.key).unwrap_or_default(),
                    key_char: string(e.chars),
                };
                return self.send(if e.kind == 11 {
                    PlatformInput::KeyDown(KeyDownEvent {
                        keystroke,
                        is_held: e.count != 0,
                        prefer_character_input: false,
                    })
                } else {
                    PlatformInput::KeyUp(KeyUpEvent { keystroke })
                });
            }
            13 => {
                return self.send(PlatformInput::MouseDown(MouseDownEvent {
                    button,
                    position,
                    click_count,
                    modifiers,
                    first_mouse: false,
                }));
            }
            14 => {
                return self.send(PlatformInput::MouseUp(MouseUpEvent {
                    button,
                    position,
                    click_count,
                    modifiers,
                }));
            }
            15 => {
                return self.send(PlatformInput::MouseMove(MouseMoveEvent {
                    position,
                    modifiers,
                    pressed_button: (e.count != 0).then_some(button),
                }));
            }
            16 => {
                return self.send(PlatformInput::Scroll(ScrollEvent {
                    position,
                    modifiers,
                    delta: ScrollDelta::Pixels(point(px(e.dx), px(e.dy))),
                    ..Default::default()
                }));
            }
            17 => {
                return self.send(PlatformInput::ModifiersChanged(ModifiersChangedEvent {
                    modifiers,
                    capslock: Capslock {
                        on: e.flags & 16 != 0,
                    },
                }));
            }
            _ => {}
        }
        false
    }
}
fn modifiers(m: u32) -> Modifiers {
    Modifiers {
        control: m & 1 != 0,
        alt: m & 2 != 0,
        shift: m & 4 != 0,
        platform: m & 8 != 0,
        function: false,
    }
}
fn visibility(visible: bool) -> WindowVisibility {
    if visible {
        WindowVisibility::Visible
    } else {
        WindowVisibility::Hidden
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn link_dispatch(state: *const c_void, event: *const Event) -> bool {
    // SAFETY: host.m only calls this synchronously while attached. Hold one
    // additional reference because a callback may close the window.
    let state = state.cast::<State>();
    let owner = unsafe {
        Rc::increment_strong_count(state);
        Rc::from_raw(state)
    };
    owner.dispatch(unsafe { &*event })
}

pub struct Host {
    state: Rc<State>,
    services: Rc<dyn Platform>,
    atlas: Arc<HeadlessAtlas>,
    surface: paint::Surface,
    input_handler: Option<PlatformInputHandler>,
    access: RefCell<Option<accesskit_macos::SubclassingAdapter>>,
}
impl Host {
    pub fn new(
        options: WindowParams,
        services: Rc<dyn Platform>,
        surface: paint::Surface,
    ) -> Result<Self> {
        let s = options.bounds.size;
        let min = options.window_min_size.unwrap_or(size(px(480.), px(320.)));
        // SAFETY: Platform::open_window always runs on AppKit's main thread.
        let native = unsafe {
            link_window_new(
                s.width.into(),
                s.height.into(),
                min.width.into(),
                min.height.into(),
            )
        };
        ensure!(!native.is_null(), "Could not create the Link window");
        let state = Rc::new(State {
            native: Cell::new(native),
            events: Events::default(),
            hovered: Cell::new(false),
            checking_close: Cell::new(false),
        });
        // SAFETY: the pointer is backed by state until link_window_release.
        unsafe {
            link_window_attach(
                native,
                Rc::as_ptr(&state).cast(),
                options.show,
                options.focus,
            )
        };
        Ok(Self {
            state,
            services,
            surface,
            atlas: Arc::new(HeadlessAtlas::default()),
            input_handler: None,
            access: RefCell::new(None),
        })
    }
}
impl Drop for Host {
    fn drop(&mut self) {
        // link_dispatch may retain State after Host drops. Invalidate the
        // pointer before any teardown callbacks or queued frame wakes.
        let native = self.state.native.replace(std::ptr::null_mut());
        self.access.get_mut().take();
        // SAFETY: balances new and prevents any future events from using state.
        unsafe { link_window_release(native) }
    }
}
impl rwh::HasWindowHandle for Host {
    fn window_handle(&self) -> std::result::Result<rwh::WindowHandle<'_>, rwh::HandleError> {
        // SAFETY: the native host owns this NSView for the lifetime of the handle.
        unsafe {
            let ptr = NonNull::new(link_window_view(self.state.native.get()))
                .ok_or(rwh::HandleError::Unavailable)?;
            Ok(rwh::WindowHandle::borrow_raw(rwh::RawWindowHandle::AppKit(
                rwh::AppKitWindowHandle::new(ptr),
            )))
        }
    }
}
impl rwh::HasDisplayHandle for Host {
    fn display_handle(&self) -> std::result::Result<rwh::DisplayHandle<'_>, rwh::HandleError> {
        Ok(rwh::DisplayHandle::appkit())
    }
}

struct Activate(Box<dyn Fn() -> Option<accesskit::TreeUpdate> + Send>);
impl accesskit::ActivationHandler for Activate {
    fn request_initial_tree(&mut self) -> Option<accesskit::TreeUpdate> {
        (self.0)()
    }
}
struct Act(Box<dyn Fn(accesskit::ActionRequest) + Send>);
impl accesskit::ActionHandler for Act {
    fn do_action(&mut self, request: accesskit::ActionRequest) {
        (self.0)(request)
    }
}
macro_rules! callbacks {
    ($($name:ident: $field:ident => $ty:ty;)+)=>{$(
        fn $name(&self, cb:Box<$ty>){self.state.events.$field.replace(Some(cb));}
    )+}
}
impl PlatformWindow for Host {
    fn bounds(&self) -> Bounds<Pixels> {
        let g = self.state.geometry();
        Bounds::new(point(px(g.x), px(g.y)), size(px(g.w), px(g.h)))
    }
    fn is_maximized(&self) -> bool {
        self.state.geometry().zoomed
    }
    fn window_bounds(&self) -> WindowBounds {
        if self.is_fullscreen() {
            WindowBounds::Fullscreen(self.bounds())
        } else if self.is_maximized() {
            WindowBounds::Maximized(self.bounds())
        } else {
            WindowBounds::Windowed(self.bounds())
        }
    }
    fn content_size(&self) -> Size<Pixels> {
        self.bounds().size
    }
    fn resize(&mut self, s: Size<Pixels>) {
        // SAFETY: window ownership is pinned to this host.
        unsafe { link_window_resize(self.state.native.get(), s.width.into(), s.height.into()) }
    }
    fn scale_factor(&self) -> f32 {
        self.state.geometry().scale
    }
    fn appearance(&self) -> WindowAppearance {
        self.services.window_appearance()
    }
    fn display(&self) -> Option<Rc<dyn PlatformDisplay>> {
        let id = DisplayId::new(self.state.geometry().screen as u64);
        self.services
            .displays()
            .into_iter()
            .find(|d| d.id() == id)
            .or_else(|| self.services.primary_display())
    }
    fn mouse_position(&self) -> Point<Pixels> {
        let g = self.state.geometry();
        point(px(g.mouse_x), px(g.mouse_y))
    }
    fn modifiers(&self) -> Modifiers {
        modifiers(self.state.geometry().flags)
    }
    fn capslock(&self) -> Capslock {
        Capslock {
            on: self.state.geometry().flags & 16 != 0,
        }
    }
    fn set_input_handler(&mut self, h: PlatformInputHandler) {
        self.input_handler = Some(h)
    }
    fn take_input_handler(&mut self) -> Option<PlatformInputHandler> {
        self.input_handler.take()
    }
    fn prompt(
        &self,
        _: PromptLevel,
        _: &str,
        _: Option<&str>,
        _: &[PromptButton],
    ) -> Option<oneshot::Receiver<usize>> {
        None
    }
    fn activate(&self) {
        self.state.action(1)
    }
    fn is_active(&self) -> bool {
        self.state.geometry().active
    }
    fn visibility(&self) -> WindowVisibility {
        visibility(self.state.geometry().visible)
    }
    fn is_hovered(&self) -> bool {
        self.state.hovered.get()
    }
    fn background_appearance(&self) -> WindowBackgroundAppearance {
        WindowBackgroundAppearance::Opaque
    }
    fn set_title(&mut self, title: &str) {
        if let Ok(title) = CString::new(title) {
            // SAFETY: the native side copies title synchronously.
            unsafe { link_window_title(self.state.native.get(), title.as_ptr()) }
        }
    }
    fn set_background_appearance(&self, _: WindowBackgroundAppearance) {}
    fn minimize(&self) {
        self.state.action(2)
    }
    fn zoom(&self) {
        self.state.action(3)
    }
    fn toggle_fullscreen(&self) {
        self.state.action(4)
    }
    fn is_fullscreen(&self) -> bool {
        self.state.geometry().fullscreen
    }
    fn start_window_move(&self) {
        self.state.action(5)
    }
    fn frame_waker(&self) -> Option<Rc<dyn Fn()>> {
        let weak = Rc::downgrade(&self.state);
        Some(Rc::new(move || {
            if let Some(state) = weak.upgrade() {
                state.wake()
            }
        }))
    }
    fn schedule_frame(&self) {
        self.state.wake()
    }
    fn draw(&self, _: &Scene) {
        self.surface.present(self.state.native.get())
    }
    fn sprite_atlas(&self) -> Arc<dyn PlatformAtlas> {
        self.atlas.clone()
    }
    fn is_subpixel_rendering_supported(&self) -> bool {
        false
    }
    fn gpu_specs(&self) -> Option<GpuSpecs> {
        None
    }
    fn update_ime_position(&self, _: Bounds<Pixels>) {}
    fn a11y_init(&self, callbacks: A11yCallbacks) {
        // SAFETY: AppKit owns the content view until the adapter is dropped.
        let adapter = unsafe {
            accesskit_macos::SubclassingAdapter::for_window(
                link_window_object(self.state.native.get()),
                Activate(callbacks.activation),
                Act(callbacks.action),
            )
        };
        self.access.replace(Some(adapter));
    }
    fn a11y_tree_update(&self, tree: accesskit::TreeUpdate) {
        let events = self
            .access
            .borrow_mut()
            .as_mut()
            .and_then(|a| a.update_if_active(|| tree));
        if let Some(events) = events {
            events.raise();
        }
    }
    callbacks! {
        on_request_frame:frame=>dyn FnMut(RequestFrameOptions);
        on_input:input=>dyn FnMut(PlatformInput)->DispatchEventResult;
        on_active_status_change:focus=>dyn FnMut(bool);
        on_visibility_change:visible=>dyn FnMut(WindowVisibility);
        on_hover_status_change:hover=>dyn FnMut(bool);
        on_resize:resize=>dyn FnMut(Size<Pixels>,f32);
        on_moved:moved=>dyn FnMut();
        on_display_changed:display=>dyn FnMut();
        on_should_close:may_close=>dyn FnMut()->bool;
        on_hit_test_window_control:controls=>dyn FnMut()->Option<WindowControlArea>;
        on_close:close=>dyn FnOnce();
        on_appearance_changed:appearance=>dyn FnMut();
    }
}

#[cfg(test)]
mod tests {
    use super::{Cell, Event, Events, Rc, State};
    #[test]
    fn reentrant_close_detaches_before_late_wake() {
        let state = Rc::new(State {
            native: Cell::new(std::ptr::null_mut()),
            events: Events::default(),
            hovered: Cell::new(false),
            checking_close: Cell::new(false),
        });
        let weak = Rc::downgrade(&state);
        state.events.close.replace(Some(Box::new(move || {
            let owner = weak.upgrade().unwrap();
            assert!(owner.events.close.try_borrow_mut().unwrap().is_none());
            owner.wake();
            owner.action(1);
            owner.geometry();
        })));
        let mut event = Event {
            kind: 9,
            flags: 0,
            x: 0.,
            y: 0.,
            dx: 0.,
            dy: 0.,
            count: 0,
            key: std::ptr::null(),
            chars: std::ptr::null(),
        };
        state.dispatch(&event);
        event.kind = 10;
        let _busy = state.events.may_close.borrow_mut();
        assert!(!state.dispatch(&event));
    }
}
