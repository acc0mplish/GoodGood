//! The desktop monitor's window, as the system sees it: never activated by
//! a click, dragged by any point unless locked, a double click showing
//! GoodGood and a right click opening its menu; above other windows or among
//! them, translucent or not, and passing clicks through when asked. The
//! interface draws its content (`frontend::monitors`).
//!
//! The pointer is handled here, before GPUI sees it: a drag moves the window
//! by the pointer's travel on the screen, which stays right however fast the
//! pointer goes, and the menu runs its own message loop outside GPUI's event
//! handling, as the tray's menu does.
use super::{HOST, show_main, wide};
use crate::settings::{DesktopMonitor, SettingsStore};
use goodgood_core::tr;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::{
    ClientToScreen, GetMonitorInfoW, MONITOR_DEFAULTTONULL, MONITOR_DEFAULTTOPRIMARY, MONITORINFO,
    MonitorFromPoint, MonitorFromRect, MonitorFromWindow, ScreenToClient,
};
use windows::Win32::System::Threading::GetCurrentProcessId;
use windows::Win32::UI::Input::KeyboardAndMouse::{GetDoubleClickTime, ReleaseCapture, SetCapture};
use windows::Win32::UI::Shell::{
    DefSubclassProc, QUNS_PRESENTATION_MODE, SHQueryUserNotificationState, SetWindowSubclass,
};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::PCWSTR;

/// The window cannot be dragged.
static LOCKED: AtomicBool = AtomicBool::new(false);
/// A press on the window: where the pointer and the window's client area
/// were (screen pixels), and whether it has moved the window yet.
static PRESS: Mutex<Option<Press>> = Mutex::new(None);
/// When the last click without a drag ended, for a double click.
static CLICKED: Mutex<Option<Instant>> = Mutex::new(None);
/// The top-process rows the interface last drew, in client pixels, for a
/// click to open that process in GoodGood.
static PROCESS_HITS: Mutex<Vec<ProcessHit>> = Mutex::new(Vec::new());

/// One clickable top-process row of the desktop monitor.
#[derive(Clone)]
pub struct ProcessHit {
    /// Left, top, right, bottom in the window's client pixels.
    pub rect: [i32; 4],
    pub pid: serde_json::Value,
    pub create_time: serde_json::Value,
}

/// The interface reports the rows it drew for top processes; an empty list
/// when none are shown.
pub fn set_process_hits(hits: Vec<ProcessHit>) {
    if let Ok(mut saved) = PROCESS_HITS.lock() {
        *saved = hits;
    }
}

fn hit_at(hits: &[ProcessHit], point: POINT) -> Option<ProcessHit> {
    hits.iter()
        .find(|hit| {
            let [left, top, right, bottom] = hit.rect;
            point.x >= left && point.x < right && point.y >= top && point.y < bottom
        })
        .cloned()
}

#[derive(Clone, Copy)]
struct Press {
    pointer: POINT,
    origin: POINT,
    moved: bool,
}

/// How far the pointer travels before a press becomes a drag.
fn drag_threshold() -> (i32, i32) {
    unsafe {
        (
            GetSystemMetrics(SM_CXDRAG).max(1),
            GetSystemMetrics(SM_CYDRAG).max(1),
        )
    }
}

fn cursor() -> POINT {
    let mut point = POINT::default();
    let _ = unsafe { GetCursorPos(&mut point) };
    point
}

/// The client area's top-left corner on the screen.
fn client_origin(hwnd: HWND) -> POINT {
    let mut origin = POINT::default();
    let _ = unsafe { ClientToScreen(hwnd, &mut origin) };
    origin
}

fn emit(value: serde_json::Value) {
    if let Some(app) = HOST.get() {
        let _ = app.emit("goodgood-desktop-monitor", value);
    }
}

