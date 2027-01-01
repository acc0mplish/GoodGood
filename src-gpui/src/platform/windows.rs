//! Windows integration stays outside the GPUI view model.
use crate::{AppState, Options, native_runtime::Host, sampler::Control};
use gpui_kit::{App, Window};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};

#[path = "file_drop.rs"]
mod file_drop;

pub(crate) fn attach_window(host: &Host, options: &Options, window: &mut Window, cx: &mut App) {
    if let Ok(handle) = window.window_handle()
        && let RawWindowHandle::Win32(handle) = handle.as_raw()
    {
        host.bind_window(windows::Win32::Foundation::HWND(handle.hwnd.get() as _));
    }
    if let Some(native) = host.get_window("main") {
        if options.hidden
            && let Err(error) = native.prepare_hidden_size(options.width, options.height)
        {
            log::warn!(
                "initial native size failed: {}",
                goodgood_core::diagnostics::failure(&error.to_string())
            );
        }
        if options.hidden {
            // SetWindowPos dispatches WM_SIZE synchronously while this window is
            // already borrowed. Refresh GPUI's viewport after that callback returns.
            window.bounds_changed(cx);
        }
        if !options.test
            && let (Ok(hwnd), Ok(dir)) = (native.hwnd(), host.path().app_config_dir())
        {
            crate::window_state::install(hwnd, dir.join("preferences.json"));
        }
        crate::shell::follow_visibility(&native);
        if let Ok(hwnd) = native.hwnd() {
            crate::shell::apply_window_icons(hwnd);
            if !options.test {
                crate::shell::refresh_pinned_icons_once();
            }
            crate::hotkey::install_key_context(hwnd);
            file_drop::install(host, hwnd);
            goodgood_service::admin::window_relaunch(&host.config().identifier, hwnd);
            crate::window_motion::install(hwnd);
            crate::activation::install(hwnd);
            crate::power::install(hwnd);
        }
        crate::shell::apply_theme(
            host,
            host.state::<crate::settings::SettingsStore>().get().theme,
        );

        let hwnd = native.hwnd().expect("native window").0 as isize;
        host.state::<AppState>()
            .sampler
            .send(Control::SetWindowProbe(Box::new(move || {
                crate::shell::sampling_state(windows::Win32::Foundation::HWND(hwnd as _))
            })));
        if !options.test {
            crate::hotkey::init(host, &native);
        }
        if !options.test || crate::shell::test_tray_delay().is_some() {
            let _ = crate::shell::build_tray(host);
        }
        crate::shell::apply_taskbar_monitor(
            host,
            &host
                .state::<crate::settings::SettingsStore>()
                .get()
                .taskbar_monitor,
        );
        if options.hidden {
            crate::shell::started_hidden(host.state::<AppState>().task_manager_start);
        }
    }
    if let Err(error) = crate::instance::install(host, |app, args| {
        // An administrator start's verified handoff replaces this process.
        if !goodgood_core::privilege::is_elevated()
            && goodgood_service::admin::trusted_handoff(&app.config().identifier, &args)
        {
            app.exit(0);
            return;
        }
        goodgood_service::admin::acknowledge(&args);
        if goodgood_service::taskmgr::ready::queue(&args) {
            let _ = app.emit("goodgood-taskmgr-ready", ());
        } else if let Some(path) = crate::commands::explorer_menu::find_lockers_path(&args) {
            crate::shell::show_main(app);
            let _ = app.emit("goodgood-find-lockers", path);
        } else if !args.iter().any(|arg| arg == "--hidden") {
            crate::shell::show_main(app);
        }
    }) {
        log::error!("instance receiver failed: code={}", error.code().0);
    }
}
pub(crate) fn supports_backdrop() -> bool {
    crate::shell::supports_mica()
}
pub(crate) fn is_dark(theme: crate::settings::Theme) -> bool {
    crate::shell::dark(theme)
}
pub(crate) fn system_motion() -> bool {
    crate::shell::animations_enabled()
}
pub(crate) fn update_targets() -> [String; 2] {
    let platform = format!("{}-{}", std::env::consts::OS, std::env::consts::ARCH);
    [platform.clone(), format!("{platform}-nsis")]
}

