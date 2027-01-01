//! A small GoodGood notification panel shown in the lower-right corner of the
//! primary display. It never takes activation, wraps its body text, stays for
//! the requested time and can run a click action. It does not depend on the
//! Windows balloon timeout, so the configured display duration is followed.
use std::cell::Cell;
use std::sync::{Arc, Once};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, CreateFontIndirectW, CreateSolidBrush, DT_CALCRECT, DT_END_ELLIPSIS, DT_LEFT,
    DT_NOPREFIX, DT_SINGLELINE, DT_TOP, DT_WORDBREAK, DeleteObject, DrawTextW, EndPaint, FW_NORMAL,
    FW_SEMIBOLD, FillRect, GetDC, HFONT, InvalidateRect, LOGFONTW, PAINTSTRUCT, ReleaseDC,
    SelectObject, SetBkMode, SetTextColor, TRANSPARENT,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::GetDpiForSystem;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetClientRect,
    GetWindowLongPtrW, HWND_TOPMOST, IDC_ARROW, LWA_ALPHA, MA_NOACTIVATE, MSG, PM_REMOVE,
    PeekMessageW, RegisterClassW, SW_SHOWNOACTIVATE, SWP_NOACTIVATE, SWP_SHOWWINDOW,
    SetLayeredWindowAttributes, SetWindowLongPtrW, SetWindowPos, ShowWindow, TranslateMessage,
    WM_LBUTTONUP, WM_MOUSEACTIVATE, WM_PAINT, WNDCLASSW, WS_EX_LAYERED, WS_EX_NOACTIVATE,
    WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GWLP_USERDATA, SPI_GETWORKAREA, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, SystemParametersInfoW,
};
use windows::core::{PCWSTR, w};

const CLASS: PCWSTR = w!("GoodGoodNotification");
const MAX_WIDTH: i32 = 380;
const PADDING: i32 = 14;
const GAP: i32 = 6;
const MARGIN: i32 = 16;
static REGISTER: Once = Once::new();

pub type Click = Arc<dyn Fn() + Send + Sync>;

struct State {
    title: String,
    body: String,
    clicked: Cell<bool>,
    click: Option<Click>,
}

fn instance() -> HINSTANCE {
    unsafe { GetModuleHandleW(None) }
        .map(|module| module.into())
        .unwrap_or_default()
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(Some(0)).collect()
}

fn register_class() {
    REGISTER.call_once(|| unsafe {
        let _ = RegisterClassW(&WNDCLASSW {
            lpfnWndProc: Some(procedure),
            hInstance: instance(),
            lpszClassName: CLASS,
            hCursor: windows::Win32::UI::WindowsAndMessaging::LoadCursorW(None, IDC_ARROW)
                .unwrap_or_default(),
            ..Default::default()
        });
    });
}

fn font(face: &str, pixels: i32, weight: u32) -> HFONT {
    let mut name = [0u16; 32];
    let encoded: Vec<u16> = face.encode_utf16().take(31).collect();
    name[..encoded.len()].copy_from_slice(&encoded);
    unsafe {
        CreateFontIndirectW(&LOGFONTW {
            lfHeight: -pixels.max(1),
            lfWeight: weight as i32,
            lfQuality: windows::Win32::Graphics::Gdi::ANTIALIASED_QUALITY,
            lfFaceName: name,
            ..Default::default()
        })
    }
}

/// The panel's logical width and bottom-right corner within `work`.
fn placement(work: [i32; 4], width: i32, height: i32, scale: f32) -> [i32; 4] {
    let margin = (MARGIN as f32 * scale).round() as i32;
    let max_width = (work[2] - work[0] - margin * 2).max(1);
    let width = ((width as f32 * scale).round() as i32).clamp(1, max_width);
    let height = (height as f32 * scale).round() as i32;
    let x = work[2] - width - margin;
    let y = work[3] - height - margin;
    [x, y, x + width, y + height]
}

