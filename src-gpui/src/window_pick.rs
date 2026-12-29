//! The window aimer: a border over the window under the pointer until the
//! user clicks a window, presses Esc or clicks the right button. A transparent
//! full-screen window catches the pointer so the chosen window is not clicked
//! or activated while aiming.

use std::sync::Once;
use std::time::{Duration, Instant};

use goodgood_core::window_pick::{self, WindowInfo};
use serde::Serialize;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{PCWSTR, w};

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PickResult {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub target: Option<WindowInfo>,
    pub cancelled: bool,
    pub empty: bool,
}

/// Transparent colour of the border window's interior (never drawn).
const KEY_COLOR: u32 = 0x00FF_00FF;
/// Accent blue of the target outline.
const FRAME_COLOR: u32 = 0x00D7_7800;
const CATCHER_CLASS: PCWSTR = w!("GoodGoodWindowAimCatcher");
const BORDER_CLASS: PCWSTR = w!("GoodGoodWindowAimBorder");
const TIMEOUT: Duration = Duration::from_secs(120);

fn instance() -> HINSTANCE {
    unsafe { GetModuleHandleW(None) }
        .map(|module| module.into())
        .unwrap_or_default()
}

static REGISTER: Once = Once::new();

fn register_classes() {
    REGISTER.call_once(|| {
        for (class, procedure) in [
            (
                CATCHER_CLASS,
                Some(catcher_proc as unsafe extern "system" fn(_, _, _, _) -> _),
            ),
            (
                BORDER_CLASS,
                Some(border_proc as unsafe extern "system" fn(_, _, _, _) -> _),
            ),
        ] {
            unsafe {
                let _ = RegisterClassW(&WNDCLASSW {
                    lpfnWndProc: procedure,
                    hInstance: instance(),
                    lpszClassName: class,
                    hCursor: LoadCursorW(None, IDC_CROSS).unwrap_or_default(),
                    ..Default::default()
                });
            }
        }
    });
}

/// Picks one window under the pointer, or reports that the user cancelled or
/// clicked where there was no window. Runs on a worker thread of the command
/// that started it; the border and pointer catcher live only while it runs.
pub fn pick() -> PickResult {
    register_classes();
    let Some(catcher) = create_catcher() else {
        return PickResult {
            target: None,
            cancelled: true,
            empty: false,
        };
    };
    let border = create_border();
    let mut last_rect: Option<[i32; 4]> = None;
    let mut armed = false;
    let started = Instant::now();
    let result = loop {
        pump();
        if started.elapsed() > TIMEOUT {
            break PickResult {
                target: None,
                cancelled: true,
                empty: false,
            };
        }
        let down =
            |key: VIRTUAL_KEY| unsafe { (GetAsyncKeyState(key.0 as i32) as u16 & 0x8000) != 0 };
        if down(VK_ESCAPE) || down(VK_RBUTTON) {
            break PickResult {
                target: None,
                cancelled: true,
                empty: false,
            };
        }
        let left = down(VK_LBUTTON);
        if !left {
            armed = true;
        }
        let mut point = POINT::default();
        if unsafe { GetCursorPos(&mut point) }.is_err() {
            std::thread::sleep(Duration::from_millis(16));
            continue;
        }
        let target = window_pick::target_at(point.x, point.y, std::process::id());
        if let Some(border) = border {
            match &target {
                Some(info) => {
                    if last_rect != Some(info.rect) {
                        last_rect = Some(info.rect);
                        show_border(border, info.rect);
                    }
                }
                None if last_rect.take().is_some() => unsafe {
                    let _ = ShowWindow(border, SW_HIDE);
                },
                None => {}
            }
        }
        if armed && left {
            break match target {
                Some(target) => PickResult {
                    target: Some(target),
                    cancelled: false,
                    empty: false,
                },
                None => PickResult {
                    target: None,
                    cancelled: false,
                    empty: true,
                },
            };
        }
        std::thread::sleep(Duration::from_millis(16));
    };
    if let Some(border) = border {
        unsafe {
            let _ = DestroyWindow(border);
        }
    }
    unsafe {
        let _ = DestroyWindow(catcher);
    }
    result
}

fn pump() {
    unsafe {
        let mut message = MSG::default();
        while PeekMessageW(&mut message, None, 0, 0, PM_REMOVE).as_bool() {
            let _ = TranslateMessage(&message);
            DispatchMessageW(&message);
        }
    }
}