/// Describes why the current process's window station cannot display windows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct NonInteractiveSession {
    pub session_id: Option<u32>,
    pub station_flags: Option<u32>,
}

impl NonInteractiveSession {
    pub(crate) fn session_label(&self) -> String {
        self.session_id
            .map_or_else(|| "unknown".into(), |id| id.to_string())
    }

    pub(crate) fn station_flags_label(&self) -> String {
        self.station_flags
            .map_or_else(|| "unavailable".into(), |flags| format!("{flags:#010x}"))
    }
}

impl std::fmt::Display for NonInteractiveSession {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.session_id {
            Some(id) => write!(
                f,
                "cannot start GoodGood in a non-interactive Windows session (session {id}); launch it from an interactive desktop session"
            ),
            None => write!(
                f,
                "cannot start GoodGood in a non-interactive Windows session; launch it from an interactive desktop session"
            ),
        }
    }
}

fn window_station_check(
    session_id: Option<u32>,
    station_flags: Option<u32>,
) -> Result<(), NonInteractiveSession> {
    use windows::Win32::UI::WindowsAndMessaging::WSF_VISIBLE;
    if station_flags.is_some_and(|flags| flags & (WSF_VISIBLE as u32) != 0) {
        Ok(())
    } else {
        Err(NonInteractiveSession {
            session_id,
            station_flags,
        })
    }
}

/// The logon session this process runs in; none when Windows does not say.
pub(crate) fn logon_session() -> Option<u32> {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn ProcessIdToSessionId(pid: u32, session: *mut u32) -> i32;
    }

    let mut session = 0u32;
    (unsafe { ProcessIdToSessionId(std::process::id(), &mut session) } != 0).then_some(session)
}

/// Checks whether this process's window station can display desktop windows
/// (`WSF_VISIBLE`). Services, OpenSSH logins and non-interactive scheduled
/// tasks run in Session 0 without a visible window station.
pub(crate) fn require_interactive_desktop() -> Result<(), NonInteractiveSession> {
    use windows::Win32::Foundation::HANDLE;
    use windows::Win32::System::StationsAndDesktops::{
        GetProcessWindowStation, GetUserObjectInformationW, UOI_FLAGS, USEROBJECTFLAGS,
    };

    let session_id = logon_session();
    let station_flags = unsafe { GetProcessWindowStation() }
        .ok()
        .and_then(|station| {
            let mut flags = USEROBJECTFLAGS::default();
            unsafe {
                GetUserObjectInformationW(
                    HANDLE(station.0),
                    UOI_FLAGS,
                    Some((&raw mut flags).cast()),
                    std::mem::size_of::<USEROBJECTFLAGS>() as u32,
                    None,
                )
            }
            .is_ok()
            .then_some(flags.dwFlags)
        });
    window_station_check(session_id, station_flags)
}

#[cfg(test)]
mod tests {
    use super::{NonInteractiveSession, require_interactive_desktop, window_station_check};
    use windows::Win32::UI::WindowsAndMessaging::WSF_VISIBLE;

    #[test]
    fn visible_window_station_is_accepted_and_non_interactive_is_rejected() {
        assert_eq!(
            window_station_check(Some(1), Some(WSF_VISIBLE as u32)),
            Ok(())
        );
        assert_eq!(
            window_station_check(Some(2), Some((WSF_VISIBLE as u32) | 0x2)),
            Ok(())
        );

        let session0 = window_station_check(Some(0), Some(0)).unwrap_err();
        assert_eq!(
            session0,
            NonInteractiveSession {
                session_id: Some(0),
                station_flags: Some(0),
            }
        );
        assert_eq!(session0.session_label(), "0");
        assert_eq!(session0.station_flags_label(), "0x00000000");
        assert!(session0.to_string().contains("session 0"));

        let missing = window_station_check(None, None).unwrap_err();
        assert_eq!(missing.session_label(), "unknown");
        assert_eq!(missing.station_flags_label(), "unavailable");
        assert!(missing.to_string().contains("non-interactive"));

        // Must never panic regardless of whether tests run on a desktop or over SSH.
        let _ = require_interactive_desktop();
    }
}