fn work_area(hwnd: HWND) -> [i32; 4] {
    let mut rect = RECT::default();
    let result = unsafe {
        SystemParametersInfoW(
            SPI_GETWORKAREA,
            0,
            Some((&raw mut rect).cast()),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
    };
    if result.is_ok() && rect.right > rect.left && rect.bottom > rect.top {
        return [rect.left, rect.top, rect.right, rect.bottom];
    }
    // Fall back to the full monitor holding the window.
    let monitor = unsafe {
        windows::Win32::Graphics::Gdi::MonitorFromWindow(
            hwnd,
            windows::Win32::Graphics::Gdi::MONITOR_DEFAULTTONEAREST,
        )
    };
    let mut info = windows::Win32::Graphics::Gdi::MONITORINFO {
        cbSize: size_of::<windows::Win32::Graphics::Gdi::MONITORINFO>() as u32,
        ..Default::default()
    };
    let ok = unsafe { windows::Win32::Graphics::Gdi::GetMonitorInfoW(monitor, &mut info) };
    if ok.as_bool() {
        [
            info.rcWork.left,
            info.rcWork.top,
            info.rcWork.right,
            info.rcWork.bottom,
        ]
    } else {
        [0, 0, 1920, 1080]
    }
}

fn fonts(scale: f32) -> (HFONT, HFONT) {
    let title = (14. * scale).round() as i32;
    let body = (12. * scale).round() as i32;
    (
        font("Segoe UI", title, FW_SEMIBOLD.0),
        font("Segoe UI", body, FW_NORMAL.0),
    )
}

fn measure(hwnd: HWND, title: &str, body: &str, scale: f32, max_width: i32) -> (i32, i32) {
    unsafe {
        let dc = GetDC(Some(hwnd));
        let (title_font, body_font) = fonts(scale);
        let mut title_wide = wide(title);
        let mut body_wide = wide(body);
        let mut width = 0i32;
        let mut height = 0i32;
        if !title.is_empty() {
            let old = SelectObject(dc, title_font.into());
            let mut area = RECT {
                left: 0,
                top: 0,
                right: max_width - PADDING * 2,
                bottom: 0,
            };
            DrawTextW(
                dc,
                &mut title_wide,
                &mut area,
                DT_CALCRECT | DT_SINGLELINE | DT_NOPREFIX,
            );
            width = width.max(area.right - area.left);
            height += area.bottom - area.top;
            SelectObject(dc, old);
        }
        if !body.is_empty() {
            if height > 0 {
                height += GAP;
            }
            let old = SelectObject(dc, body_font.into());
            let mut area = RECT {
                left: 0,
                top: 0,
                right: max_width - PADDING * 2,
                bottom: 0,
            };
            DrawTextW(
                dc,
                &mut body_wide,
                &mut area,
                DT_CALCRECT | DT_WORDBREAK | DT_NOPREFIX,
            );
            width = width.max(area.right - area.left);
            height += area.bottom - area.top;
            SelectObject(dc, old);
        }
        let _ = DeleteObject(title_font.into());
        let _ = DeleteObject(body_font.into());
        ReleaseDC(Some(hwnd), dc);
        (
            (width + PADDING * 2).clamp(160, max_width),
            (height + PADDING * 2).max(40),
        )
    }
}

unsafe extern "system" fn procedure(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let state = || unsafe {
        let pointer = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const State;
        (!pointer.is_null()).then(|| &*pointer)
    };
    match message {
        WM_PAINT => {
            let mut paint = PAINTSTRUCT::default();
            let dc = unsafe { BeginPaint(hwnd, &mut paint) };
            let mut client = RECT::default();
            let _ = unsafe { GetClientRect(hwnd, &mut client) };
            unsafe {
                let background = CreateSolidBrush(COLORREF(0x0024_2424));
                FillRect(dc, &client, background);
                let _ = DeleteObject(background.into());
                let border = CreateSolidBrush(COLORREF(0x005c_5c5c));
                let edges = [
                    RECT {
                        left: client.left,
                        top: client.top,
                        right: client.right,
                        bottom: client.top + 1,
                    },
                    RECT {
                        left: client.left,
                        top: client.bottom - 1,
                        right: client.right,
                        bottom: client.bottom,
                    },
                    RECT {
                        left: client.left,
                        top: client.top,
                        right: client.left + 1,
                        bottom: client.bottom,
                    },
                    RECT {
                        left: client.right - 1,
                        top: client.top,
                        right: client.right,
                        bottom: client.bottom,
                    },
                ];
                for edge in edges {
                    FillRect(dc, &edge, border);
                }
                let _ = DeleteObject(border.into());
                if let Some(state) = state() {
                    let scale = GetDpiForSystem().max(96) as f32 / 96.;
                    let pad = (PADDING as f32 * scale).round() as i32;
                    let gap = (GAP as f32 * scale).round() as i32;
                    SetBkMode(dc, TRANSPARENT);
                    let (title_font, body_font) = fonts(scale);
                    let mut top = pad;
                    if !state.title.is_empty() {
                        let old = SelectObject(dc, title_font.into());
                        SetTextColor(dc, COLORREF(0x00ff_ffff));
                        let mut area = RECT {
                            left: pad,
                            top,
                            right: client.right - pad,
                            bottom: client.bottom - pad,
                        };
                        let mut text = wide(&state.title);
                        DrawTextW(
                            dc,
                            &mut text,
                            &mut area,
                            DT_TOP | DT_LEFT | DT_SINGLELINE | DT_END_ELLIPSIS | DT_NOPREFIX,
                        );
                        top = area.bottom + if state.body.is_empty() { 0 } else { gap };
                        SelectObject(dc, old);
                    }
                    if !state.body.is_empty() {
                        let old = SelectObject(dc, body_font.into());
                        SetTextColor(dc, COLORREF(0x00e0_e0e0));
                        let mut area = RECT {
                            left: pad,
                            top,
                            right: client.right - pad,
                            bottom: client.bottom - pad,
                        };
                        let mut text = wide(&state.body);
                        DrawTextW(
                            dc,
                            &mut text,
                            &mut area,
                            DT_TOP | DT_LEFT | DT_WORDBREAK | DT_NOPREFIX,
                        );
                        SelectObject(dc, old);
                    }
                    let _ = DeleteObject(title_font.into());
                    let _ = DeleteObject(body_font.into());
                }
            }
            let _ = unsafe { EndPaint(hwnd, &paint) };
            LRESULT(0)
        }
        WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
        WM_LBUTTONUP => {
            if let Some(state) = state() {
                state.clicked.set(true);
            }
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, message, wparam, lparam) },
    }
}