/// Handles the pointer and activation of the monitor's window before GPUI.
pub fn install(hwnd: HWND) {
    unsafe {
        let _ = SetWindowSubclass(hwnd, Some(procedure), 0x44_534B, 0);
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
        // Clicks leave the active window active.
        WM_MOUSEACTIVATE => return LRESULT(MA_NOACTIVATE as isize),
        WM_LBUTTONDOWN => {
            *PRESS.lock().unwrap() = Some(Press {
                pointer: cursor(),
                origin: client_origin(hwnd),
                moved: false,
            });
            unsafe { SetCapture(hwnd) };
            return LRESULT(0);
        }
        WM_MOUSEMOVE => {
            let mut press = PRESS.lock().unwrap();
            if let Some(press) = press.as_mut()
                && !LOCKED.load(Ordering::Relaxed)
            {
                let now = cursor();
                let (dx, dy) = (now.x - press.pointer.x, now.y - press.pointer.y);
                let (tx, ty) = drag_threshold();
                if press.moved || dx.abs() >= tx || dy.abs() >= ty {
                    press.moved = true;
                    move_client(hwnd, press.origin.x + dx, press.origin.y + dy);
                }
                return LRESULT(0);
            }
        }
        WM_LBUTTONUP => {
            let press = PRESS.lock().unwrap().take();
            unsafe {
                let _ = ReleaseCapture();
            }
            match press {
                Some(press) if press.moved => {
                    let origin = client_origin(hwnd);
                    emit(serde_json::json!({ "moved": [origin.x, origin.y] }));
                }
                Some(_) => {
                    let mut point = cursor();
                    unsafe {
                        let _ = ScreenToClient(hwnd, &mut point);
                    }
                    let hit = PROCESS_HITS
                        .lock()
                        .ok()
                        .and_then(|hits| hit_at(&hits, point));
                    if let Some(hit) = hit {
                        if let Ok(mut clicked) = CLICKED.lock() {
                            *clicked = None;
                        }
                        emit(serde_json::json!({
                            "reveal": {"pid": hit.pid, "createTime": hit.create_time}
                        }));
                        return LRESULT(0);
                    }
                    let mut clicked = CLICKED.lock().unwrap();
                    let double = unsafe { GetDoubleClickTime() } as u128;
                    if clicked.is_some_and(|at| at.elapsed().as_millis() <= double) {
                        *clicked = None;
                        drop(clicked);
                        if let Some(app) = HOST.get() {
                            show_main(app);
                        }
                    } else {
                        *clicked = Some(Instant::now());
                    }
                }
                None => {}
            }
            return LRESULT(0);
        }
        WM_CAPTURECHANGED => {
            // Lost to another window mid-drag: where it got to stays.
            if let Some(press) = PRESS.lock().unwrap().take()
                && press.moved
            {
                let origin = client_origin(hwnd);
                emit(serde_json::json!({ "moved": [origin.x, origin.y] }));
            }
        }
        WM_LBUTTONDBLCLK | WM_RBUTTONDOWN | WM_RBUTTONDBLCLK => return LRESULT(0),
        WM_RBUTTONUP => {
            menu(hwnd);
            return LRESULT(0);
        }
        _ => {}
    }
    unsafe { DefSubclassProc(hwnd, message, w, l) }
}

/// Moves the window so that its client area's top-left corner is at (x, y).
fn move_client(hwnd: HWND, x: i32, y: i32) {
    let origin = client_origin(hwnd);
    let mut frame = RECT::default();
    let _ = unsafe { GetWindowRect(hwnd, &mut frame) };
    unsafe {
        let _ = SetWindowPos(
            hwnd,
            None,
            frame.left + x - origin.x,
            frame.top + y - origin.y,
            0,
            0,
            SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
        );
    }
}

