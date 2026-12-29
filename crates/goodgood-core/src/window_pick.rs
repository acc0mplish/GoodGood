//! Finding the window under the pointer and the process that owns it.
//!
//! The window aimer runs with standard rights: the desktop window manager
//! and user32 expose every visible top-level window, its rectangle and its
//! owning process to any interactive session.

use serde::Serialize;
use windows::Win32::Foundation::{FILETIME, HWND, LPARAM, POINT, RECT};
use windows::Win32::Graphics::Dwm::{
    DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute,
};
use windows::Win32::System::Threading::{OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GA_ROOT, GetAncestor, GetClassNameW, GetWindowRect, GetWindowTextW,
    GetWindowThreadProcessId, IsWindowVisible, WindowFromPoint,
};
use windows::core::BOOL;

use crate::util::{filetime_ticks, ticks_to_unix_ms};

/// A window the aimer can choose, with its owning process and its rectangle
/// in physical screen pixels.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WindowInfo {
    pub pid: u32,
    /// Unix ms creation time of the owning process, when it can be read.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub create_time: Option<i64>,
    pub title: String,
    pub class: String,
    /// Left, top, right, bottom in physical screen pixels.
    pub rect: [i32; 4],
}

/// The topmost selectable window at `(x, y)`. Windows of GoodGood itself
/// (including the aimer's own border window) are skipped, so the window
/// behind them is found.
pub fn target_at(x: i32, y: i32, self_pid: u32) -> Option<WindowInfo> {
    let point = POINT { x, y };
    let direct = unsafe { WindowFromPoint(point) };
    if !direct.is_invalid()
        && let Some(window) = selectable(direct, self_pid)
        && contains(window.rect, x, y)
    {
        return Some(window);
    }
    // The window found at the point belonged to GoodGood or did not cover
    // it: walk the top-level windows in z-order.
    let mut search = Search {
        x,
        y,
        self_pid,
        found: None,
    };
    unsafe {
        let _ = EnumWindows(Some(visit), LPARAM(&raw mut search as isize));
    }
    search.found
}

struct Search {
    x: i32,
    y: i32,
    self_pid: u32,
    found: Option<WindowInfo>,
}

unsafe extern "system" fn visit(window: HWND, lparam: LPARAM) -> BOOL {
    // SAFETY: `target_at` passes its search state and outlives the enumeration.
    let search = unsafe { &mut *(lparam.0 as *mut Search) };
    if let Some(info) = selectable(window, search.self_pid)
        && contains(info.rect, search.x, search.y)
    {
        search.found = Some(info);
        return false.into();
    }
    true.into()
}

/// The root top-level window of `window`, described when it is visible, on
/// screen and owned by another process.
fn selectable(window: HWND, self_pid: u32) -> Option<WindowInfo> {
    let mut hwnd = window;
    unsafe {
        let root = GetAncestor(hwnd, GA_ROOT);
        if !root.is_invalid() {
            hwnd = root;
        }
    }
    let mut pid = 0u32;
    unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
    let visible = unsafe { IsWindowVisible(hwnd) }.as_bool();
    let mut cloak = 0u32;
    let cloaked = unsafe {
        DwmGetWindowAttribute(
            hwnd,
            DWMWA_CLOAKED,
            (&raw mut cloak).cast(),
            size_of::<u32>() as u32,
        )
    }
    .is_ok()
        && cloak != 0;
    let mut rect = RECT::default();
    let mut frame = RECT::default();
    let extended = unsafe {
        DwmGetWindowAttribute(
            hwnd,
            DWMWA_EXTENDED_FRAME_BOUNDS,
            (&raw mut frame).cast(),
            size_of::<RECT>() as u32,
        )
    }
    .is_ok()
        && frame.right > frame.left
        && frame.bottom > frame.top;
    let bounds = if extended {
        frame
    } else {
        if unsafe { GetWindowRect(hwnd, &mut rect) }.is_err() {
            return None;
        }
        rect
    };
    let rect = [bounds.left, bounds.top, bounds.right, bounds.bottom];
    if !selectable_parts(visible, cloaked, pid, self_pid, rect) {
        return None;
    }
    let mut title = [0u16; 512];
    let title_len = unsafe { GetWindowTextW(hwnd, &mut title) }.max(0) as usize;
    let title = String::from_utf16_lossy(&title[..title_len.min(title.len())]);
    let mut class = [0u16; 256];
    let class_len = unsafe { GetClassNameW(hwnd, &mut class) }.max(0) as usize;
    let class = String::from_utf16_lossy(&class[..class_len.min(class.len())]);
    Some(WindowInfo {
        pid,
        create_time: process_create_time(pid),
        title,
        class,
        rect,
    })
}

/// Whether a window is a candidate at all, independent of the system calls.
fn selectable_parts(visible: bool, cloaked: bool, pid: u32, self_pid: u32, rect: [i32; 4]) -> bool {
    visible && !cloaked && pid != 0 && pid != self_pid && rect[2] > rect[0] && rect[3] > rect[1]
}

/// Whether `(x, y)` lies inside `rect` (left, top, right, bottom).
fn contains(rect: [i32; 4], x: i32, y: i32) -> bool {
    x >= rect[0] && x < rect[2] && y >= rect[1] && y < rect[3]
}

/// Unix ms creation time of a live process, read once when it is chosen.
fn process_create_time(pid: u32) -> Option<i64> {
    let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }.ok()?;
    let mut created = FILETIME::default();
    let mut exited = FILETIME::default();
    let mut kernel = FILETIME::default();
    let mut user = FILETIME::default();
    unsafe {
        windows::Win32::System::Threading::GetProcessTimes(
            handle,
            &mut created,
            &mut exited,
            &mut kernel,
            &mut user,
        )
    }
    .ok()?;
    let _ = unsafe { windows::Win32::Foundation::CloseHandle(handle) };
    Some(ticks_to_unix_ms(filetime_ticks(created)))
}

#[cfg(test)]
mod tests {
    use super::{contains, selectable_parts};

    #[test]
    fn a_point_is_inside_only_its_window() {
        let rect = [10, 20, 110, 220];
        assert!(contains(rect, 10, 20));
        assert!(contains(rect, 109, 219));
        assert!(!contains(rect, 110, 20));
        assert!(!contains(rect, 10, 220));
        assert!(!contains(rect, 9, 20));
    }

    #[test]
    fn invisible_cloaked_own_or_empty_windows_are_not_candidates() {
        let rect = [0, 0, 100, 100];
        assert!(selectable_parts(true, false, 42, 7, rect));
        assert!(!selectable_parts(false, false, 42, 7, rect));
        assert!(!selectable_parts(true, true, 42, 7, rect));
        assert!(!selectable_parts(true, false, 0, 7, rect));
        assert!(!selectable_parts(true, false, 7, 7, rect));
        assert!(!selectable_parts(true, false, 42, 7, [0, 0, 0, 100]));
        assert!(!selectable_parts(true, false, 42, 7, [0, 0, 100, -1]));
    }
}
