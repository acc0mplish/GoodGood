//! Power and session notifications that pause sampling in Modern Standby.
//!
//! The window receives the same broadcasts on every machine. Only a machine
//! with Modern Standby (`AoAc`), a dark console display and no connected
//! remote session pauses; a real suspend always pauses. The decision itself is
//! the pure state machine in `goodgood_core::standby`.

use goodgood_core::standby::{DisplayState, Event, SessionState, Standby};
use std::cell::Cell;
use std::sync::{Mutex, OnceLock};
use windows::{
    Win32::{
        Foundation::{HANDLE, HWND, LPARAM, LRESULT, WPARAM},
        System::{
            Diagnostics::Debug::ReadProcessMemory,
            Power::{
                GetPwrCapabilities, HPOWERNOTIFY, RegisterPowerSettingNotification,
                SYSTEM_POWER_CAPABILITIES, UnregisterPowerSettingNotification,
            },
            RemoteDesktop::{
                NOTIFY_FOR_THIS_SESSION, WTS_CURRENT_SESSION, WTSActive, WTSDisconnected,
                WTSFreeMemory, WTSINFOEXW, WTSQuerySessionInformationW,
                WTSRegisterSessionNotification, WTSSessionInfoEx, WTSUnRegisterSessionNotification,
            },
            SystemServices::GUID_CONSOLE_DISPLAY_STATE,
            Threading::GetCurrentProcess,
        },
        UI::{
            Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass},
            WindowsAndMessaging::*,
        },
    },
    core::{GUID, PWSTR},
};

const SUBCLASS: usize = 0x5057_5231;
const TIMER: usize = 0x5057;
const RECHECK_MS: u32 = 30_000;
const DISPLAY_OFF: u8 = 1;
const DISPLAY_ON: u8 = 2;
const DISPLAY_DIM: u8 = 3;

static MODERN: OnceLock<bool> = OnceLock::new();
static STATE: Mutex<Option<Listener>> = Mutex::new(None);

thread_local! {
    static REGISTRATION: Cell<(bool, Option<HPOWERNOTIFY>)> = const { Cell::new((false, None)) };
}

struct Listener {
    machine: Standby,
    applied_paused: bool,
}

fn modern_standby() -> bool {
    *MODERN.get_or_init(|| {
        let mut caps = SYSTEM_POWER_CAPABILITIES::default();
        unsafe { GetPwrCapabilities(&mut caps) && caps.AoAc }
    })
}

/// Registers the window for session and console display notifications. The
/// subclass and state come first so a notification sent while registering,
/// including the initial display state when the screen is already off, is
/// handled instead of reaching the original window procedure.
pub(crate) fn install(hwnd: HWND) {
    *STATE.lock().unwrap_or_else(|e| e.into_inner()) = Some(Listener {
        machine: Standby::new(modern_standby()),
        applied_paused: false,
    });
    REGISTRATION.set((false, None));
    unsafe {
        let _ = SetWindowSubclass(hwnd, Some(procedure), SUBCLASS, 0);
    }
    let session = unsafe { WTSRegisterSessionNotification(hwnd, NOTIFY_FOR_THIS_SESSION) }
        .inspect_err(registration_failure)
        .is_ok();
    let display = register_display(hwnd);
    REGISTRATION.set((session, display));
}

fn register_display(hwnd: HWND) -> Option<HPOWERNOTIFY> {
    unsafe {
        RegisterPowerSettingNotification(
            HANDLE(hwnd.0),
            &GUID_CONSOLE_DISPLAY_STATE,
            DEVICE_NOTIFY_WINDOW_HANDLE,
        )
    }
    .inspect_err(registration_failure)
    .ok()
}

/// Windows resends the current display state when the notification is
/// registered again, so this recovers a missed display change after a pause.
fn refresh_display(hwnd: HWND) -> bool {
    let (session, previous) = REGISTRATION.replace((false, None));
    unsafe {
        if let Some(handle) = previous {
            let _ = UnregisterPowerSettingNotification(handle);
        }
    }
    let display = register_display(hwnd);
    let refreshed = display.is_some();
    REGISTRATION.set((session, display));
    refreshed
}

fn registration_failure(error: &windows::core::Error) {
    goodgood_core::diagnostics::warn(
        "power notification registration",
        goodgood_core::diagnostics::code(error.code().0 as u32),
    );
}

#[repr(C)]
#[derive(Default)]
struct DisplayChange {
    setting: GUID,
    length: u32,
    state: u32,
}

fn display(l: LPARAM) -> Option<DisplayState> {
    // Copy the fixed header and DWORD together. Even an invalid message
    // pointer should just leave the previous display state alone.
    let mut data = DisplayChange::default();
    unsafe {
        ReadProcessMemory(
            GetCurrentProcess(),
            l.0 as *const _,
            (&raw mut data).cast(),
            size_of::<DisplayChange>(),
            None,
        )
    }
    .ok()?;
    if data.setting != GUID_CONSOLE_DISPLAY_STATE || data.length != 4 || data.state > 2 {
        return None;
    }
    Some(match data.state as u8 + 1 {
        DISPLAY_OFF => DisplayState::Off,
        DISPLAY_ON => DisplayState::On,
        DISPLAY_DIM => DisplayState::Dim,
        _ => return None,
    })
}