/// The monitor's menu at the pointer. Showing GoodGood happens here; the
/// interface changes the settings for the other items.
fn menu(hwnd: HWND) {
    let Some(app) = HOST.get() else {
        return;
    };
    let monitor = app.state::<SettingsStore>().get().desktop_monitor;
    unsafe {
        let Ok(menu) = CreatePopupMenu() else {
            return;
        };
        let check = |on: bool| if on { MF_CHECKED } else { MF_UNCHECKED };
        let items = [
            (1, tr!("components.desktop.menu.open"), MF_STRING),
            (0, String::new(), MF_SEPARATOR),
            (
                2,
                tr!("components.desktop.menu.topmost"),
                MF_STRING | check(monitor.topmost),
            ),
            (
                3,
                tr!("components.desktop.menu.locked"),
                MF_STRING | check(monitor.locked),
            ),
            (
                6,
                tr!("components.desktop.menu.autoHide"),
                MF_STRING | check(monitor.auto_hide_fullscreen),
            ),
            (0, String::new(), MF_SEPARATOR),
            (4, tr!("components.desktop.menu.settings"), MF_STRING),
            (5, tr!("components.desktop.menu.hide"), MF_STRING),
        ];
        let texts: Vec<Vec<u16>> = items.iter().map(|(_, text, _)| wide(text)).collect();
        for ((id, _, flags), text) in items.iter().zip(&texts) {
            let text = if *flags == MF_SEPARATOR {
                PCWSTR::null()
            } else {
                PCWSTR(text.as_ptr())
            };
            let _ = AppendMenuW(menu, *flags, *id, text);
        }
        let point = cursor();
        let _ = SetForegroundWindow(hwnd);
        let selected = TrackPopupMenu(
            menu,
            TPM_RETURNCMD | TPM_RIGHTBUTTON,
            point.x,
            point.y,
            None,
            hwnd,
            None,
        )
        .0;
        let _ = DestroyMenu(menu);
        let item = match selected {
            1 => {
                show_main(app);
                return;
            }
            2 => "topmost",
            3 => "locked",
            4 => "settings",
            5 => "hide",
            6 => "autoHide",
            _ => return,
        };
        emit(serde_json::json!({ "menu": item }));
    }
}

/// Where the monitor opens, physical pixels: where it was left, if that is
/// still on a display, or else `margin` inside the top-right corner of the
/// primary display's work area. `width` and `height` are its client size.
pub fn origin(position: Option<[i32; 2]>, width: i32, height: i32, margin: i32) -> (i32, i32) {
    if let Some([x, y]) = position {
        let rect = RECT {
            left: x,
            top: y,
            right: x + width.max(1),
            bottom: y + height.max(1),
        };
        if !unsafe { MonitorFromRect(&rect, MONITOR_DEFAULTTONULL) }.is_invalid() {
            return (x, y);
        }
    }
    let monitor = unsafe { MonitorFromPoint(POINT::default(), MONITOR_DEFAULTTOPRIMARY) };
    let mut info = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    let _ = unsafe { GetMonitorInfoW(monitor, &mut info) };
    (info.rcWork.right - width - margin, info.rcWork.top + margin)
}

/// Gives the window a client area of `width` × `height` at (x, y) and the
/// monitor's settings, and shows it without activating it.
pub fn show(hwnd: HWND, monitor: &DesktopMonitor, x: i32, y: i32, width: i32, height: i32) {
    LOCKED.store(monitor.locked, Ordering::Relaxed);
    let alpha = (f32::from(monitor.opacity.clamp(10, 100)) * 2.55).round() as u8;
    unsafe {
        let style = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
        let through = WS_EX_TRANSPARENT.0 as isize;
        let layered = WS_EX_LAYERED.0 as isize;
        // Clicks pass through a layered window marked transparent.
        let wanted = if monitor.click_through {
            style | through | layered
        } else if alpha < 255 {
            (style & !through) | layered
        } else {
            style & !through & !layered
        };
        if wanted != style {
            SetWindowLongPtrW(hwnd, GWL_EXSTYLE, wanted);
        }
        if wanted & layered != 0 {
            let _ = SetLayeredWindowAttributes(hwnd, COLORREF(0), alpha, LWA_ALPHA);
        }
        let mut frame = RECT::default();
        let mut client = RECT::default();
        let _ = GetWindowRect(hwnd, &mut frame);
        let _ = GetClientRect(hwnd, &mut client);
        let origin = client_origin(hwnd);
        // A test instance's monitor stays beneath the desktop's windows.
        let test = std::env::args().any(|arg| arg == "--test");
        let _ = SetWindowPos(
            hwnd,
            Some(if test {
                HWND_BOTTOM
            } else if monitor.topmost {
                HWND_TOPMOST
            } else {
                HWND_NOTOPMOST
            }),
            x - (origin.x - frame.left),
            y - (origin.y - frame.top),
            width + (frame.right - frame.left) - client.right,
            height + (frame.bottom - frame.top) - client.bottom,
            SWP_NOACTIVATE | SWP_SHOWWINDOW | SWP_FRAMECHANGED,
        );
    }
}