fn run(title: String, body: String, duration: Duration, click: Option<Click>) {
    let state = Box::new(State {
        title,
        body,
        clicked: Cell::new(false),
        click,
    });
    let scale = unsafe { GetDpiForSystem() }.max(96) as f32 / 96.;
    let hwnd = unsafe {
        CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_LAYERED,
            CLASS,
            w!("GoodGood"),
            WS_POPUP,
            0,
            0,
            1,
            1,
            None,
            None,
            Some(instance()),
            None,
        )
    };
    let Ok(hwnd) = hwnd else { return };
    let ptr = (&*state) as *const State as isize;
    unsafe {
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, ptr);
        let _ = SetLayeredWindowAttributes(hwnd, COLORREF(0), 245, LWA_ALPHA);
    }
    let work = work_area(hwnd);
    let max_width = ((MAX_WIDTH as f32 * scale).round() as i32)
        .min((work[2] - work[0]) - (MARGIN as f32 * scale).round() as i32 * 2)
        .max(160);
    let (width, height) = measure(hwnd, &state.title, &state.body, scale, max_width);
    let rect = placement(work, width, height, scale);
    unsafe {
        let _ = SetWindowPos(
            hwnd,
            Some(HWND_TOPMOST),
            rect[0],
            rect[1],
            rect[2] - rect[0],
            rect[3] - rect[1],
            SWP_NOACTIVATE | SWP_SHOWWINDOW,
        );
        let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        let _ = InvalidateRect(Some(hwnd), None, true);
    }
    let deadline =
        Instant::now() + duration.clamp(Duration::from_millis(500), Duration::from_secs(60));
    while !state.clicked.get() && Instant::now() < deadline {
        let mut message = MSG::default();
        while unsafe { PeekMessageW(&mut message, None, 0, 0, PM_REMOVE) }.as_bool() {
            let _ = unsafe { TranslateMessage(&message) };
            unsafe { DispatchMessageW(&message) };
        }
        if state.clicked.get() || Instant::now() >= deadline {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    unsafe {
        let _ = DestroyWindow(hwnd);
    }
    if state.clicked.get()
        && let Some(click) = &state.click
    {
        click();
    }
}

/// Shows the panel on a background thread. Returns false when the thread
/// could not be started, so the caller can fall back to a tray balloon.
pub fn show(title: String, body: String, duration: Duration, click: Option<Click>) -> bool {
    register_class();
    std::thread::Builder::new()
        .name("goodgood-notification".into())
        .spawn(move || run(title, body, duration, click))
        .is_ok()
}

#[cfg(test)]
mod tests {
    use super::placement;

    #[test]
    fn the_panel_sits_in_the_bottom_right_of_the_work_area() {
        let work = [0, 0, 1920, 1040];
        let rect = placement(work, 380, 80, 1.);
        assert_eq!(
            rect,
            [1920 - 380 - 16, 1040 - 80 - 16, 1920 - 16, 1040 - 16]
        );
        // A narrow work area clamps the width and keeps the margin.
        let narrow = [0, 0, 320, 600];
        let rect = placement(narrow, 380, 80, 1.);
        assert_eq!(rect[0], 16);
        assert_eq!(rect[2], 320 - 16);
        // Scaling grows the margin and size together.
        let rect = placement([0, 0, 1920, 1040], 380, 80, 1.5);
        assert_eq!(rect[2] - rect[0], 570);
        assert_eq!(rect[3] - rect[1], 120);
    }
}
