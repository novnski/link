//! Link's single-window presentation adapter. GPUI still creates the window,
//! owns the element tree, layout, input, accessibility tree and
//! all application state. Reuse the standard macOS services, substituting a
//! retained Core Animation presentation of the primitives used by this app.
mod host;
pub mod paint;

use anyhow::Result;
use futures_channel::oneshot;
use gpui::*;
use std::{
    cell::Cell,
    ffi::OsString,
    path::{Path, PathBuf},
    rc::Rc,
    sync::Arc,
};

pub fn application(surface: paint::Surface) -> Application {
    Application::with_platform(Rc::new(LocalPlatform {
        surface,
        services: gpui_platform::current_platform(false),
        window: Cell::new(None),
    }))
}
struct LocalPlatform {
    surface: paint::Surface,
    services: Rc<dyn Platform>,
    window: Cell<Option<AnyWindowHandle>>,
}

// All non-window platform behavior is provided by GPUI's MacPlatform.
macro_rules! platform_services {
    ($(fn $name:ident($($arg:ident:$ty:ty),*) $(-> $ret:ty)?;)+) => {
        $(fn $name(&self,$($arg:$ty),*) $(-> $ret)? {self.services.$name($($arg),*)})+
    }
}
impl Platform for LocalPlatform {
    fn open_window(
        &self,
        handle: AnyWindowHandle,
        options: WindowParams,
    ) -> Result<Box<dyn PlatformWindow>> {
        let window = host::Host::new(options, self.services.clone(), self.surface.clone())?;
        self.window.set(Some(handle));
        Ok(Box::new(window))
    }
    fn active_window(&self) -> Option<AnyWindowHandle> {
        self.window.get().filter(|_| host::active())
    }
    fn window_stack(&self) -> Option<Vec<AnyWindowHandle>> {
        Some(self.window.get().into_iter().collect())
    }
    fn set_cursor_style(&self, style: CursorStyle) {
        host::cursor(style);
    }
    platform_services! {
        fn platform_info()->PlatformInfo;
        fn background_executor()->BackgroundExecutor;
        fn foreground_executor()->ForegroundExecutor;
        fn text_system()->Arc<dyn PlatformTextSystem>;
        fn run(ready:Box<dyn FnOnce()>);
        fn quit();
        fn restart(path:Option<PathBuf>,arguments:Vec<OsString>);
        fn activate(ignore:bool);
        fn set_activation_policy(policy:ActivationPolicy);
        fn hide();
        fn hide_other_apps();
        fn unhide_other_apps();
        fn displays()->Vec<Rc<dyn PlatformDisplay>>;
        fn primary_display()->Option<Rc<dyn PlatformDisplay>>;
        fn on_displays_changed(callback:Box<dyn FnMut()>);
        fn window_appearance()->WindowAppearance;
        fn set_window_appearance(appearance:Option<WindowAppearance>);
        fn open_url(url:&str);
        fn on_open_urls(callback:Box<dyn FnMut(Vec<String>)>);
        fn register_url_scheme(url:&str)->Task<Result<()>>;
        fn prompt_for_paths(options:PathPromptOptions)->oneshot::Receiver<Result<Option<Vec<PathBuf>>>>;
        fn prompt_for_new_path(directory:&Path,suggested_name:Option<&str>)->oneshot::Receiver<Result<Option<PathBuf>>>;
        fn can_select_mixed_files_and_dirs()->bool;
        fn reveal_path(path:&Path);
        fn open_with_system(path:&Path);
        fn on_quit(callback:Box<dyn FnMut()->bool>);
        fn on_reopen(callback:Box<dyn FnMut()>);
        fn on_system_sleep(callback:Box<dyn FnMut()>);
        fn on_system_wake(callback:Box<dyn FnMut()>);
        fn set_menus(menus:Vec<Menu>,keys:&Keymap);
        fn set_dock_menu(menu:Vec<MenuItem>,keys:&Keymap);
        fn on_app_menu_action(callback:Box<dyn FnMut(&dyn Action)>);
        fn on_will_open_app_menu(callback:Box<dyn FnMut()>);
        fn on_validate_app_menu_command(callback:Box<dyn FnMut(&dyn Action)->bool>);
        fn thermal_state()->ThermalState;
        fn on_thermal_state_change(callback:Box<dyn FnMut()>);
        fn prevent_idle_sleep(reason:&str)->Task<Result<ActivityGuard>>;
        fn app_path()->Result<PathBuf>;
        fn path_for_auxiliary_executable(name:&str)->Result<PathBuf>;
        fn hide_cursor_until_mouse_moves();
        fn is_cursor_visible()->bool;
        fn should_auto_hide_scrollbars()->bool;
        fn read_from_clipboard()->Option<ClipboardItem>;
        fn write_to_clipboard(item:ClipboardItem);
        fn read_from_find_pasteboard()->Option<ClipboardItem>;
        fn write_to_find_pasteboard(item:ClipboardItem);
        fn write_credentials(url:&str,username:&str,password:&[u8])->Task<Result<()>>;
        fn read_credentials(url:&str)->Task<Result<Option<(String,Vec<u8>)>>>;
        fn delete_credentials(url:&str)->Task<Result<()>>;
        fn keyboard_layout()->Box<dyn PlatformKeyboardLayout>;
        fn keyboard_mapper()->Rc<dyn PlatformKeyboardMapper>;
        fn on_keyboard_layout_change(callback:Box<dyn FnMut()>);
    }
}

/// Launch Services uses LSEnvironment in the signed bundle. Direct launches
/// (including cargo run) skip it. libmalloc reads this option before main, so
/// replace the process image once before creating any UI or worker threads.
/// An explicit allocator preference from the caller always takes precedence.
pub fn compact_allocations() {
    use std::{env, os::unix::process::CommandExt, process::Command};
    if env::var_os("MallocSpaceEfficient").is_some()
        || env::var_os("LINK_MALLOC_BOOTSTRAPPED").is_some()
    {
        return;
    }
    if let Ok(executable) = env::current_exe() {
        let err = Command::new(executable)
            .args(env::args_os().skip(1))
            .env("MallocSpaceEfficient", "1")
            .env("LINK_MALLOC_BOOTSTRAPPED", "1")
            .exec();
        eprintln!("Link could not select the compact allocator: {err}");
    }
}
