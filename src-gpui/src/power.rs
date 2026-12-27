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
    static SESSION_EVENTS: Cell<bool> = const { Cell::new(false) };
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

/// Registers the window for session and console display notifications.
pub(crate) fn install(hwnd: HWND) {
    let session = unsafe { WTSRegisterSessionNotification(hwnd, NOTIFY_FOR_THIS_SESSION) }
        .inspect_err(registration_failure)
        .is_ok();
    let display = unsafe {
        RegisterPowerSettingNotification(
            HANDLE(hwnd.0),
            &GUID_CONSOLE_DISPLAY_STATE,
            DEVICE_NOTIFY_WINDOW_HANDLE,
        )
    }
    .inspect_err(registration_failure)
    .ok();
    REGISTRATION.set((session, display));
    SESSION_EVENTS.set(session);
    *STATE.lock().unwrap_or_else(|e| e.into_inner()) = Some(Listener {
        machine: Standby::new(modern_standby()),
        applied_paused: false,
    });
    unsafe {
        let _ = SetWindowSubclass(hwnd, Some(procedure), SUBCLASS, 0);
    }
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

fn apply(hwnd: HWND, event: Event) {
    let mut state = STATE.lock().unwrap_or_else(|e| e.into_inner());
    let Some(listener) = state.as_mut() else {
        return;
    };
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
        if paused && !SESSION_EVENTS.with(Cell::get) {
            // Without WTS notifications, poll the session while paused so a
            // remote connection never leaves sampling paused forever.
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
    SESSION_EVENTS.set(false);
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
            PBT_APMSUSPEND => apply(hwnd, Event::Suspend),
            PBT_APMRESUMEAUTOMATIC | PBT_APMRESUMESUSPEND => apply(hwnd, Event::Resume),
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