unsafe extern "system" fn catcher_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if message == WM_PAINT {
        let mut paint = PAINTSTRUCT::default();
        let hdc = unsafe { BeginPaint(hwnd, &mut paint) };
        let mut client = RECT::default();
        unsafe {
            let _ = GetClientRect(hwnd, &mut client);
            let brush = CreateSolidBrush(COLORREF(0));
            FillRect(hdc, &client, brush);
            let _ = DeleteObject(brush.into());
            let _ = EndPaint(hwnd, &paint);
        }
        LRESULT(0)
    } else if message == WM_MOUSEACTIVATE {
        LRESULT(MA_NOACTIVATE as isize)
    } else {
        unsafe { DefWindowProcW(hwnd, message, wparam, lparam) }
    }
}

unsafe extern "system" fn border_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if message == WM_PAINT {
        let mut paint = PAINTSTRUCT::default();
        let hdc = unsafe { BeginPaint(hwnd, &mut paint) };
        let mut client = RECT::default();
        unsafe {
            let _ = GetClientRect(hwnd, &mut client);
            let background = CreateSolidBrush(COLORREF(KEY_COLOR));
            FillRect(hdc, &client, background);
            let _ = DeleteObject(background.into());
            let width = client.right - client.left;
            let height = client.bottom - client.top;
            let thickness = 3.min(width / 2).min(height / 2);
            if thickness > 0 {
                let frame = CreateSolidBrush(COLORREF(FRAME_COLOR));
                let bars = [
                    RECT {
                        left: client.left,
                        top: client.top,
                        right: client.right,
                        bottom: client.top + thickness,
                    },
                    RECT {
                        left: client.left,
                        top: client.bottom - thickness,
                        right: client.right,
                        bottom: client.bottom,
                    },
                    RECT {
                        left: client.left,
                        top: client.top,
                        right: client.left + thickness,
                        bottom: client.bottom,
                    },
                    RECT {
                        left: client.right - thickness,
                        top: client.top,
                        right: client.right,
                        bottom: client.bottom,
                    },
                ];
                for bar in bars {
                    FillRect(hdc, &bar, frame);
                }
                let _ = DeleteObject(frame.into());
            }
            let _ = EndPaint(hwnd, &paint);
        }
        LRESULT(0)
    } else if message == WM_MOUSEACTIVATE {
        LRESULT(MA_NOACTIVATE as isize)
    } else {
        unsafe { DefWindowProcW(hwnd, message, wparam, lparam) }
    }
}

fn create_catcher() -> Option<HWND> {
    let (x, y, width, height) = unsafe {
        (
            GetSystemMetrics(SM_XVIRTUALSCREEN),
            GetSystemMetrics(SM_YVIRTUALSCREEN),
            GetSystemMetrics(SM_CXVIRTUALSCREEN).max(1),
            GetSystemMetrics(SM_CYVIRTUALSCREEN).max(1),
        )
    };
    let window = unsafe {
        CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_LAYERED,
            CATCHER_CLASS,
            w!("GoodGood window aimer"),
            WS_POPUP,
            x,
            y,
            width,
            height,
            None,
            None,
            Some(instance()),
            None,
        )
    }
    .ok()?;
    unsafe {
        let _ = SetLayeredWindowAttributes(window, COLORREF(0), 1, LWA_ALPHA);
        let _ = SetWindowPos(
            window,
            Some(HWND_TOPMOST),
            x,
            y,
            width,
            height,
            SWP_NOACTIVATE | SWP_SHOWWINDOW,
        );
    }
    Some(window)
}

fn create_border() -> Option<HWND> {
    let window = unsafe {
        CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_LAYERED | WS_EX_TRANSPARENT,
            BORDER_CLASS,
            w!("GoodGood window aim border"),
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
    }
    .ok()?;
    unsafe {
        let _ = SetLayeredWindowAttributes(window, COLORREF(KEY_COLOR), 255, LWA_COLORKEY);
    }
    Some(window)
}

fn show_border(border: HWND, rect: [i32; 4]) {
    let width = (rect[2] - rect[0]).max(1);
    let height = (rect[3] - rect[1]).max(1);
    unsafe {
        let _ = SetWindowPos(
            border,
            Some(HWND_TOPMOST),
            rect[0],
            rect[1],
            width,
            height,
            SWP_NOACTIVATE | SWP_SHOWWINDOW,
        );
        let _ = UpdateWindow(border);
    }
}