/// The current session state from Windows. A failed query still tells
/// remote from local through `SM_REMOTESESSION`, so it can never leave
/// sampling paused forever when the session notifications were missed.
fn query_session() -> SessionState {
    let mut data = PWSTR::null();
    let mut bytes = 0u32;
    let result = unsafe {
        WTSQuerySessionInformationW(
            None,
            WTS_CURRENT_SESSION,
            WTSSessionInfoEx,
            &mut data,
            &mut bytes,
        )
    };
    let remote = unsafe { GetSystemMetrics(SM_REMOTESESSION) } != 0;
    if result.is_ok() && !data.is_null() {
        let state = unsafe {
            let info = data.0.cast::<WTSINFOEXW>();
            let state = if bytes as usize >= size_of::<WTSINFOEXW>() && (*info).Level == 1 {
                let level = &(*info).Data.WTSInfoExLevel1;
                if level.SessionState == WTSDisconnected {
                    Some(SessionState::Disconnected)
                } else if level.SessionState == WTSActive {
                    Some(if remote {
                        SessionState::Remote
                    } else {
                        SessionState::Console
                    })
                } else {
                    None
                }
            } else {
                None
            };
            WTSFreeMemory(data.0.cast());
            state
        };
        if let Some(state) = state {
            return state;
        }
    }
    if remote {
        SessionState::Remote
    } else {
        SessionState::Console
    }
}

fn session_event(code: u32) -> Option<SessionState> {
    Some(match code {
        WTS_CONSOLE_CONNECT => SessionState::Console,
        WTS_CONSOLE_DISCONNECT | WTS_REMOTE_DISCONNECT => SessionState::Disconnected,
        WTS_REMOTE_CONNECT => SessionState::Remote,
        _ => return None,
    })
}

/// Whether a recheck has to ask for the display state again: while paused, or
/// when an earlier registration failed.
fn display_stale() -> bool {
    let paused = STATE
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()
        .is_some_and(|listener| listener.applied_paused);
    let (session, display) = REGISTRATION.replace((false, None));
    REGISTRATION.set((session, display));
    paused || display.is_none()
}

fn apply(hwnd: HWND, event: Event) {
    // Ask Windows for the live display state; without a registration the
    // state is unknown, which keeps sampling running until the next check.
    // This comes before STATE is locked: Windows may send the state to this
    // window while registering, which enters `apply` again on this thread.
    let display_lost = matches!(event, Event::Recheck) && display_stale() && !refresh_display(hwnd);
    let mut state = STATE.lock().unwrap_or_else(|e| e.into_inner());
    let Some(listener) = state.as_mut() else {
        return;
    };
    if display_lost {
        let _ = listener
            .machine
            .apply(Event::Display(DisplayState::Unknown));
    }
    let mut transition = listener.machine.apply(event);
    if transition.query_session {
        let session = query_session();
        transition = listener.machine.apply(Event::Session(session));
    }
    if transition.paused != listener.applied_paused {
        listener.applied_paused = transition.paused;
        let paused = transition.paused;
        let modern = listener.machine.inputs().modern_standby;
        goodgood_core::standby::set_paused(paused);
        drop(state);
        log::info!("standby: paused={paused}; modern={modern}");
        if paused {
            // Recheck regardless of notification registrations: a timer tick
            // also proves the machine is awake and recovers missed resumes.
            unsafe {
                SetTimer(Some(hwnd), TIMER, RECHECK_MS, None);
            }
        } else {
            unsafe {
                let _ = KillTimer(Some(hwnd), TIMER);
            }
        }
        crate::shell::apply_standby(paused);
    }
}

fn close(hwnd: HWND) {
    unsafe {
        let _ = KillTimer(Some(hwnd), TIMER);
    }
    let (session, display) = REGISTRATION.replace((false, None));
    unsafe {
        if session {
            let _ = WTSUnRegisterSessionNotification(hwnd);
        }
        if let Some(handle) = display {
            let _ = UnregisterPowerSettingNotification(handle);
        }
    }
    let mut state = STATE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(listener) = state.as_mut() {
        let was_paused = listener.applied_paused;
        let _ = listener.machine.apply(Event::Closed);
        listener.applied_paused = false;
        drop(state);
        goodgood_core::standby::set_paused(false);
        if was_paused {
            crate::shell::apply_standby(false);
        }
    }
}

unsafe extern "system" fn procedure(
    hwnd: HWND,
    message: u32,
    w: WPARAM,
    l: LPARAM,
    _id: usize,
    _data: usize,
) -> LRESULT {
    match message {
        WM_WTSSESSION_CHANGE => {
            if let Some(session) = session_event(w.0 as u32) {
                apply(hwnd, Event::Session(session));
            }
        }
        WM_POWERBROADCAST => match w.0 as u32 {
            PBT_POWERSETTINGCHANGE => {
                if let Some(display) = display(l) {
                    apply(hwnd, Event::Display(display));
                }
            }
            PBT_APMSUSPEND => {
                crate::commands::devices::dropout_sleep_enter();
                apply(hwnd, Event::Suspend);
            }
            PBT_APMRESUMEAUTOMATIC | PBT_APMRESUMESUSPEND => {
                crate::commands::devices::dropout_sleep_resume();
                apply(hwnd, Event::Resume);
            }
            _ => {}
        },
        WM_ACTIVATE if w.0 & 0xffff != WA_INACTIVE as usize => {
            apply(hwnd, Event::Recheck);
        }
        WM_TIMER if w.0 == TIMER => apply(hwnd, Event::Recheck),
        WM_NCDESTROY => {
            close(hwnd);
            unsafe {
                let _ = RemoveWindowSubclass(hwnd, Some(procedure), SUBCLASS);
            }
        }
        _ => {}
    }
    unsafe { DefSubclassProc(hwnd, message, w, l) }
}