/// The client area's top-left corner, physical pixels.
pub fn position(hwnd: HWND) -> (i32, i32) {
    let origin = client_origin(hwnd);
    (origin.x, origin.y)
}

/// Whether a window's rectangle covers its monitor, allowing the few pixels
/// borderless full-screen windows can miss at fractional scales.
fn covers(window: [i32; 4], monitor: [i32; 4]) -> bool {
    const TOLERANCE: i32 = 2;
    window[0] <= monitor[0] + TOLERANCE
        && window[1] <= monitor[1] + TOLERANCE
        && window[2] >= monitor[2] - TOLERANCE
        && window[3] >= monitor[3] - TOLERANCE
}

/// Whether the desktop monitor hides for the current foreground state.
/// Presentation mode covers every display; otherwise only a full-screen
/// window on the monitor holding the desktop monitor hides it.
fn hiding_decision(
    auto_hide: bool,
    presentation: bool,
    same_monitor: bool,
    covers_monitor: bool,
) -> bool {
    auto_hide && (presentation || (same_monitor && covers_monitor))
}

fn monitor_rect(hwnd: HWND) -> Option<[i32; 4]> {
    let monitor = unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONULL) };
    if monitor.is_invalid() {
        return None;
    }
    let mut info = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    if !unsafe { GetMonitorInfoW(monitor, &mut info) }.as_bool() {
        return None;
    }
    Some([
        info.rcMonitor.left,
        info.rcMonitor.top,
        info.rcMonitor.right,
        info.rcMonitor.bottom,
    ])
}

fn is_shell_window(hwnd: HWND) -> bool {
    let mut buffer = [0u16; 64];
    let length = unsafe { GetClassNameW(hwnd, &mut buffer) };
    if length <= 0 {
        return false;
    }
    let class = String::from_utf16_lossy(&buffer[..length as usize]);
    matches!(
        class.as_str(),
        "Progman" | "WorkerW" | "Shell_TrayWnd" | "Shell_SecondaryTrayWnd"
    ) || class.starts_with("Shell_")
}

/// Whether a foreground full-screen app (or presentation mode) currently
/// covers the monitor that holds the desktop monitor window.
pub fn fullscreen_hiding(hwnd: HWND) -> bool {
    let presentation = matches!(
        unsafe { SHQueryUserNotificationState() },
        Ok(state) if state == QUNS_PRESENTATION_MODE
    );
    if hiding_decision(true, presentation, false, false) {
        return true;
    }
    let foreground = unsafe { GetForegroundWindow() };
    if foreground.0.is_null() || foreground == hwnd {
        return false;
    }
    let root = unsafe { GetAncestor(foreground, GA_ROOT) };
    let target = if root.0.is_null() { foreground } else { root };
    if target == hwnd || is_shell_window(target) {
        return false;
    }
    let mut pid = 0u32;
    unsafe { GetWindowThreadProcessId(target, Some(&mut pid)) };
    if pid == 0 || pid == unsafe { GetCurrentProcessId() } {
        return false;
    }
    let same_monitor = unsafe { MonitorFromWindow(target, MONITOR_DEFAULTTONULL) }
        == unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONULL) };
    let covered = monitor_rect(target).is_some_and(|monitor| {
        let mut rect = RECT::default();
        unsafe { GetWindowRect(target, &mut rect) }
            .is_ok_and(|()| covers([rect.left, rect.top, rect.right, rect.bottom], monitor))
    });
    hiding_decision(true, false, same_monitor, covered)
}

/// Whether another app's foreground window covers its monitor completely or
/// Windows reports presentation mode. A maximized window leaves the taskbar
/// uncovered and is not counted; GoodGood's own windows and shell windows are
/// excluded. Reuses the same `covers` test as the desktop monitor's auto-hide.
fn foreground_fullscreen_decision(
    presentation: bool,
    own_process: bool,
    shell: bool,
    covered: bool,
) -> bool {
    presentation || (!own_process && !shell && covered)
}

/// Whether another app currently runs full screen in the foreground.
pub fn foreground_fullscreen() -> bool {
    let presentation = matches!(
        unsafe { SHQueryUserNotificationState() },
        Ok(state) if state == QUNS_PRESENTATION_MODE
    );
    if foreground_fullscreen_decision(presentation, false, false, false) {
        return true;
    }
    let foreground = unsafe { GetForegroundWindow() };
    if foreground.0.is_null() {
        return false;
    }
    let root = unsafe { GetAncestor(foreground, GA_ROOT) };
    let target = if root.0.is_null() { foreground } else { root };
    if is_shell_window(target) {
        return false;
    }
    let mut pid = 0u32;
    unsafe { GetWindowThreadProcessId(target, Some(&mut pid)) };
    let own_process = pid == 0 || pid == unsafe { GetCurrentProcessId() };
    let covered = monitor_rect(target).is_some_and(|monitor| {
        let mut rect = RECT::default();
        unsafe { GetWindowRect(target, &mut rect) }
            .is_ok_and(|()| covers([rect.left, rect.top, rect.right, rect.bottom], monitor))
    });
    foreground_fullscreen_decision(false, own_process, false, covered)
}

/// Hides or restores the desktop monitor without moving it, changing its
/// z-order or activating it.
pub fn set_fullscreen_hidden(hwnd: HWND, hidden: bool) {
    let flags = if hidden {
        SWP_HIDEWINDOW | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE
    } else {
        SWP_SHOWWINDOW | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE
    };
    unsafe {
        let _ = SetWindowPos(hwnd, None, 0, 0, 0, 0, flags);
    }
}

#[cfg(test)]
mod tests {
    use super::{ProcessHit, covers, foreground_fullscreen_decision, hiding_decision, hit_at};
    use windows::Win32::Foundation::POINT;

    #[test]
    fn a_process_row_hit_uses_client_pixels_and_ignores_empty_areas() {
        let hits = vec![ProcessHit {
            rect: [8, 100, 240, 124],
            pid: serde_json::json!(7),
            create_time: serde_json::json!(11),
        }];
        let hit = hit_at(&hits, POINT { x: 20, y: 110 }).unwrap();
        assert_eq!(hit.pid, serde_json::json!(7));
        assert_eq!(hit.create_time, serde_json::json!(11));
        assert!(hit_at(&hits, POINT { x: 20, y: 100 }).is_some());
        // Bottom and right edges are exclusive, as a row is half-open.
        assert!(hit_at(&hits, POINT { x: 240, y: 110 }).is_none());
        assert!(hit_at(&hits, POINT { x: 20, y: 124 }).is_none());
        assert!(hit_at(&hits, POINT { x: 7, y: 110 }).is_none());
        assert!(hit_at(&[], POINT { x: 20, y: 110 }).is_none());
    }

    #[test]
    fn full_screen_cover_allows_a_small_edge_tolerance() {
        let monitor = [0, 0, 1920, 1080];
        assert!(covers([0, 0, 1920, 1080], monitor));
        assert!(covers([-2, -2, 1922, 1082], monitor));
        assert!(covers([0, 0, 1918, 1080], monitor));
        assert!(!covers([0, 0, 1917, 1080], monitor));
        // A maximized window leaves the taskbar uncovered.
        assert!(!covers([0, 0, 1920, 1040], monitor));
        assert!(!covers([100, 100, 1000, 700], monitor));
    }

    #[test]
    fn fullscreen_alerts_ignore_own_shell_and_presentation_rules() {
        assert!(foreground_fullscreen_decision(false, false, false, true));
        assert!(!foreground_fullscreen_decision(false, true, false, true));
        assert!(!foreground_fullscreen_decision(false, false, true, true));
        assert!(!foreground_fullscreen_decision(false, false, false, false));
        assert!(foreground_fullscreen_decision(true, false, false, false));
        assert!(foreground_fullscreen_decision(true, true, true, false));
    }

    #[test]
    fn multi_monitor_hides_only_when_the_fullscreen_window_shares_the_monitor() {
        // Another monitor's full-screen app does not cover the desktop monitor.
        assert!(!hiding_decision(true, false, false, true));
        assert!(hiding_decision(true, false, true, true));
        // Same monitor without full-screen coverage keeps it visible.
        assert!(!hiding_decision(true, false, true, false));
        // Presentation mode hides on every display.
        assert!(hiding_decision(true, true, false, false));
        // Off unless explicitly enabled.
        assert!(!hiding_decision(false, true, true, true));
    }
}
