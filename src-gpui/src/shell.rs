//! Native window lifecycle, backdrop, tray, the taskbar monitor and
//! visibility-driven sampling.
pub(crate) mod desk;
mod taskbar;
mod taskbar_draw;
mod tray;
mod tray_anchor;
mod tray_icon;
mod tray_identity;
use crate::{
    native_runtime::{Host, NativeWindow},
    sampler::{Control, WindowState},
    settings::{Metric, Settings, SettingsStore, TaskbarMonitor, Theme, TrayIcon, TrayMenu},
};
use goodgood_core::thresholds::UsageResource;
use goodgood_core::tr;
use std::sync::{
    Arc, Mutex, OnceLock,
    atomic::{AtomicBool, AtomicIsize, AtomicU8, Ordering},
};
use std::time::Instant;
pub(crate) use taskbar_draw::{Cell as TaskbarCell, Group as TaskbarGroup, Tone as TaskbarTone};
pub(crate) use tray_anchor::Anchor;
use windows::{
    Win32::{
        Foundation::*,
        Graphics::{Dwm::*, Gdi::*},
        System::LibraryLoader::GetModuleHandleW,
        UI::{Shell::*, WindowsAndMessaging::*},
    },
    core::{GUID, PCWSTR, w},
};
static HOST: OnceLock<Host> = OnceLock::new();
static VIEW: AtomicU8 = AtomicU8::new(WindowState::Hidden as u8);
static HAS_SHOWN: AtomicBool = AtomicBool::new(false);
static AWAY: Mutex<Option<(bool, Option<Instant>)>> = Mutex::new(None);
/// The last update status and the version the user skipped.
static UPDATE: Mutex<UpdateNotice> = Mutex::new(UpdateNotice::empty());
/// The tray tooltip without the update hint, so a status change can redraw it.
static TRAY_BASE_TITLE: Mutex<Option<String>> = Mutex::new(None);
/// A process action proposal waits for the user while the window is away.
static PROPOSAL_ACTIVE: AtomicBool = AtomicBool::new(false);

/// The update dot's state, kept apart from the AI proposal dot so clearing
/// either one leaves the other in place.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct TrayBadges {
    update: bool,
    proposal: bool,
}

impl TrayBadges {
    fn visible(self) -> bool {
        self.update || self.proposal
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct UpdateNotice {
    state: String,
    version: Option<String>,
    dismissed: String,
}

impl UpdateNotice {
    const fn empty() -> Self {
        Self {
            state: String::new(),
            version: None,
            dismissed: String::new(),
        }
    }

    fn set_status(&mut self, state: &str, version: Option<&str>) {
        self.state = state.to_owned();
        self.version = version.map(str::to_owned);
    }

    fn set_dismissed(&mut self, dismissed: &str) {
        self.dismissed = dismissed.to_owned();
    }

    fn pending_version(&self) -> Option<&str> {
        crate::updater::update_pending(&self.state)
            .then_some(self.version.as_deref())
            .flatten()
            .filter(|version| !version.is_empty())
    }

    fn dot(&self) -> bool {
        crate::updater::update_dot(&self.state, self.version.as_deref(), &self.dismissed)
    }
}
/// Where an alert balloon click should navigate, when the latest balloon was
/// an alert rather than a proposal.
static ALERT_NOTICE: Mutex<Option<serde_json::Value>> = Mutex::new(None);
static TRAY: Mutex<Option<Arc<tray::Worker>>> = Mutex::new(None);
/// The taskbar monitor, while it is turned on.
static TASKBAR: Mutex<Option<taskbar::Monitor>> = Mutex::new(None);
/// The tray icon's identity, for finding it on screen.
static TRAY_ID: OnceLock<GUID> = OnceLock::new();
/// The shell took `NOTIFYICON_VERSION_4`: callbacks carry the event in the
/// low word and the anchor point in `wParam`, and a right click arrives as
/// `WM_CONTEXTMENU`.
static VERSION_4: AtomicBool = AtomicBool::new(false);
/// When the keyboard last selected the icon; the shell can report one
/// press twice.
static KEY_SELECT: Mutex<Option<Instant>> = Mutex::new(None);
const TRAY_MESSAGE: u32 = WM_APP + 82;
const BADGE_COLOR: [u8; 4] = [0x38, 0xBD, 0xF8, 0xFF];

/// Fault injection stays inside an explicitly isolated test instance.
pub(crate) fn test_tray_delay() -> Option<std::time::Duration> {
    static DELAY: OnceLock<Option<std::time::Duration>> = OnceLock::new();
    *DELAY.get_or_init(|| {
        let args: Vec<_> = std::env::args().collect();
        if !args.iter().any(|arg| arg == "--test")
            || !args.windows(2).any(|pair| {
                pair[0] == "--identifier" && pair[1].starts_with("dev.goodgood.taskmanager.test.")
            })
        {
            return None;
        }
        let millis = std::env::var("GOODGOOD_TEST_TRAY_DELAY_MS")
            .ok()?
            .parse::<u64>()
            .ok()?;
        (1..=10_000)
            .contains(&millis)
            .then(|| std::time::Duration::from_millis(millis))
    })
}

fn notify_icon(message: NOTIFY_ICON_MESSAGE, data: &NOTIFYICONDATAW) -> bool {
    if let Some(delay) = test_tray_delay() {
        std::thread::sleep(delay);
        return true;
    }
    unsafe { Shell_NotifyIconW(message, data).as_bool() }
}

pub fn draw_badge(rgba: &mut [u8], size: u32, color: [u8; 4]) {
    if size < 12 || rgba.len() < (size * size * 4) as usize {
        return;
    }
    let s = size as f32;
    let cx = s * 0.76;
    let cy = s * 0.76;
    let r_inner = (s * 0.19).max(2.0);
    let r_outer = r_inner + (s * 0.06).max(1.0);
    for y in 0..size {
        for x in 0..size {
            let dx = x as f32 + 0.5 - cx;
            let dy = y as f32 + 0.5 - cy;
            let dist = (dx * dx + dy * dy).sqrt();
            if dist > r_outer + 0.5 {
                continue;
            }
            let outer_cov = (r_outer + 0.5 - dist).clamp(0.0, 1.0);
            let inner_cov = (r_inner + 0.5 - dist).clamp(0.0, 1.0);
            let ring_cov = (outer_cov - inner_cov).clamp(0.0, 1.0);
            let src_r = (color[0] as f32 * inner_cov + 15.0 * ring_cov) / outer_cov.max(1e-5);
            let src_g = (color[1] as f32 * inner_cov + 23.0 * ring_cov) / outer_cov.max(1e-5);
            let src_b = (color[2] as f32 * inner_cov + 42.0 * ring_cov) / outer_cov.max(1e-5);
            let src_a = (color[3] as f32 / 255.0) * outer_cov;
            let idx = ((y * size + x) * 4) as usize;
            let dst_a = rgba[idx + 3] as f32 / 255.0;
            let out_a = src_a + dst_a * (1.0 - src_a);
            if out_a > 0.0 {
                rgba[idx] = ((src_r * src_a + rgba[idx] as f32 * dst_a * (1.0 - src_a)) / out_a)
                    .round() as u8;
                rgba[idx + 1] = ((src_g * src_a + rgba[idx + 1] as f32 * dst_a * (1.0 - src_a))
                    / out_a)
                    .round() as u8;
                rgba[idx + 2] = ((src_b * src_a + rgba[idx + 2] as f32 * dst_a * (1.0 - src_a))
                    / out_a)
                    .round() as u8;
                rgba[idx + 3] = (out_a * 255.0).round() as u8;
            }
        }
    }
}

unsafe fn base_tray_icon() -> windows::core::Result<HICON> {
    unsafe {
        LoadIconW(Some(GetModuleHandleW(None)?.into()), PCWSTR(1usize as _))
            .or_else(|_| LoadIconW(None, IDI_APPLICATION))
    }
}

unsafe fn create_badged_icon(base: HICON) -> Option<HICON> {
    unsafe {
        let size = GetSystemMetrics(SM_CXSMICON).max(16) as u32;
        let dc = CreateCompatibleDC(None);
        if dc.is_invalid() {
            return None;
        }
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: size as i32,
                biHeight: -(size as i32),
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits = std::ptr::null_mut();
        let Ok(color_bmp) = CreateDIBSection(Some(dc), &info, DIB_RGB_COLORS, &mut bits, None, 0)
        else {
            let _ = DeleteDC(dc);
            return None;
        };
        if bits.is_null() {
            let _ = DeleteObject(color_bmp.into());
            let _ = DeleteDC(dc);
            return None;
        }
        let old = SelectObject(dc, color_bmp.into());
        let _ = DrawIconEx(dc, 0, 0, base, size as i32, size as i32, 0, None, DI_NORMAL);
        let slice = std::slice::from_raw_parts_mut(bits.cast::<u8>(), (size * size * 4) as usize);
        for px in slice.as_chunks_mut::<4>().0 {
            px.swap(0, 2);
        }
        draw_badge(slice, size, BADGE_COLOR);
        for px in slice.as_chunks_mut::<4>().0 {
            px.swap(0, 2);
        }
        let _ = SelectObject(dc, old);
        let _ = DeleteDC(dc);
        let mask_bmp = CreateBitmap(size as i32, size as i32, 1, 1, None);
        let icon_info = ICONINFO {
            fIcon: windows::core::BOOL(1),
            xHotspot: 0,
            yHotspot: 0,
            hbmMask: mask_bmp,
            hbmColor: color_bmp,
        };
        let icon = CreateIconIndirect(&icon_info).ok();
        let _ = DeleteObject(mask_bmp.into());
        let _ = DeleteObject(color_bmp.into());
        icon
    }
}
/// An icon from straight RGBA pixels, `size` square.
fn icon_from_rgba(rgba: &[u8], size: u32) -> Option<HICON> {
    unsafe {
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: size as i32,
                biHeight: -(size as i32),
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits = std::ptr::null_mut();
        let color = CreateDIBSection(None, &info, DIB_RGB_COLORS, &mut bits, None, 0).ok()?;
        if bits.is_null() || rgba.len() != (size * size * 4) as usize {
            let _ = DeleteObject(color.into());
            return None;
        }
        let pixels = std::slice::from_raw_parts_mut(bits.cast::<u8>(), rgba.len());
        for (to, from) in pixels
            .as_chunks_mut::<4>()
            .0
            .iter_mut()
            .zip(rgba.as_chunks::<4>().0)
        {
            *to = [from[2], from[1], from[0], from[3]];
        }
        let mask = CreateBitmap(size as i32, size as i32, 1, 1, None);
        let icon = CreateIconIndirect(&ICONINFO {
            fIcon: windows::core::BOOL(1),
            xHotspot: 0,
            yHotspot: 0,
            hbmMask: mask,
            hbmColor: color,
        })
        .ok();
        let _ = DeleteObject(mask.into());
        let _ = DeleteObject(color.into());
        icon
    }
}

/// The coverage of `text` set in bold Segoe UI of `font` pixels, centred in
/// `rect` on a `size` square: grey-scale antialiasing drawn white on black,
/// one byte per pixel.
fn text_coverage(text: &str, size: u32, rect: tray_icon::Rect, font: f32) -> Option<Vec<u8>> {
    unsafe {
        let dc = CreateCompatibleDC(None);
        if dc.is_invalid() {
            return None;
        }
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: size as i32,
                biHeight: -(size as i32),
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits = std::ptr::null_mut();
        let Ok(bitmap) = CreateDIBSection(Some(dc), &info, DIB_RGB_COLORS, &mut bits, None, 0)
        else {
            let _ = DeleteDC(dc);
            return None;
        };
        let face = wide("Segoe UI");
        let mut name = [0u16; 32];
        name[..face.len()].copy_from_slice(&face);
        let font = CreateFontIndirectW(&LOGFONTW {
            lfHeight: -(font.round() as i32).max(1),
            lfWeight: FW_BOLD.0 as i32,
            lfQuality: ANTIALIASED_QUALITY,
            lfFaceName: name,
            ..Default::default()
        });
        let old_bitmap = SelectObject(dc, bitmap.into());
        let old_font = SelectObject(dc, font.into());
        SetBkMode(dc, TRANSPARENT);
        SetTextColor(dc, COLORREF(0x00ff_ffff));
        let mut area = RECT {
            left: rect[0].round() as i32,
            top: rect[1].round() as i32,
            right: rect[2].round() as i32,
            bottom: rect[3].round() as i32,
        };
        let mut text: Vec<u16> = text.encode_utf16().collect();
        DrawTextW(
            dc,
            &mut text,
            &mut area,
            DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
        );
        let _ = GdiFlush();
        let coverage = (!bits.is_null()).then(|| {
            std::slice::from_raw_parts(bits.cast::<u8>(), (size * size * 4) as usize)
                .as_chunks::<4>()
                .0
                .iter()
                .map(|pixel| pixel[1])
                .collect()
        });
        SelectObject(dc, old_font);
        SelectObject(dc, old_bitmap);
        let _ = DeleteObject(font.into());
        let _ = DeleteObject(bitmap.into());
        let _ = DeleteDC(dc);
        coverage
    }
}

/// Whether the taskbar is light (`SystemUsesLightTheme`; dark when unset,
/// as on Windows 10 by default).
pub(crate) fn taskbar_light() -> bool {
    use windows::Win32::System::Registry::*;
    let mut light = 0u32;
    let mut bytes = 4;
    unsafe {
        let _ = RegGetValueW(
            HKEY_CURRENT_USER,
            w!(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize"),
            w!("SystemUsesLightTheme"),
            RRF_RT_REG_DWORD,
            None,
            Some((&raw mut light).cast()),
            Some(&mut bytes),
        );
    }
    light != 0
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}
/// Opens a web address in the default browser, from a command thread. The
/// shell hands it to the browser directly: a new `explorer.exe` process
/// would start first and pass it on to the running shell, a noticeable wait
/// before the page appears.
pub fn open_url(url: &str) -> Result<(), String> {
    use windows::Win32::System::Com::{
        COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoInitializeEx, CoUninitialize,
    };
    use windows::core::HSTRING;
    // Shell extensions that handle the address may need COM on this thread.
    let com = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) };
    // The click that asked for it lets a browser already running come forward
    // with the page.
    let _ = unsafe { AllowSetForegroundWindow(ASFW_ANY) };
    let file = HSTRING::from(url);
    let mut info = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOASYNC | SEE_MASK_FLAG_NO_UI,
        lpVerb: w!("open"),
        lpFile: PCWSTR(file.as_ptr()),
        nShow: SW_SHOWNORMAL.0,
        ..Default::default()
    };
    let opened = unsafe { ShellExecuteExW(&mut info) }.map_err(|e| e.to_string());
    if com.is_ok() {
        unsafe { CoUninitialize() };
    }
    opened
}

pub fn app_title() -> String {
    goodgood_app::config::app_title()
}
pub fn animations_enabled() -> bool {
    let mut enabled = windows::core::BOOL(1);
    unsafe {
        let _ = SystemParametersInfoW(
            SPI_GETCLIENTAREAANIMATION,
            0,
            Some((&raw mut enabled).cast()),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        );
    }
    enabled.as_bool()
}
pub fn show_main(app: &Host) {
    if let Some(window) = app.get_window("main") {
        if let Ok(hwnd) = window.hwnd() {
            crate::window_state::prepare_show(hwnd);
            crate::window_motion::show(hwnd);
        }
        let _ = window.set_focus();
    }
    crate::hotkey::retry_failed(app);
}
pub fn hide_main(window: &NativeWindow) {
    if let Ok(hwnd) = window.hwnd() {
        crate::window_motion::hide(hwnd);
    }
    crate::hotkey::resume_if_suspended(window.app_handle());
}
/// The hotkey: hides the window when it is the one in use, or else shows
/// it in front.
pub fn toggle_main(app: &Host) {
    toggle(app, false);
}
/// A click on the tray icon or the taskbar monitor: hides the window when
/// it can be seen (no other window covers it) or is the one in use, and
/// shows it in front when covered, minimized, hidden or on another virtual
/// desktop. Which window is the foreground one says little here: a click
/// on the taskbar makes the taskbar the foreground window, and one on the
/// monitor, a child window that does not take activation, may leave none.
pub fn toggle_main_by_click(app: &Host) {
    toggle(app, true);
}
fn toggle(app: &Host, click: bool) {
    let Some(window) = app.get_window("main") else {
        return;
    };
    let shown = window.is_visible().unwrap_or(false)
        && !window.is_minimized().unwrap_or(false)
        && window
            .hwnd()
            .is_ok_and(|hwnd| !crate::activation::cloaked(hwnd));
    let seen = || {
        click
            && window
                .hwnd()
                .is_ok_and(|hwnd| !crate::activation::covered(hwnd))
    };
    if shown && !crate::window_motion::is_leaving() && (was_active(&window) || seen()) {
        hide_main(&window);
    } else {
        show_main(app);
    }
}
/// The last window to take the foreground that is not the taskbar's: the
/// application the user was in before clicking the taskbar.
static ACTIVE_APP: AtomicIsize = AtomicIsize::new(0);

/// Whether the main window is the active one, or was until the click that
/// asks for it: a click on the tray icon or the taskbar monitor makes the
/// taskbar the foreground window first.
fn was_active(window: &NativeWindow) -> bool {
    let Ok(main) = window.hwnd() else {
        return false;
    };
    let foreground = unsafe { GetForegroundWindow() };
    active_before(
        main.0 as isize,
        foreground.0 as isize,
        // None while activation moves: the last window before stands.
        foreground.is_invalid() || is_taskbar(foreground),
        ACTIVE_APP.load(Ordering::Relaxed),
    )
}

/// Whether `main` was active: it is the foreground window, or the taskbar
/// is and `main` was the last other window before it.
fn active_before(main: isize, foreground: isize, taskbar: bool, last_app: isize) -> bool {
    foreground == main || (taskbar && last_app == main)
}

/// Whether `window` belongs to a taskbar: one of the shell's taskbars or
/// its hidden icons flyout (its class differs between Windows versions).
fn is_taskbar(window: HWND) -> bool {
    let root = unsafe { GetAncestor(window, GA_ROOT) };
    let root = if root.is_invalid() { window } else { root };
    let mut class = [0u16; 64];
    let length = unsafe { GetClassNameW(root, &mut class) } as usize;
    matches!(
        String::from_utf16_lossy(&class[..length]).as_str(),
        "Shell_TrayWnd"
            | "Shell_SecondaryTrayWnd"
            | "TopLevelWindowForOverflowXamlIsland"
            | "NotifyIconOverflowWindow"
    )
}

/// Follows the foreground window for `was_active`, from now on.
fn watch_active_app() {
    use windows::Win32::UI::Accessibility::SetWinEventHook;
    static WATCHING: AtomicBool = AtomicBool::new(false);
    if WATCHING.swap(true, Ordering::Relaxed) {
        return;
    }
    let foreground = unsafe { GetForegroundWindow() };
    if !is_taskbar(foreground) {
        ACTIVE_APP.store(foreground.0 as isize, Ordering::Relaxed);
    }
    unsafe {
        SetWinEventHook(
            EVENT_SYSTEM_FOREGROUND,
            EVENT_SYSTEM_FOREGROUND,
            None,
            Some(active_app_changed),
            0,
            0,
            WINEVENT_OUTOFCONTEXT,
        );
    }
}

unsafe extern "system" fn active_app_changed(
    _hook: windows::Win32::UI::Accessibility::HWINEVENTHOOK,
    _event: u32,
    window: HWND,
    _object: i32,
    _child: i32,
    _thread: u32,
    _time: u32,
) {
    if !window.is_invalid() && !is_taskbar(window) {
        let root = unsafe { GetAncestor(window, GA_ROOT) };
        let root = if root.is_invalid() { window } else { root };
        ACTIVE_APP.store(root.0 as isize, Ordering::Relaxed);
    }
}

pub fn window_state(hwnd: HWND) -> WindowState {
    unsafe {
        if !IsWindowVisible(hwnd).as_bool() {
            WindowState::Hidden
        } else if IsIconic(hwnd).as_bool() {
            WindowState::Minimized
        } else {
            WindowState::Shown
        }
    }
}
pub fn started_hidden(shown_when_ready: bool) {
    *AWAY.lock().unwrap() = Some((true, (!shown_when_ready).then(Instant::now)));
}
pub fn resync_visibility(hwnd: HWND) {
    let next = window_state(hwnd);
    let before = VIEW.swap(next as u8, Ordering::Relaxed);
    if before == next as u8 {
        return;
    }
    if next == WindowState::Shown {
        let first_show = !HAS_SHOWN.swap(true, Ordering::Relaxed);
        if let Some(app) = HOST.get() {
            let away = AWAY.lock().unwrap().take();
            app.state::<crate::AppState>()
                .sampler
                .send(Control::Refresh);
            let _ = app.emit(
                "goodgood-restored",
                serde_json::json!({
                    "from": if away.is_some_and(|a| a.0) { "tray" } else { "minimized" },
                    "awayMs": away.and_then(|a| a.1).map_or(0, |i| i.elapsed().as_millis() as u64),
                    "firstShow": first_show,
                }),
            );
        }
    } else {
        *AWAY.lock().unwrap() = Some((next == WindowState::Hidden, Some(Instant::now())));
        // In the tray, the tray's flyouts are the window: have theirs ready.
        if next == WindowState::Hidden {
            warm_flyouts(false);
        }
    }
}
/// When the interface was last asked to make the flyout window ahead of use.
static WARMED: Mutex<Option<Instant>> = Mutex::new(None);
/// Asks the interface to make the tray's flyout window ahead of use: `soon`
/// when one may be asked for in a moment (the pointer reached the icon),
/// otherwise once it is idle. A pointer moving over the icon asks at most
/// once a second; the interface ignores the request once the window exists.
fn warm_flyouts(soon: bool) {
    if soon {
        let mut warmed = WARMED.lock().unwrap();
        if warmed.is_some_and(|at| at.elapsed() < std::time::Duration::from_secs(1)) {
            return;
        }
        *warmed = Some(Instant::now());
    }
    if let Some(app) = HOST.get() {
        let _ = app.emit("goodgood-tray-warm", serde_json::json!({ "soon": soon }));
    }
}
pub fn follow_visibility(window: &NativeWindow) {
    let Ok(hwnd) = window.hwnd() else {
        return;
    };
    let _ = HOST.set(window.app_handle().clone());
    watch_active_app();
    unsafe {
        let _ = SetWindowSubclass(hwnd, Some(procedure), 0x415247, 0);
    }
    let state = window_state(hwnd);
    VIEW.store(state as u8, Ordering::Relaxed);
    HAS_SHOWN.store(state == WindowState::Shown, Ordering::Relaxed);
}

/// Sets the main window's taskbar icon (resource 2, `taskbar.ico`) in place of
/// the application icon its window class carries. `WM_SETICON` neither activates
/// the window nor changes its order, and the icons belong to the window they are
/// set on, so a window made again gets them from its own attachment.
pub fn apply_window_icons(hwnd: HWND) {
    use windows::Win32::UI::HiDpi::{GetDpiForWindow, GetSystemMetricsForDpi};
    unsafe {
        let Ok(module) = GetModuleHandleW(None) else {
            return;
        };
        let dpi = GetDpiForWindow(hwnd).max(96);
        for (kind, metric) in [(ICON_BIG, SM_CXICON), (ICON_SMALL, SM_CXSMICON)] {
            let size = GetSystemMetricsForDpi(metric, dpi);
            // LR_SHARED keeps the icon in the system cache, so nothing destroys it here.
            let Ok(icon) = LoadImageW(
                Some(module.into()),
                PCWSTR(2usize as _),
                IMAGE_ICON,
                size,
                size,
                LR_SHARED,
            ) else {
                continue;
            };
            SendMessageW(
                hwnd,
                WM_SETICON,
                Some(WPARAM(kind as usize)),
                Some(LPARAM(icon.0 as isize)),
            );
        }
    }
}

/// Tells Explorer this executable's icons were replaced. Pinned taskbar
/// shortcuts keep their own copy: after an update they stay on the previous
/// icon until the shortcut is touched and the shell is notified. Runs once,
/// off the interface thread.
pub fn refresh_pinned_icons_once() {
    static STARTED: AtomicBool = AtomicBool::new(false);
    if STARTED.swap(true, Ordering::Relaxed) {
        return;
    }
    let _ = std::thread::Builder::new()
        .name("icon-refresh".into())
        .spawn(refresh_pinned_icons);
}

fn refresh_pinned_icons() {
    let Ok(exe) = std::env::current_exe() else {
        return;
    };
    let Some(app_data) = std::env::var_os("APPDATA") else {
        return;
    };
    let pinned = std::path::PathBuf::from(app_data)
        .join(r"Microsoft\Internet Explorer\Quick Launch\User Pinned\TaskBar");
    refresh_pinned_shortcuts(&exe, &pinned);
}

/// Rewrites the pinned shortcuts that point to `exe` and are older than it,
/// setting their icon to `exe` and telling Explorer it changed. Other
/// shortcuts are left alone. Returns how many were rewritten.
fn refresh_pinned_shortcuts(exe: &std::path::Path, pinned: &std::path::Path) -> usize {
    use windows::Win32::System::Com::{
        CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoCreateInstance,
        CoInitializeEx, CoUninitialize, IPersistFile, STGM_READWRITE,
    };
    use windows::core::Interface as _;
    let Ok(exe) = exe.canonicalize() else {
        return 0;
    };
    let Ok(changed) = std::fs::metadata(&exe).and_then(|m| m.modified()) else {
        return 0;
    };
    let Ok(entries) = std::fs::read_dir(pinned) else {
        return 0;
    };
    let com = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) };
    let mut count = 0;
    let instance: Option<IShellLinkW> =
        unsafe { CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).ok() };
    let file: Option<IPersistFile> = instance.as_ref().and_then(|link| link.cast().ok());
    if let (Some(link), Some(file)) = (instance.as_ref(), file.as_ref()) {
        let exe_w = wide(&exe.to_string_lossy());
        let exe_key = exe.to_string_lossy().to_lowercase();
        for entry in entries.flatten() {
            let path = entry.path();
            if !path
                .extension()
                .is_some_and(|extension| extension.eq_ignore_ascii_case("lnk"))
            {
                continue;
            }
            let Ok(older) = std::fs::metadata(&path).and_then(|m| m.modified()) else {
                continue;
            };
            if older >= changed {
                continue;
            }
            let path_w = wide(&path.to_string_lossy());
            if unsafe { file.Load(PCWSTR(path_w.as_ptr()), STGM_READWRITE) }.is_err() {
                continue;
            }
            let mut target = vec![0u16; 32768];
            if unsafe { link.GetPath(&mut target, std::ptr::null_mut(), 0) }.is_err() {
                continue;
            }
            let end = target.iter().position(|c| *c == 0).unwrap_or(target.len());
            let target = String::from_utf16_lossy(&target[..end]);
            let same = std::path::Path::new(&target)
                .canonicalize()
                .map_or_else(|_| target.to_lowercase() == exe_key, |found| found == exe);
            if !same {
                continue;
            }
            if unsafe { link.SetIconLocation(PCWSTR(exe_w.as_ptr()), 0) }.is_err() {
                continue;
            }
            if unsafe { file.Save(PCWSTR(path_w.as_ptr()), true) }.is_err() {
                continue;
            }
            unsafe {
                SHChangeNotify(
                    SHCNE_UPDATEITEM,
                    SHCNF_PATHW,
                    Some(path_w.as_ptr() as *const _),
                    None,
                );
            }
            count += 1;
        }
    }
    if com.is_ok() {
        unsafe { CoUninitialize() };
    }
    let exe_w = wide(&exe.to_string_lossy());
    unsafe {
        SHChangeNotify(
            SHCNE_UPDATEITEM,
            SHCNF_PATHW,
            Some(exe_w.as_ptr() as *const _),
            None,
        );
        if count > 0 {
            // Pinned taskbar buttons read their icon through the shell's icon
            // cache, which also listens to the broader associations notice.
            SHChangeNotify(SHCNE_ASSOCCHANGED, SHCNF_IDLIST, None, None);
        }
    }
    count
}

pub fn supports_mica() -> bool {
    static SUPPORTED: OnceLock<bool> = OnceLock::new();
    *SUPPORTED.get_or_init(detect_mica)
}

fn detect_mica() -> bool {
    // An HWND swap chain ignores alpha. Paint the theme background in that
    // mode so translucent controls and charts have the intended backdrop.
    if gpui_kit::gpui::windows_opaque_window_requested() {
        return false;
    }
    let build = os_build();
    // Only isolated development tests may substitute the backdrop's OS build.
    // Keep the composition renderer unchanged to exercise the real solid fallback.
    let test_build = if cfg!(debug_assertions) {
        let args: Vec<_> = std::env::args().collect();
        (args.iter().any(|arg| arg == "--test")
            && args.windows(2).any(|pair| {
                pair[0] == "--identifier" && pair[1].starts_with("dev.goodgood.taskmanager.test.")
            }))
        .then(|| {
            std::env::var("GOODGOOD_TEST_BACKDROP_BUILD")
                .ok()?
                .parse()
                .ok()
        })
        .flatten()
    } else {
        None
    };
    supports_system_backdrop(test_build.or(build))
}

/// The Windows build number, as the system reports it whatever the
/// compatibility settings.
fn os_build() -> Option<u32> {
    use windows::Win32::System::SystemInformation::OSVERSIONINFOW;
    #[link(name = "ntdll")]
    unsafe extern "system" {
        fn RtlGetVersion(info: *mut OSVERSIONINFOW) -> NTSTATUS;
    }
    static BUILD: OnceLock<Option<u32>> = OnceLock::new();
    *BUILD.get_or_init(|| {
        let mut info = OSVERSIONINFOW {
            dwOSVersionInfoSize: size_of::<OSVERSIONINFOW>() as u32,
            ..Default::default()
        };
        unsafe { RtlGetVersion(&mut info) }
            .is_ok()
            .then_some(info.dwBuildNumber)
    })
}

fn supports_system_backdrop(build: Option<u32>) -> bool {
    // The renderer uses DWMWA_SYSTEMBACKDROP_TYPE, introduced in Windows 11 22H2.
    // On build 22000, requesting Mica would leave the transparent surface unfilled.
    build.is_some_and(|build| build >= 22621)
}

pub fn dark(theme: Theme) -> bool {
    match theme {
        Theme::Dark => true,
        Theme::Light => false,
        Theme::System => {
            use windows::Win32::System::Registry::*;
            let mut light = 1u32;
            let mut bytes = 4;
            unsafe {
                let _ = RegGetValueW(
                    HKEY_CURRENT_USER,
                    w!(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize"),
                    w!("AppsUseLightTheme"),
                    RRF_RT_REG_DWORD,
                    None,
                    Some((&raw mut light).cast()),
                    Some(&mut bytes),
                );
            }
            light == 0
        }
    }
}
pub fn apply_theme(app: &Host, theme: Theme) {
    let dark = i32::from(dark(theme));
    if let Some(window) = app.get_window("main")
        && let Ok(hwnd) = window.hwnd()
    {
        unsafe {
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_USE_IMMERSIVE_DARK_MODE,
                (&dark as *const i32).cast(),
                4,
            );
        }
    }
    let _ = app.emit("goodgood-theme", dark != 0);
}
pub fn apply_language(app: &Host) {
    if let Some(window) = app.get_window("main") {
        let _ = window.set_title(&app_title());
    }
    set_tray_tooltip(app, &app_title());
    let _ = app.emit("goodgood-language", goodgood_core::i18n::locale().tag());
}
fn tray_tooltip_base(usage: &str) -> String {
    format!("{}\n{usage}", app_title())
}
fn update_hint_line() -> Option<String> {
    let update = UPDATE.lock().unwrap();
    let version = update.dot().then(|| update.version.clone()).flatten()?;
    Some(tr!("tray.updateHint", version = version))
}
fn with_update_hint(base: &str) -> String {
    match update_hint_line() {
        Some(hint) => format!("{base}\n{hint}"),
        None => base.to_owned(),
    }
}
fn tray_badge_active() -> bool {
    let update = UPDATE.lock().unwrap().dot();
    TrayBadges {
        update,
        proposal: PROPOSAL_ACTIVE.load(Ordering::Relaxed),
    }
    .visible()
}
fn apply_tray_badge() {
    let badge = tray_badge_active();
    let worker = TRAY.lock().unwrap().clone();
    if let Some(worker) = worker {
        worker.badge(badge);
    }
}
fn refresh_tray_title() {
    let base = TRAY_BASE_TITLE.lock().unwrap().clone();
    let Some(base) = base else {
        return;
    };
    let worker = TRAY.lock().unwrap().clone();
    if let Some(worker) = worker {
        worker.title(&with_update_hint(&base));
    }
}
pub(crate) fn tray_update_dot() -> bool {
    UPDATE.lock().unwrap().dot()
}
pub(crate) fn tray_badge_visible() -> bool {
    tray_badge_active()
}
pub(crate) fn tray_tooltip_snapshot() -> String {
    let base = TRAY_BASE_TITLE
        .lock()
        .unwrap()
        .clone()
        .unwrap_or_else(app_title);
    with_update_hint(&base)
}
pub fn build_tray(app: &Host) -> anyhow::Result<()> {
    if app.exit_code().is_some() {
        return Ok(());
    }
    let Some(window) = app.get_window("main") else {
        return Ok(());
    };
    let hwnd = window.hwnd()?.0 as isize;
    let mut slot = TRAY.lock().unwrap();
    if let Some(worker) = slot.as_ref() {
        worker.recreate();
        return Ok(());
    }
    let guid = tray_identity::guid(&app.config().identifier, &std::env::current_exe()?);
    let _ = TRAY_ID.set(guid);
    let mut native = NativeTray {
        hwnd,
        guid,
        badge: None,
        generation: None,
        live: None,
        notice: 0,
    };
    let settings = app.state::<SettingsStore>().get();
    *TRAY_BASE_TITLE.lock().unwrap() = Some(app_title());
    let initial = tray::Update {
        title: with_update_hint(&app_title()),
        look: settings.tray_icon,
        tip: !settings.tray_card,
        light: taskbar_light(),
        ..Default::default()
    };
    let worker =
        tray::Worker::spawn(initial, move |update| native.write(update)).inspect_err(|error| {
            goodgood_core::diagnostics::warn(
                "tray worker creation",
                goodgood_core::diagnostics::io(error),
            )
        })?;
    worker.badge(tray_badge_active());
    *slot = Some(Arc::new(worker));
    drop(slot);
    // Started in the tray: have the flyout window ready.
    if !window.is_visible().unwrap_or(true) {
        warm_flyouts(false);
    }
    Ok(())
}
pub fn shutdown(_app: &Host) {
    if let Some(monitor) = TASKBAR.lock().unwrap().take() {
        monitor.close(std::time::Duration::from_millis(200));
    }
    if let Some(worker) = TRAY.lock().unwrap().take() {
        worker.shutdown(std::time::Duration::from_millis(100));
    }
}

/// Applies a Modern Standby pause to the sampler and the shell workers.
pub(crate) fn apply_standby(paused: bool) {
    if let Some(app) = HOST.get() {
        app.state::<crate::AppState>()
            .sampler
            .send(Control::Standby(paused));
    }
    if let Some(worker) = TRAY.lock().unwrap().as_ref() {
        worker.set_standby(paused);
    }
    if let Some(monitor) = TASKBAR.lock().unwrap().as_ref() {
        monitor.power_changed();
    }
}
/// Puts the taskbar monitor on the taskbar, takes it off, or moves it, as
/// its settings say. A test instance (`--test`) puts it on a stand-in
/// taskbar of its own and never touches the shell's.
pub fn apply_taskbar_monitor(app: &Host, monitor: &TaskbarMonitor) {
    let mut running = TASKBAR.lock().unwrap();
    if !monitor.enabled {
        // Waited for outside the lock: the interface hands it readings.
        let stopping = running.take();
        drop(running);
        if let Some(stopping) = stopping {
            stopping.close(std::time::Duration::from_millis(200));
        }
        return;
    }
    if let Some(running) = running.as_ref() {
        running.configure(monitor);
        return;
    }
    let Some(main) = app.get_window("main").and_then(|window| window.hwnd().ok()) else {
        return;
    };
    let test = std::env::args().any(|arg| arg == "--test");
    match taskbar::Monitor::spawn(main, monitor, test) {
        Ok(started) => *running = Some(started),
        Err(error) => goodgood_core::diagnostics::warn(
            "taskbar monitor creation",
            goodgood_core::diagnostics::io(&error),
        ),
    }
}
/// New readings for the taskbar monitor, one group per metric it shows.
pub fn set_taskbar_readings(groups: Vec<TaskbarGroup>) {
    if let Some(monitor) = TASKBAR.lock().unwrap().as_ref() {
        monitor.readings(groups);
    }
}
/// Where the taskbar monitor's panel opens: over the monitor, as a tray
/// flyout over the tray icon; none while the monitor does not show.
pub fn taskbar_monitor_anchor() -> Option<Anchor> {
    let [left, top, right, bottom] = taskbar::shown_rect()?;
    Some(anchor_around(RECT {
        left,
        top,
        right,
        bottom,
    }))
}
/// A taskbar's colour, as `0x00bbggrr`: the test stand-in's, and the
/// ground of the monitor's previews.
pub fn taskbar_color(light: bool) -> u32 {
    if light { 0x00f3_f3f3 } else { 0x0020_2020 }
}
/// The taskbar monitor's look in `style` with `groups`, as it would show
/// on the taskbar at `scale` (light or dark, `light`): an opaque image on
/// the taskbar's colour, straight BGRA, its width and height in pixels.
#[allow(clippy::too_many_arguments)]
pub fn taskbar_preview(
    groups: &[TaskbarGroup],
    style: crate::settings::TaskbarStyle,
    light: bool,
    scale: f32,
    contrast: crate::settings::TaskbarContrast,
    text_color: Option<&str>,
    background_color: Option<&str>,
    background_opacity: u8,
) -> Option<(u32, u32, Vec<u8>)> {
    use std::cell::RefCell;
    thread_local! {
        static PAINTER: RefCell<Option<taskbar_draw::Painter>> = const { RefCell::new(None) };
    }
    let font = taskbar_draw::font_size(scale);
    PAINTER.with_borrow_mut(|painter| {
        if painter.as_ref().is_none_or(|painter| painter.font != font) {
            *painter = taskbar_draw::Painter::new(font);
        }
        let painter = painter.as_ref()?;
        let height = (40. * scale).round() as i32;
        let layout = taskbar_draw::lay_out(groups, height, scale, style, painter, None);
        let look = taskbar_draw::Look::from_settings(
            contrast,
            text_color,
            background_color,
            background_opacity,
            light,
        );
        let mut pixels = painter.paint_with(&layout, light, false, scale, &look)?;
        let [red, green, blue, _] = taskbar_color(light).to_le_bytes();
        for pixel in pixels.as_chunks_mut::<4>().0 {
            let clear = 1. - f32::from(pixel[3]) / 255.;
            for (channel, ground) in pixel.iter_mut().zip([blue, green, red]) {
                *channel = (f32::from(*channel) + f32::from(ground) * clear).round() as u8;
            }
            pixel[3] = 255;
        }
        Some((layout.width as u32, layout.height as u32, pixels))
    })
}
/// The taskbar monitor's window on screen, physical pixels (left, top,
/// right, bottom), while it shows.
pub fn taskbar_monitor_rect() -> Option<[i32; 4]> {
    taskbar::shown_rect()
}
/// The displays the taskbar monitor can choose.
pub(crate) fn displays() -> Vec<taskbar::DisplayInfo> {
    taskbar::displays()
}
/// Whether the taskbar monitor fell back to the primary display.
pub(crate) fn taskbar_status() -> taskbar::Status {
    taskbar::status()
}
pub fn set_tray_tooltip(_app: &Host, text: &str) {
    *TRAY_BASE_TITLE.lock().unwrap() = Some(text.to_owned());
    let worker = TRAY.lock().unwrap().clone();
    if let Some(worker) = worker {
        worker.title(&with_update_hint(text));
    }
}
/// A tray flyout is open: it shows live readings, so sampling keeps the
/// shown window's pace meanwhile.
static FLYOUT: AtomicBool = AtomicBool::new(false);
pub fn set_flyout_open(open: bool) {
    FLYOUT.store(open, Ordering::Relaxed);
}
/// The desktop monitor shows live readings, as does the taskbar monitor
/// (`taskbar::live`): sampling keeps the shown window's pace meanwhile.
static DESKTOP_MONITOR: AtomicBool = AtomicBool::new(false);
pub fn set_desktop_monitor_shown(shown: bool) {
    let before = DESKTOP_MONITOR.swap(shown, Ordering::Relaxed);
    // Shown while the window is away: a fresh sample at the faster pace.
    if shown
        && !before
        && let Some(app) = HOST.get()
    {
        app.state::<crate::AppState>()
            .sampler
            .send(Control::Refresh);
    }
}
/// The window's state as the sampler paces itself by it.
pub fn sampling_state(hwnd: HWND) -> WindowState {
    if FLYOUT.load(Ordering::Relaxed) || DESKTOP_MONITOR.load(Ordering::Relaxed) || taskbar::live()
    {
        WindowState::Shown
    } else {
        window_state(hwnd)
    }
}
/// A new sample for the tray: the tooltip and live icon of the metric chosen
/// in the settings, with its severity under the shared usage thresholds.
pub fn set_tray_sample(app: &Host, snapshot: &goodgood_core::Snapshot) {
    let settings = app.state::<SettingsStore>().get();
    let sample = tray_sample(snapshot, &settings);
    *TRAY_BASE_TITLE.lock().unwrap() = Some(sample.base_title.clone());
    if let Some(worker) = TRAY.lock().unwrap().clone() {
        worker.reading_with(
            &sample.title,
            sample.load,
            sample.caution,
            sample.danger,
            sample.number.as_deref(),
            sample.bar,
        );
    }
}

/// What the tray icon and its system tooltip show for one sample.
pub(crate) struct TraySample {
    pub title: String,
    /// The tooltip without the update hint, kept to refresh it when the
    /// update status changes between samples.
    pub base_title: String,
    pub load: u8,
    pub caution: u8,
    pub danger: u8,
    /// A short figure a number icon shows instead of the load's digits.
    pub number: Option<String>,
    /// Draw the bar under a number icon.
    pub bar: bool,
}

fn tray_rate(bytes: f64) -> String {
    const KB: f64 = 1024.;
    const MB: f64 = KB * 1024.;
    const GB: f64 = MB * 1024.;
    if bytes < 1. {
        "0".into()
    } else if bytes < MB {
        format!("{} KB/s", (bytes / KB).round().max(1.))
    } else if bytes < GB {
        format!("{:.1} MB/s", bytes / MB)
    } else {
        format!("{:.2} GB/s", bytes / GB)
    }
}

pub(crate) fn tray_sample(snapshot: &goodgood_core::Snapshot, settings: &Settings) -> TraySample {
    let reading = &settings.tray_metric.reading;
    let cpu = f64::from(snapshot.system.cpu).clamp(0., 100.);
    let total = snapshot.system.mem_total.max(1) as f64;
    let memory = (snapshot.system.mem_used as f64 / total * 100.).clamp(0., 100.);
    let gpu_default = snapshot
        .hardware
        .gpus
        .iter()
        .map(|gpu| f64::from(gpu.util))
        .reduce(f64::max)
        .unwrap_or(0.)
        .clamp(0., 100.);
    let received = snapshot
        .hardware
        .nics
        .iter()
        .map(|nic| nic.rx as f64)
        .sum::<f64>();
    let sent = snapshot
        .hardware
        .nics
        .iter()
        .map(|nic| nic.tx as f64)
        .sum::<f64>();
    let link = snapshot
        .hardware
        .nics
        .iter()
        .map(|nic| nic.info.link_speed as f64)
        .sum::<f64>();
    let network = if link > 0. {
        ((received + sent) * 8. / link * 100.).clamp(0., 100.)
    } else {
        0.
    };
    let thresholds = &settings.thresholds;
    let legacy = reading.device.is_none()
        && reading.engine.is_none()
        && matches!(
            reading.metric,
            Metric::Cpu | Metric::Memory | Metric::Gpu | Metric::Network
        );
    if legacy {
        let (usage, value, resource, scale) = match reading.metric {
            Metric::Cpu => (
                tr!(
                    "tray.tooltip",
                    cpu = format!("{cpu:.0}"),
                    memory = format!("{memory:.0}")
                ),
                cpu,
                UsageResource::Cpu,
                1.,
            ),
            Metric::Memory => (
                tr!("tray.tooltipMemory", memory = format!("{memory:.0}")),
                memory,
                UsageResource::Memory,
                1.,
            ),
            Metric::Gpu => (
                tr!("tray.tooltipGpu", gpu = format!("{gpu_default:.0}")),
                gpu_default,
                UsageResource::Gpu,
                1.,
            ),
            _ => (
                tr!(
                    "tray.tooltipNetwork",
                    received = tray_rate(received),
                    sent = tray_rate(sent)
                ),
                network,
                UsageResource::Network,
                if link > 0. { 8. / link * 100. } else { 0. },
            ),
        };
        let limits = thresholds.limits(resource);
        let percent = |value: f64| (value * scale).round().clamp(0., 100.) as u8;
        let base_title = tray_tooltip_base(&usage);
        return TraySample {
            title: with_update_hint(&base_title),
            base_title,
            load: value.round().clamp(0., 100.) as u8,
            caution: percent(limits.caution),
            danger: percent(limits.danger),
            number: None,
            bar: true,
        };
    }
    let missing = goodgood_core::i18n::text("format.missing");
    let mut display = missing.clone();
    let mut short = missing;
    let mut load = 0u8;
    let mut bar = false;
    let mut caution = 101u8;
    let mut danger = 101u8;
    let mut name_extra = String::new();
    let set_limited = |value: f64,
                       resource: UsageResource,
                       display: &mut String,
                       short: &mut String,
                       load: &mut u8,
                       bar: &mut bool,
                       caution: &mut u8,
                       danger: &mut u8| {
        let limits = thresholds.limits(resource);
        *load = value.round().clamp(0., 100.) as u8;
        *display = format!("{value:.0}%");
        *short = format!("{}%", value.round());
        *bar = true;
        *caution = limits.caution.round().clamp(0., 100.) as u8;
        *danger = limits.danger.round().clamp(0., 100.) as u8;
    };
    let gigabytes = |bytes: f64| format!("{:.1} GB", bytes / 1073741824.);
    let short_gigabytes = |bytes: f64| {
        let gb = bytes / 1073741824.;
        if gb >= 10. {
            format!("{gb:.0}G")
        } else if gb >= 1. {
            format!("{gb:.1}G")
        } else {
            format!("{:.0}M", bytes / 1048576.)
        }
    };
    let short_rate = |bytes: f64| {
        if bytes < 1. {
            "0".into()
        } else if bytes < 1048576. {
            format!("{:.0}K", bytes / 1024.)
        } else if bytes < 1073741824. {
            format!("{:.1}M", bytes / 1048576.)
        } else {
            format!("{:.1}G", bytes / 1073741824.)
        }
    };
    let distinct = |keys: Vec<String>| -> Vec<String> {
        let mut seen = std::collections::HashMap::<String, usize>::new();
        keys.into_iter()
            .map(|key| {
                let count = seen.entry(key.clone()).or_insert(0);
                *count += 1;
                if *count == 1 {
                    key
                } else {
                    format!("{key}#{}", *count - 1)
                }
            })
            .collect()
    };
    let gpu_keys = distinct(
        snapshot
            .hardware
            .gpus
            .iter()
            .map(|gpu| format!("gpu:{}", gpu.info.name))
            .collect(),
    );
    let chosen_gpu = match reading.device.as_deref() {
        None => snapshot
            .hardware
            .gpus
            .iter()
            .max_by_key(|gpu| gpu.info.dedicated_total),
        Some(wanted) => gpu_keys
            .iter()
            .position(|key| key == wanted)
            .map(|index| &snapshot.hardware.gpus[index]),
    };
    let disk_key = |disk: &goodgood_core::hardware::DiskStats| {
        let bus = match disk.info.bus {
            "atapi" | "1394" | "ssa" | "fibre" | "iscsi" | "scm" | "ufs" => "other",
            bus => bus,
        };
        format!("disk:{bus}|{}|{}", disk.info.model, disk.info.size)
    };
    let disk_keys = distinct(snapshot.hardware.disks.iter().map(disk_key).collect());
    let chosen_disks: Vec<&goodgood_core::hardware::DiskStats> = match reading.device.as_deref() {
        None => snapshot.hardware.disks.iter().collect(),
        Some(wanted) => disk_keys
            .iter()
            .position(|key| key == wanted)
            .map(|index| vec![&snapshot.hardware.disks[index]])
            .unwrap_or_default(),
    };
    let nic_key = |nic: &goodgood_core::hardware::NicStats| {
        format!("nic:{}|{}", nic.info.description, nic.info.name)
    };
    let nic_keys = distinct(snapshot.hardware.nics.iter().map(nic_key).collect());
    let chosen_nics: Vec<&goodgood_core::hardware::NicStats> = match reading.device.as_deref() {
        None => snapshot.hardware.nics.iter().collect(),
        Some(wanted) => nic_keys
            .iter()
            .position(|key| key == wanted)
            .map(|index| vec![&snapshot.hardware.nics[index]])
            .unwrap_or_default(),
    };
    let threads = &snapshot.hardware.cpu.threads;
    let clocks = &snapshot.hardware.core_mhz;
    let group = |kind: &str| -> Vec<usize> {
        threads
            .iter()
            .enumerate()
            .filter(|(_, thread)| match kind {
                "performance" => !thread.efficient,
                "efficiency" => thread.efficient && !thread.low_power,
                _ => thread.low_power,
            })
            .map(|(index, _)| index)
            .collect()
    };
    let group_load = |kind: &str| -> Option<f64> {
        let values = group(kind)
            .into_iter()
            .filter_map(|index| snapshot.system.cores.get(index).copied().flatten())
            .map(f64::from)
            .collect::<Vec<_>>();
        (!values.is_empty()).then(|| values.iter().sum::<f64>() / values.len() as f64)
    };
    let group_clock = |kind: &str| -> Option<f64> {
        group(kind)
            .into_iter()
            .filter_map(|index| clocks.get(index).copied())
            .filter(|mhz| *mhz > 0)
            .map(f64::from)
            .reduce(f64::max)
    };
    let percent_value = |value: Option<f64>,
                         resource: UsageResource,
                         display: &mut String,
                         short: &mut String,
                         load: &mut u8,
                         bar: &mut bool,
                         caution: &mut u8,
                         danger: &mut u8| {
        if let Some(value) = value.filter(|value| value.is_finite()) {
            set_limited(
                value.clamp(0., 100.),
                resource,
                display,
                short,
                load,
                bar,
                caution,
                danger,
            );
        }
    };
    match reading.metric {
        Metric::Cpu => percent_value(
            Some(cpu),
            UsageResource::Cpu,
            &mut display,
            &mut short,
            &mut load,
            &mut bar,
            &mut caution,
            &mut danger,
        ),
        Metric::CpuTemperature => {
            let value = snapshot
                .hardware
                .cpu_sensors
                .as_ref()
                .and_then(|sensors| sensors.package_celsius.or(sensors.control_celsius))
                .or_else(|| snapshot.hardware.thermal.first().map(|zone| zone.celsius));
            if let Some(value) = value.filter(|value| *value > 0.) {
                display = format!("{value:.0} °C");
                short = format!("{value:.0}°");
                load = value.round().clamp(0., 100.) as u8;
                caution = 80;
                danger = 90;
            }
        }
        Metric::CpuClock => {
            if let Some(mhz) = snapshot.hardware.cpu_mhz.filter(|mhz| *mhz > 0) {
                let ghz = f64::from(mhz) / 1000.;
                display = format!("{ghz:.2} GHz");
                short = format!("{ghz:.1}G");
            }
        }
        Metric::CpuPower => {
            if let Some(watts) = snapshot
                .hardware
                .power
                .package
                .or(snapshot.hardware.power.cores)
            {
                display = format!("{watts:.0} W");
                short = format!("{watts:.0}W");
            }
        }
        Metric::CpuPerformance => percent_value(
            group_load("performance"),
            UsageResource::Cpu,
            &mut display,
            &mut short,
            &mut load,
            &mut bar,
            &mut caution,
            &mut danger,
        ),
        Metric::CpuPerformanceClock => {
            if let Some(mhz) = group_clock("performance") {
                let ghz = mhz / 1000.;
                display = format!("{ghz:.2} GHz");
                short = format!("{ghz:.1}G");
            }
        }
        Metric::CpuEfficiency => percent_value(
            group_load("efficiency"),
            UsageResource::Cpu,
            &mut display,
            &mut short,
            &mut load,
            &mut bar,
            &mut caution,
            &mut danger,
        ),
        Metric::CpuEfficiencyClock => {
            if let Some(mhz) = group_clock("efficiency") {
                let ghz = mhz / 1000.;
                display = format!("{ghz:.2} GHz");
                short = format!("{ghz:.1}G");
            }
        }
        Metric::CpuLowPower => percent_value(
            group_load("lowpower"),
            UsageResource::Cpu,
            &mut display,
            &mut short,
            &mut load,
            &mut bar,
            &mut caution,
            &mut danger,
        ),
        Metric::CpuLowPowerClock => {
            if let Some(mhz) = group_clock("lowpower") {
                let ghz = mhz / 1000.;
                display = format!("{ghz:.2} GHz");
                short = format!("{ghz:.1}G");
            }
        }
        Metric::Memory => percent_value(
            Some(memory),
            UsageResource::Memory,
            &mut display,
            &mut short,
            &mut load,
            &mut bar,
            &mut caution,
            &mut danger,
        ),
        Metric::MemoryUsed => {
            let used = snapshot.system.mem_used as f64;
            display = gigabytes(used);
            short = short_gigabytes(used);
            load = (used / total * 100.).round().clamp(0., 100.) as u8;
            bar = true;
            let limits = thresholds.limits(UsageResource::Memory);
            caution = limits.caution.round().clamp(0., 100.) as u8;
            danger = limits.danger.round().clamp(0., 100.) as u8;
        }
        Metric::Gpu => percent_value(
            chosen_gpu.map(|gpu| f64::from(gpu.util)),
            UsageResource::Gpu,
            &mut display,
            &mut short,
            &mut load,
            &mut bar,
            &mut caution,
            &mut danger,
        ),
        Metric::GpuTemperature => {
            if let Some(value) = chosen_gpu
                .and_then(|gpu| gpu.temperature)
                .filter(|value| *value > 0.)
            {
                display = format!("{value:.0} °C");
                short = format!("{value:.0}°");
                load = value.round().clamp(0., 100.) as u8;
                caution = 80;
                danger = 90;
            }
        }
        Metric::GpuMemory => {
            if let Some(gpu) = chosen_gpu
                && gpu.info.dedicated_total > 0
            {
                let total = gpu.info.dedicated_total as f64;
                let used = gpu.dedicated_used as f64;
                let percent = used / total * 100.;
                display = format!("{percent:.0}% ({}/{})", gigabytes(used), gigabytes(total));
                short = format!("{percent:.0}%");
                load = percent.round().clamp(0., 100.) as u8;
                bar = true;
                let limits = thresholds.limits(UsageResource::Gpu);
                caution = limits.caution.round().clamp(0., 100.) as u8;
                danger = limits.danger.round().clamp(0., 100.) as u8;
            }
        }
        Metric::GpuClock => {
            if let Some(mhz) = chosen_gpu
                .and_then(|gpu| gpu.clock_mhz)
                .filter(|mhz| *mhz > 0.)
            {
                let ghz = f64::from(mhz) / 1000.;
                display = format!("{ghz:.2} GHz");
                short = format!("{ghz:.1}G");
            }
        }
        Metric::GpuPower => {
            if let Some(gpu) = chosen_gpu {
                if let Some(watts) = gpu.board_power {
                    display = format!("{watts:.0} W");
                    short = format!("{watts:.0}W");
                } else if let Some(share) = gpu.power.filter(|value| *value > 0.) {
                    display = format!("{share:.0}% TDP");
                    short = format!("{share:.0}%");
                    load = share.round().clamp(0., 100.) as u8;
                    bar = true;
                }
            }
        }
        Metric::GpuFan => {
            if let Some(rpm) = chosen_gpu.and_then(|gpu| gpu.fan_rpm) {
                display = format!("{rpm} RPM");
                short = if rpm >= 1000 {
                    format!("{:.1}k", rpm as f64 / 1000.)
                } else {
                    format!("{rpm}R")
                };
            }
        }
        Metric::GpuEngine => {
            if let Some(engine) = reading.engine.as_deref() {
                name_extra = format!(" · {engine}");
                if let Some(gpu) = chosen_gpu
                    && let Some(index) = gpu.info.engines.iter().position(|name| name == engine)
                {
                    let value = f64::from(gpu.engines.get(index).copied().unwrap_or(0.));
                    percent_value(
                        Some(value),
                        UsageResource::Gpu,
                        &mut display,
                        &mut short,
                        &mut load,
                        &mut bar,
                        &mut caution,
                        &mut danger,
                    );
                }
            }
        }
        Metric::Disk => {
            let read: f64 = chosen_disks
                .iter()
                .filter_map(|disk| disk.read)
                .map(|value| value as f64)
                .sum();
            let write: f64 = chosen_disks
                .iter()
                .filter_map(|disk| disk.write)
                .map(|value| value as f64)
                .sum();
            if chosen_disks
                .iter()
                .any(|disk| disk.read.is_some() || disk.write.is_some())
            {
                display = format!(
                    "{} {} {} {}",
                    goodgood_core::i18n::text("components.metric.read"),
                    tray_rate(read),
                    goodgood_core::i18n::text("components.metric.write"),
                    tray_rate(write)
                );
                short = short_rate(read + write);
            }
        }
        Metric::DiskActive => percent_value(
            chosen_disks
                .iter()
                .filter_map(|disk| disk.active.map(f64::from))
                .reduce(f64::max),
            UsageResource::Disk,
            &mut display,
            &mut short,
            &mut load,
            &mut bar,
            &mut caution,
            &mut danger,
        ),
        Metric::DiskTemperature => {
            if let Some(value) = chosen_disks
                .iter()
                .filter_map(|disk| disk.temperature)
                .filter(|value| *value > 0.)
                .reduce(f32::max)
            {
                display = format!("{value:.0} °C");
                short = format!("{value:.0}°");
                load = value.round().clamp(0., 100.) as u8;
                caution = 70;
                danger = 80;
            }
        }
        Metric::VolumeUsage => {
            let usage = chosen_disks
                .iter()
                .flat_map(|disk| disk.volume_spaces.iter())
                .filter_map(|volume| volume.usage_percent)
                .reduce(f32::max);
            percent_value(
                usage.map(f64::from),
                UsageResource::Disk,
                &mut display,
                &mut short,
                &mut load,
                &mut bar,
                &mut caution,
                &mut danger,
            );
        }
        Metric::Network => {
            let rx: f64 = chosen_nics.iter().map(|nic| nic.rx as f64).sum();
            let tx: f64 = chosen_nics.iter().map(|nic| nic.tx as f64).sum();
            if !chosen_nics.is_empty() {
                display = format!("↓ {} ↑ {}", tray_rate(rx), tray_rate(tx));
                short = short_rate(rx + tx);
            }
        }
        Metric::Battery => {
            if let Some(battery) = snapshot.hardware.batteries.first() {
                let value = f64::from(battery.percent).clamp(0., 100.);
                display = format!("{value:.0}%");
                short = format!("{value:.0}%");
                load = value.round() as u8;
                bar = true;
                caution = 101;
                danger = 101;
            }
        }
        Metric::Uptime => {
            let ms = snapshot.system.uptime_ms;
            if ms > 0 {
                let days = ms / 86_400_000;
                let hours = (ms / 3_600_000) % 24;
                let minutes = (ms / 60_000) % 60;
                display = if days > 0 {
                    format!("{days}d {hours}h {minutes}m")
                } else {
                    format!("{hours}h {minutes}m")
                };
                short = if days > 0 {
                    format!("{days}d")
                } else {
                    format!("{hours}h")
                };
            }
        }
    }
    let key = reading.metric.key();
    let metric_name = format!(
        "{}{}",
        goodgood_core::i18n::text(&format!("components.metric.{key}.name")),
        name_extra
    );
    let usage = goodgood_core::i18n::format(
        "tray.tooltipReading",
        &[("metric", &metric_name), ("value", &display)],
    );
    let base_title = tray_tooltip_base(&usage);
    TraySample {
        title: with_update_hint(&base_title),
        base_title,
        load,
        caution,
        danger,
        number: Some(short),
        bar,
    }
}

/// The tray icon's look, its hover card and what a right click opens.
pub fn apply_tray(settings: &Settings) {
    if let Some(worker) = TRAY.lock().unwrap().clone() {
        worker.style(settings.tray_icon, !settings.tray_card);
    }
    if !settings.tray_card
        && let Some(app) = HOST.get()
    {
        let _ = app.emit("goodgood-tray-card", serde_json::json!({ "open": false }));
    }
}
/// Records the updater's status and shows the update dot while an update is
/// pending and its version was not skipped.
pub fn set_tray_update_status(_app: &Host, state: &str, version: Option<&str>) {
    {
        let mut update = UPDATE.lock().unwrap();
        update.set_status(state, version);
    }
    apply_tray_badge();
    refresh_tray_title();
}

/// Records the version the user skipped, hiding the dot until a newer version
/// appears.
pub fn set_update_dismissed(_app: &Host, dismissed: &str) {
    {
        let mut update = UPDATE.lock().unwrap();
        update.set_dismissed(dismissed);
    }
    apply_tray_badge();
    refresh_tray_title();
}

/// Reads the skipped version from the interface preferences at startup, so
/// the tray dot is right before the window loads.
pub fn load_update_preferences(app: &Host) {
    let dismissed = app
        .path()
        .app_config_dir()
        .ok()
        .map(|dir| dir.join("preferences.json"))
        .and_then(|path| goodgood_app::preferences::load(&path).ok())
        .and_then(|values| {
            values
                .get("updateDismissed")
                .and_then(|value| value.as_str())
                .map(str::to_owned)
        })
        .unwrap_or_default();
    set_update_dismissed(app, &dismissed);
}

/// Plays the Windows notification sound asynchronously.
pub fn play_notification_sound() {
    use windows::Win32::Media::Audio::{PlaySoundW, SND_ALIAS, SND_ASYNC, SND_NODEFAULT};
    unsafe {
        let _ = PlaySoundW(
            w!("SystemAsterisk"),
            None,
            SND_ALIAS | SND_ASYNC | SND_NODEFAULT,
        );
    }
}

/// Shows a tray balloon and clears it when its display time ends, so a
/// configured duration is honored even where Windows ignores it.
fn notice_with_duration(worker: &Arc<tray::Worker>, title: String, body: String, duration_ms: u64) {
    let seq = worker.notice(title, body);
    if seq == 0 || duration_ms == 0 {
        return;
    }
    let worker = worker.clone();
    let duration = duration_ms.clamp(1_000, 60_000);
    std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(duration));
        worker.clear_notice(seq);
    });
}

/// Tells the notification area about an AI action proposal waiting while the
/// main window is hidden or minimized: a badge on the icon and a balloon with
/// the target and action. Nothing takes the foreground. The balloon leaves
/// after `duration_ms`.
pub fn notify_ai_proposal(title: &str, body: &str, duration_ms: u64) {
    PROPOSAL_ACTIVE.store(true, Ordering::Relaxed);
    let worker = TRAY.lock().unwrap().clone();
    if let Some(worker) = worker {
        *ALERT_NOTICE.lock().unwrap() = None;
        worker.badge(tray_badge_active());
        notice_with_duration(&worker, title.to_owned(), body.to_owned(), duration_ms);
    }
}

/// Shows an alert while the main window is hidden or minimized: GoodGood's
/// own panel when it can be shown (so the configured display time is exact),
/// otherwise a tray balloon. A click brings the window up and navigates to
/// the alert's performance view.
pub fn notify_alert(app: &Host, title: &str, body: &str, device: Option<String>, duration_ms: u64) {
    let destination = serde_json::json!({ "device": device });
    let click_app = app.clone();
    let click_destination = destination.clone();
    let click: crate::osd::Click = Arc::new(move || {
        let app = click_app.clone();
        let destination = click_destination.clone();
        let _ = click_app.run_on_main_thread(move || {
            show_main(&app);
            let _ = app.emit("goodgood-alert-notice", destination);
        });
    });
    if crate::osd::show(
        title.to_owned(),
        body.to_owned(),
        std::time::Duration::from_millis(duration_ms),
        Some(click),
    ) {
        return;
    }
    let worker = TRAY.lock().unwrap().clone();
    let Some(worker) = worker else {
        *ALERT_NOTICE.lock().unwrap() = None;
        return;
    };
    *ALERT_NOTICE.lock().unwrap() = Some(destination);
    notice_with_duration(&worker, title.to_owned(), body.to_owned(), duration_ms);
}

/// Shows a short result notice for an audio action; it carries no alert
/// destination and disappears after five seconds.
pub fn notify_audio_action(title: &str, body: &str) {
    if crate::osd::show(
        title.to_owned(),
        body.to_owned(),
        std::time::Duration::from_secs(5),
        None,
    ) {
        return;
    }
    let worker = TRAY.lock().unwrap().clone();
    if let Some(worker) = worker {
        *ALERT_NOTICE.lock().unwrap() = None;
        notice_with_duration(&worker, title.to_owned(), body.to_owned(), 5_000);
    }
}

/// Clears the proposal's tray mark once it was answered or the window is back,
/// keeping an update dot if one is still pending.
pub fn clear_ai_proposal() {
    if !PROPOSAL_ACTIVE.swap(false, Ordering::Relaxed) {
        return;
    }
    apply_tray_badge();
}

/// The icon a tray update shows.
enum Live {
    /// The app's icon (with its badge).
    Logo,
    /// The live icon already shown.
    Same(HICON),
    /// A newly drawn live icon and its pixels.
    New(HICON, Vec<u8>),
}

struct NativeTray {
    hwnd: isize,
    guid: GUID,
    badge: Option<isize>,
    generation: Option<u64>,
    /// The live icon shown, and the pixels it was made from: a sample that
    /// draws the same pixels keeps it.
    live: Option<(isize, Vec<u8>)>,
    /// The last notification area balloon shown.
    notice: u64,
}

impl NativeTray {
    fn data(&self) -> NOTIFYICONDATAW {
        NOTIFYICONDATAW {
            cbSize: size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: HWND(self.hwnd as _),
            uID: 1,
            uFlags: NIF_GUID,
            guidItem: self.guid,
            ..Default::default()
        }
    }

    fn write(&mut self, update: tray::Update) {
        self.write_with(update, notify_icon);
    }

    fn write_with(
        &mut self,
        update: tray::Update,
        mut notify: impl FnMut(NOTIFY_ICON_MESSAGE, &NOTIFYICONDATAW) -> bool,
    ) {
        let mut data = self.data();
        if update.closed {
            let _ = notify(NIM_DELETE, &data);
            return;
        }
        let Ok(base) = (unsafe { base_tray_icon() }) else {
            return;
        };
        // A new live icon replaces the one shown only after the shell took it.
        let mut replaced = None;
        data.hIcon = match self.live_icon(&update) {
            Live::New(icon, pixels) => {
                replaced = Some((icon, pixels));
                icon
            }
            Live::Same(icon) => icon,
            Live::Logo => {
                if update.badge && self.badge.is_none() {
                    self.badge = unsafe { create_badged_icon(base) }.map(|icon| icon.0 as isize);
                }
                if update.badge {
                    self.badge.map(|icon| HICON(icon as _)).unwrap_or(base)
                } else {
                    base
                }
            }
        };
        data.uFlags |= NIF_MESSAGE | NIF_ICON | NIF_TIP;
        if update.tip {
            data.uFlags |= NIF_SHOWTIP;
        }
        data.uCallbackMessage = TRAY_MESSAGE;
        let title = wide(&update.title);
        let length = title.len().saturating_sub(1).min(data.szTip.len() - 1);
        data.szTip[..length].copy_from_slice(&title[..length]);
        let known = self.generation == Some(update.generation);
        let (first, retry) = if known {
            (NIM_MODIFY, NIM_ADD)
        } else {
            (NIM_ADD, NIM_MODIFY)
        };
        let added = if notify(first, &data) {
            Some(!known)
        } else if notify(retry, &data) {
            Some(known)
        } else {
            None
        };
        match replaced {
            Some((icon, pixels)) if added.is_some() => {
                self.set_live(Some((icon.0 as isize, pixels)))
            }
            Some((icon, _)) => unsafe {
                let _ = DestroyIcon(icon);
            },
            // Back to the app's icon: the live one is no longer shown.
            None if added.is_some() && update.look == TrayIcon::Logo => self.set_live(None),
            None => {}
        }
        match added {
            Some(added) => {
                if added {
                    // Version 4: the hover card, and the anchor point with each click.
                    let mut version = self.data();
                    version.Anonymous.uVersion = NOTIFYICON_VERSION_4;
                    VERSION_4.store(notify(NIM_SETVERSION, &version), Ordering::Relaxed);
                }
                self.generation = Some(update.generation);
                if let Some(notice) = &update.notice
                    && notice.seq != self.notice
                {
                    let mut info = self.data();
                    info.uFlags = NIF_INFO;
                    info.dwInfoFlags = NIIF_INFO | NIIF_NOSOUND;
                    let title = wide(&notice.title);
                    let length = title
                        .len()
                        .saturating_sub(1)
                        .min(info.szInfoTitle.len() - 1);
                    info.szInfoTitle[..length].copy_from_slice(&title[..length]);
                    let body = wide(&notice.body);
                    let length = body.len().saturating_sub(1).min(info.szInfo.len() - 1);
                    info.szInfo[..length].copy_from_slice(&body[..length]);
                    if notify(NIM_MODIFY, &info) {
                        self.notice = notice.seq;
                    }
                }
            }
            None => {
                self.generation = None;
                goodgood_core::diagnostics::warn("tray update", "Shell_NotifyIconW returned false");
            }
        }
    }

    /// The live icon for `update`: a new one when its pixels changed, the
    /// one shown when they did not.
    fn live_icon(&mut self, update: &tray::Update) -> Live {
        let look = match update.look {
            TrayIcon::Logo => return Live::Logo,
            TrayIcon::Load => tray_icon::Look::Load,
            TrayIcon::Share => tray_icon::Look::Share,
            TrayIcon::Number => tray_icon::Look::Number,
        };
        let size = unsafe { GetSystemMetrics(SM_CXSMICON) }.max(16) as u32;
        let (number, number_len) = match update.number.as_deref() {
            Some(text) => {
                let mut chars = [' '; 4];
                let len = text.chars().take(4).count();
                for (slot, ch) in chars.iter_mut().zip(text.chars()) {
                    *slot = ch;
                }
                (Some(chars), len)
            }
            None => (None, 0),
        };
        let spec = tray_icon::Spec {
            look,
            load: update.load,
            number,
            number_len,
            bar: update.bar,
            recent: update.recent,
            light: update.light,
            badge: update.badge,
            caution: update.caution,
            danger: update.danger,
        };
        let pixels = tray_icon::render(spec, size, &|text, rect, font| {
            text_coverage(text, size, rect, font)
        });
        if let Some((icon, shown)) = &self.live
            && *shown == pixels
        {
            return Live::Same(HICON(*icon as _));
        }
        match icon_from_rgba(&pixels, size) {
            Some(icon) => Live::New(icon, pixels),
            // Without a drawn icon the app's stands in.
            None => Live::Logo,
        }
    }

    fn set_live(&mut self, live: Option<(isize, Vec<u8>)>) {
        if let Some((icon, _)) = std::mem::replace(&mut self.live, live) {
            unsafe {
                let _ = DestroyIcon(HICON(icon as _));
            }
        }
    }
}

impl Drop for NativeTray {
    fn drop(&mut self) {
        self.set_live(None);
        if let Some(icon) = self.badge.take() {
            unsafe {
                let _ = DestroyIcon(HICON(icon as _));
            }
        }
    }
}

#[cfg(test)]
mod tray_tests {
    use super::{NativeTray, tray, tray_identity};
    use crate::settings::TrayIcon;
    use std::path::Path;
    use windows::Win32::UI::Shell::{
        NIF_GUID, NIF_ICON, NIF_INFO, NIF_MESSAGE, NIF_SHOWTIP, NIF_TIP, NIM_ADD, NIM_DELETE,
        NIM_MODIFY, NIM_SETVERSION, NOTIFY_ICON_MESSAGE, NOTIFYICONDATAW,
    };

    #[test]
    fn tray_requests_keep_identity_through_changes_recreation_retry_and_deletion() {
        let guid = tray_identity::guid(
            "dev.goodgood.taskmanager.test.tray",
            Path::new(r"C:\GoodGood\goodgood.exe"),
        );
        let mut icon = NativeTray {
            hwnd: 1,
            guid,
            badge: None,
            generation: None,
            live: None,
            notice: 0,
        };
        let mut calls = Vec::new();
        let mut icons = Vec::new();
        let mut adds = 0;
        for (title, badge, generation, closed, look, tip) in [
            ("initial", false, 0, false, TrayIcon::Load, false),
            ("changed tooltip", true, 0, false, TrayIcon::Load, false),
            ("Explorer restarted", false, 1, false, TrayIcon::Load, false),
            ("same pixels", false, 1, false, TrayIcon::Load, true),
            ("app icon", false, 1, false, TrayIcon::Logo, true),
            ("", false, 1, true, TrayIcon::Logo, true),
        ] {
            icon.write_with(
                tray::Update {
                    title: title.into(),
                    badge,
                    generation,
                    closed,
                    look,
                    load: Some(35),
                    tip,
                    ..Default::default()
                },
                |message, data| {
                    assert_eq!(data.guidItem, guid);
                    assert!(data.uFlags.contains(NIF_GUID));
                    if message == NIM_ADD || message == NIM_MODIFY {
                        assert!(data.uFlags.contains(NIF_ICON | NIF_MESSAGE | NIF_TIP));
                        assert_eq!(data.uFlags.contains(NIF_SHOWTIP), tip);
                        icons.push(data.hIcon.0 as isize);
                    }
                    calls.push(message);
                    // Exercise the NIM_ADD -> NIM_MODIFY retry after recreation.
                    if message == NIM_ADD {
                        adds += 1;
                        return adds != 2;
                    }
                    true
                },
            );
        }
        assert_eq!(
            calls,
            [
                NIM_ADD,
                NIM_SETVERSION,
                NIM_MODIFY,
                NIM_ADD,
                NIM_MODIFY,
                NIM_MODIFY,
                NIM_MODIFY,
                NIM_DELETE
            ]
        );
        // The badge drew new pixels; the same pixels keep the icon shown.
        assert_ne!(icons[0], icons[1]);
        assert_eq!(icons[3], icons[4]);
        assert!(icon.live.is_none(), "the app's icon replaced the live one");
        let restarted = NativeTray {
            hwnd: 2,
            guid,
            badge: None,
            generation: None,
            live: None,
            notice: 0,
        };
        assert_eq!(restarted.data().guidItem, icon.data().guidItem);
        assert_ne!(restarted.data().hWnd, icon.data().hWnd);
    }

    #[test]
    fn a_notice_is_shown_as_a_balloon_once() {
        let guid = tray_identity::guid(
            "dev.goodgood.taskmanager.test.tray",
            Path::new(r"C:\GoodGood\goodgood.exe"),
        );
        let mut icon = NativeTray {
            hwnd: 1,
            guid,
            badge: None,
            generation: None,
            live: None,
            notice: 0,
        };
        let text = |buffer: &[u16]| {
            let end = buffer.iter().position(|c| *c == 0).unwrap_or(buffer.len());
            String::from_utf16_lossy(&buffer[..end])
        };
        let balloons = std::cell::RefCell::new(Vec::new());
        let mut notify = |message: NOTIFY_ICON_MESSAGE, data: &NOTIFYICONDATAW| {
            if message == NIM_MODIFY && data.uFlags.contains(NIF_INFO) {
                balloons
                    .borrow_mut()
                    .push((text(&data.szInfoTitle), text(&data.szInfo)));
            }
            true
        };
        let update = |seq| tray::Update {
            title: "tooltip".into(),
            notice: Some(tray::Notice {
                seq,
                title: "Proposal".into(),
                body: "work.exe: End the process".into(),
            }),
            ..Default::default()
        };
        icon.write_with(update(1), &mut notify);
        // The same notice is not shown again by the next update.
        icon.write_with(update(1), &mut notify);
        assert_eq!(balloons.borrow().len(), 1);
        assert_eq!(balloons.borrow()[0].0, "Proposal");
        assert_eq!(balloons.borrow()[0].1, "work.exe: End the process");
        icon.write_with(update(2), &mut notify);
        assert_eq!(balloons.borrow().len(), 2);
    }
}

#[cfg(test)]
mod toggle_tests {
    use super::active_before;

    #[test]
    fn a_click_on_the_taskbar_hides_the_window_that_was_active_before_it() {
        let (main, other, taskbar) = (1, 2, 3);
        // Active: hidden by a hotkey, or a click that left it active.
        assert!(active_before(main, main, false, main));
        // The click made the taskbar the foreground window; GoodGood was the
        // application in use before it.
        assert!(active_before(main, taskbar, true, main));
        // Another application was: GoodGood comes forward instead.
        assert!(!active_before(main, taskbar, true, other));
        assert!(!active_before(main, other, false, main));
    }
}

#[cfg(test)]
mod tray_action_tests {
    use super::{NIN_KEYSELECT, TrayAction, tray_action};
    use windows::Win32::UI::Shell::{NIN_POPUPCLOSE, NIN_POPUPOPEN};
    use windows::Win32::UI::WindowsAndMessaging::{
        WM_CONTEXTMENU, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_RBUTTONUP,
    };

    #[test]
    fn a_right_click_opens_once_with_either_callback_version() {
        assert_eq!(tray_action(WM_RBUTTONUP, true), None);
        assert_eq!(tray_action(WM_CONTEXTMENU, true), Some(TrayAction::Context));
        assert_eq!(tray_action(WM_RBUTTONUP, false), Some(TrayAction::Context));
        for version_4 in [true, false] {
            assert_eq!(
                tray_action(WM_LBUTTONUP, version_4),
                Some(TrayAction::Toggle)
            );
            assert_eq!(tray_action(WM_LBUTTONDOWN, version_4), None);
            assert_eq!(tray_action(WM_MOUSEMOVE, version_4), Some(TrayAction::Warm));
        }
        assert_eq!(
            tray_action(NIN_KEYSELECT, true),
            Some(TrayAction::KeyToggle)
        );
        assert_eq!(tray_action(NIN_POPUPOPEN, true), Some(TrayAction::CardOpen));
        assert_eq!(
            tray_action(NIN_POPUPCLOSE, true),
            Some(TrayAction::CardClose)
        );
    }
}

#[cfg(test)]
mod backdrop_tests {
    use super::supports_system_backdrop;

    #[test]
    fn system_backdrop_requires_the_api_available_since_windows_11_22h2() {
        for build in [None, Some(19045), Some(22000), Some(22620)] {
            assert!(!supports_system_backdrop(build), "build={build:?}");
        }
        for build in [22621, 22631, 26100] {
            assert!(supports_system_backdrop(Some(build)), "build={build}");
        }
    }
}

#[cfg(test)]
mod pinned_icon_tests {
    use std::fs;
    use std::path::Path;
    use std::time::{Duration, SystemTime};

    use windows::Win32::System::Com::{
        CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
        CoUninitialize, IPersistFile, STGM_READ,
    };
    use windows::Win32::UI::Shell::{IShellLinkW, ShellLink};
    use windows::core::{Interface as _, PCWSTR};

    use super::{refresh_pinned_shortcuts, wide};

    fn create_shortcut(target: &Path, path: &Path) {
        let com = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
        unsafe {
            let link: IShellLinkW =
                CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).unwrap();
            let file: IPersistFile = link.cast().unwrap();
            let target_w = wide(&target.to_string_lossy());
            let path_w = wide(&path.to_string_lossy());
            link.SetPath(PCWSTR(target_w.as_ptr())).unwrap();
            file.Save(PCWSTR(path_w.as_ptr()), true).unwrap();
        }
        if com.is_ok() {
            unsafe { CoUninitialize() };
        }
    }

    fn target_of(path: &Path) -> String {
        let com = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
        let found = unsafe {
            let link: IShellLinkW =
                CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).unwrap();
            let file: IPersistFile = link.cast().unwrap();
            let path_w = wide(&path.to_string_lossy());
            file.Load(PCWSTR(path_w.as_ptr()), STGM_READ).unwrap();
            let mut target = vec![0u16; 32768];
            link.GetPath(&mut target, std::ptr::null_mut(), 0).unwrap();
            let end = target.iter().position(|c| *c == 0).unwrap_or(target.len());
            String::from_utf16_lossy(&target[..end])
        };
        if com.is_ok() {
            unsafe { CoUninitialize() };
        }
        found
    }

    #[test]
    fn only_older_pinned_shortcuts_of_this_executable_are_refreshed() {
        let root = std::env::temp_dir().join(format!("goodgood-pinned-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let pinned = root.join("TaskBar");
        fs::create_dir_all(&pinned).unwrap();
        let exe = root.join("goodgood.exe");
        fs::write(&exe, b"app").unwrap();
        let other = root.join("other.exe");
        fs::write(&other, b"other").unwrap();
        let ours = pinned.join("GoodGood.lnk");
        let theirs = pinned.join("Other.lnk");
        create_shortcut(&exe, &ours);
        create_shortcut(&other, &theirs);
        // The executable was updated after the shortcuts were made.
        let later = SystemTime::now() + Duration::from_secs(60);
        fs::OpenOptions::new()
            .write(true)
            .open(&exe)
            .unwrap()
            .set_modified(later)
            .unwrap();
        assert_eq!(refresh_pinned_shortcuts(&exe, &pinned), 1);
        assert_eq!(
            Path::new(&target_of(&ours)).canonicalize().unwrap(),
            exe.canonicalize().unwrap()
        );
        assert_eq!(
            Path::new(&target_of(&theirs)).canonicalize().unwrap(),
            other.canonicalize().unwrap()
        );
        fs::remove_dir_all(&root).unwrap();
    }
}

fn taskbar_created_message() -> u32 {
    static MESSAGE: OnceLock<u32> = OnceLock::new();
    *MESSAGE.get_or_init(|| unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) })
}
fn tray_menu(app: &Host, hwnd: HWND) {
    unsafe {
        let Ok(menu) = CreatePopupMenu() else {
            return;
        };
        let show = wide(&tr!("tray.show"));
        let quit = wide(&tr!("tray.quit"));
        let _ = AppendMenuW(menu, MF_STRING, 1, PCWSTR(show.as_ptr()));
        let update_version = UPDATE.lock().unwrap().pending_version().map(str::to_owned);
        if let Some(version) = update_version {
            let text = wide(&tr!("tray.update", version = version));
            let _ = AppendMenuW(menu, MF_STRING, 2, PCWSTR(text.as_ptr()));
        }
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
        let _ = AppendMenuW(menu, MF_STRING, 3, PCWSTR(quit.as_ptr()));
        let mut point = POINT::default();
        let _ = GetCursorPos(&mut point);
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
        match selected {
            1 => show_main(app),
            2 => {
                show_main(app);
                let _ = app.emit("goodgood-show-update", ());
            }
            3 => app.exit(0),
            _ => {}
        }
    }
}
/// `NIN_SELECT | NINF_KEY`, which the `windows` crate does not export.
const NIN_KEYSELECT: u32 = WM_USER | 1;
/// `NIN_BALLOONUSERCLICK`, which the `windows` crate does not export.
const NIN_BALLOONUSERCLICK: u32 = WM_USER + 5;

/// What a tray callback asks for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TrayAction {
    /// A click: show or hide the window.
    Toggle,
    /// Enter or Space on the icon.
    KeyToggle,
    /// A right click or the menu key: the quick panel or the menu.
    Context,
    /// The pointer rests on the icon / left it.
    CardOpen,
    CardClose,
    /// The pointer moved over the icon: a flyout may follow.
    Warm,
    /// A click on a notification area balloon.
    BalloonClick,
}

/// The action of a tray callback's event. With version 4 a right click
/// comes as `WM_CONTEXTMENU` after `WM_RBUTTONUP`; before it, only the latter.
fn tray_action(event: u32, version_4: bool) -> Option<TrayAction> {
    match event {
        WM_LBUTTONUP => Some(TrayAction::Toggle),
        NIN_KEYSELECT => Some(TrayAction::KeyToggle),
        WM_CONTEXTMENU => Some(TrayAction::Context),
        WM_RBUTTONUP if !version_4 => Some(TrayAction::Context),
        NIN_POPUPOPEN => Some(TrayAction::CardOpen),
        NIN_POPUPCLOSE => Some(TrayAction::CardClose),
        WM_MOUSEMOVE => Some(TrayAction::Warm),
        NIN_BALLOONUSERCLICK => Some(TrayAction::BalloonClick),
        _ => None,
    }
}

/// The tray icon and its display; when the shell cannot say where the icon
/// is, a one-pixel icon at `point`.
fn tray_anchor(hwnd: HWND, point: POINT) -> Anchor {
    let id = NOTIFYICONIDENTIFIER {
        cbSize: size_of::<NOTIFYICONIDENTIFIER>() as u32,
        hWnd: hwnd,
        uID: 1,
        guidItem: TRAY_ID.get().copied().unwrap_or_default(),
    };
    let icon = unsafe { Shell_NotifyIconGetRect(&id) }.unwrap_or(RECT {
        left: point.x,
        top: point.y,
        right: point.x + 1,
        bottom: point.y + 1,
    });
    anchor_around(icon)
}

/// A flyout's anchor beside `icon` and its display, and the hidden icons
/// flyout when the icon is in it.
fn anchor_around(icon: RECT) -> Anchor {
    use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
    let monitor = unsafe { MonitorFromRect(&icon, MONITOR_DEFAULTTONEAREST) };
    let mut info = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    let _ = unsafe { GetMonitorInfoW(monitor, &mut info) };
    let (mut dpi_x, mut dpi_y) = (96u32, 96u32);
    let _ = unsafe { GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y) };
    let corners = |r: RECT| [r.left, r.top, r.right, r.bottom];
    Anchor {
        icon: corners(icon),
        work: corners(info.rcWork),
        monitor: corners(info.rcMonitor),
        scale: dpi_x.max(96) as f32 / 96.,
        overflow: overflow_at(&icon).map(|(window, rect)| tray_anchor::Overflow {
            rect: corners(rect),
            window: window.0 as isize,
        }),
    }
}

/// What a pointer on the taskbar monitor asks for: a click shows or hides
/// the window, as on the tray icon; a right click opens or closes the
/// monitor's panel over it (`goodgood-taskbar-monitor`). A test instance's
/// monitor sits on a stand-in taskbar and never shows the window or the
/// panel this way.
fn taskbar_action(app: &Host, action: taskbar::Action) {
    let test = std::env::args().any(|arg| arg == "--test");
    let close_card = || {
        let _ = app.emit("goodgood-tray-card", serde_json::json!({ "open": false }));
    };
    match action {
        taskbar::Action::Toggle => {
            close_card();
            if !test {
                toggle_main_by_click(app);
            }
        }
        taskbar::Action::Context => {
            close_card();
            if !test && let Some(anchor) = taskbar_monitor_anchor() {
                let _ = app.emit(
                    "goodgood-taskbar-monitor",
                    serde_json::json!({ "panel": anchor }),
                );
            }
        }
        taskbar::Action::Warm => warm_flyouts(true),
    }
}

/// The shell's hidden icons flyout, when the icon at `icon` is in it: the
/// top-level window there belongs to the shell (the taskbar's process) and
/// is not a taskbar. Its class differs between Windows versions
/// (`TopLevelWindowForOverflowXamlIsland`, `NotifyIconOverflowWindow`).
fn overflow_at(icon: &RECT) -> Option<(HWND, RECT)> {
    let centre = POINT {
        x: (icon.left + icon.right) / 2,
        y: (icon.top + icon.bottom) / 2,
    };
    unsafe {
        let window = GetAncestor(WindowFromPoint(centre), GA_ROOT);
        if window.is_invalid() || !IsWindowVisible(window).as_bool() {
            return None;
        }
        let mut class = [0u16; 64];
        let length = GetClassNameW(window, &mut class) as usize;
        let class = String::from_utf16_lossy(&class[..length]);
        if matches!(class.as_str(), "Shell_TrayWnd" | "Shell_SecondaryTrayWnd") {
            return None;
        }
        let taskbar = FindWindowW(w!("Shell_TrayWnd"), PCWSTR::null()).ok()?;
        let (mut shell, mut owner) = (0u32, 0u32);
        GetWindowThreadProcessId(taskbar, Some(&mut shell));
        GetWindowThreadProcessId(window, Some(&mut owner));
        if shell == 0 || owner != shell {
            return None;
        }
        let mut rect = RECT::default();
        GetWindowRect(window, &mut rect).ok()?;
        // A flyout, not a desktop-sized shell window.
        let mut taskbar_rect = RECT::default();
        GetWindowRect(taskbar, &mut taskbar_rect).ok()?;
        let wide =
            (taskbar_rect.right - taskbar_rect.left).max(taskbar_rect.bottom - taskbar_rect.top);
        ((rect.right - rect.left) < wide / 2 && (rect.bottom - rect.top) < wide / 2)
            .then_some((window, rect))
    }
}

/// The hook that dismisses a flyout which did not take the foreground, the
/// flyout, and the window it leaves active (the hidden icons flyout).
static DISMISS: Mutex<Option<(isize, isize, isize)>> = Mutex::new(None);

/// While `watch` holds a flyout and the window it opened from, another
/// window taking the foreground asks the interface to close the flyout
/// (`goodgood-tray-dismiss`): it did not take the foreground itself, so it
/// sees no deactivation. None stops watching.
pub fn dismiss_on_foreground(watch: Option<(isize, isize)>) {
    use windows::Win32::UI::Accessibility::{HWINEVENTHOOK, SetWinEventHook, UnhookWinEvent};
    let mut dismiss = DISMISS.lock().unwrap();
    if let Some((hook, ..)) = dismiss.take() {
        unsafe {
            let _ = UnhookWinEvent(HWINEVENTHOOK(hook as _));
        }
    }
    let Some((flyout, opener)) = watch else {
        return;
    };
    let hook = unsafe {
        SetWinEventHook(
            EVENT_SYSTEM_FOREGROUND,
            EVENT_SYSTEM_FOREGROUND,
            None,
            Some(foreground_changed),
            0,
            0,
            WINEVENT_OUTOFCONTEXT,
        )
    };
    if !hook.is_invalid() {
        *dismiss = Some((hook.0 as isize, flyout, opener));
    }
}

unsafe extern "system" fn foreground_changed(
    _hook: windows::Win32::UI::Accessibility::HWINEVENTHOOK,
    _event: u32,
    window: HWND,
    _object: i32,
    _child: i32,
    _thread: u32,
    _time: u32,
) {
    let Some((_, flyout, opener)) = *DISMISS.lock().unwrap() else {
        return;
    };
    let root = unsafe { GetAncestor(window, GA_ROOT) };
    let root = if root.is_invalid() { window } else { root };
    if root.0 as isize != flyout
        && root.0 as isize != opener
        && let Some(app) = HOST.get()
    {
        let _ = app.emit("goodgood-tray-dismiss", ());
    }
}

/// Where a tray icon near the right end of the primary display's taskbar
/// would be, for test instances, which open the flyouts without the shell.
pub fn sample_anchor() -> Anchor {
    let monitor = unsafe { MonitorFromPoint(POINT::default(), MONITOR_DEFAULTTOPRIMARY) };
    let mut info = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    let _ = unsafe { GetMonitorInfoW(monitor, &mut info) };
    let scale = |logical: i32| {
        logical * unsafe { windows::Win32::UI::HiDpi::GetDpiForSystem() }.max(96) as i32 / 96
    };
    let (work, whole) = (info.rcWork, info.rcMonitor);
    Anchor {
        icon: [
            work.right - scale(160),
            whole.bottom - scale(40),
            work.right - scale(136),
            whole.bottom - scale(8),
        ],
        work: [work.left, work.top, work.right, work.bottom],
        monitor: [whole.left, whole.top, whole.right, whole.bottom],
        scale: unsafe { windows::Win32::UI::HiDpi::GetDpiForSystem() }.max(96) as f32 / 96.,
        overflow: None,
    }
}

fn tray_callback(app: &Host, hwnd: HWND, w: WPARAM, l: LPARAM) {
    let version_4 = VERSION_4.load(Ordering::Relaxed);
    let Some(action) = tray_action((l.0 as u32) & 0xffff, version_4) else {
        return;
    };
    // Version 4 gives the anchor point with the event; otherwise the pointer.
    let point = if version_4 {
        POINT {
            x: (w.0 & 0xffff) as u16 as i16 as i32,
            y: ((w.0 >> 16) & 0xffff) as u16 as i16 as i32,
        }
    } else {
        let mut point = POINT::default();
        let _ = unsafe { GetCursorPos(&mut point) };
        point
    };
    let close_card = || {
        let _ = app.emit("goodgood-tray-card", serde_json::json!({ "open": false }));
    };
    match action {
        TrayAction::Toggle => {
            close_card();
            toggle_main_by_click(app);
        }
        TrayAction::KeyToggle => {
            let mut last = KEY_SELECT.lock().unwrap();
            if last.is_some_and(|at| at.elapsed() < std::time::Duration::from_millis(300)) {
                return;
            }
            *last = Some(Instant::now());
            drop(last);
            toggle_main_by_click(app);
        }
        TrayAction::Context => {
            close_card();
            if app.state::<SettingsStore>().get().tray_menu == TrayMenu::Menu {
                tray_menu(app, hwnd);
            } else {
                let _ = app.emit("goodgood-tray-panel", tray_anchor(hwnd, point));
            }
        }
        TrayAction::CardOpen => {
            if app.state::<SettingsStore>().get().tray_card {
                let _ = app.emit(
                    "goodgood-tray-card",
                    serde_json::json!({ "open": true, "anchor": tray_anchor(hwnd, point) }),
                );
            }
        }
        TrayAction::CardClose => close_card(),
        TrayAction::Warm => warm_flyouts(true),
        TrayAction::BalloonClick => {
            close_card();
            show_main(app);
            if let Some(destination) = ALERT_NOTICE.lock().unwrap().take() {
                let _ = app.emit("goodgood-alert-notice", destination);
            }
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
    if let Some(app) = HOST.get() {
        if message != 0
            && message == taskbar_created_message()
            && let Some(worker) = TRAY.lock().unwrap().clone()
        {
            worker.recreate();
        }
        if message == TRAY_MESSAGE {
            tray_callback(app, hwnd, w, l);
            return LRESULT(0);
        }
        if message == taskbar::MESSAGE {
            if let Some(action) = taskbar::Action::from(w.0) {
                taskbar_action(app, action);
            }
            return LRESULT(0);
        }
        if message == WM_CLOSE {
            if app.state::<SettingsStore>().get().close_to_tray {
                if let Some(window) = app.get_window("main") {
                    hide_main(&window);
                }
            } else {
                app.exit(0);
            }
            return LRESULT(0);
        }
        if message == WM_SETFOCUS {
            app.state::<crate::AppState>()
                .sampler
                .send(Control::Refresh);
            crate::hotkey::retry_failed(app);
        }
        if message == WM_KILLFOCUS {
            let _ = app.emit("goodgood-blur", ());
        }
        if message == WM_SETTINGCHANGE {
            apply_theme(app, app.state::<SettingsStore>().get().theme);
            // The taskbar's theme can change apart from the apps'.
            if let Some(worker) = TRAY.lock().unwrap().clone() {
                worker.taskbar(taskbar_light());
            }
        }
    }
    let result = unsafe { DefSubclassProc(hwnd, message, w, l) };
    // A fade reports the completed change itself (window_motion).
    if message == WM_WINDOWPOSCHANGED && !crate::window_motion::changing_visibility() {
        resync_visibility(hwnd);
    }
    result
}

#[cfg(test)]
mod tray_reading_tests {
    use super::tray_sample;
    use crate::settings::{Settings, TrayMetric};
    use goodgood_core::Snapshot;

    fn snapshot() -> Snapshot {
        let mut snapshot = Snapshot {
            seq: 0,
            timestamp: 0,
            system: Default::default(),
            hardware: Default::default(),
            processes: Vec::new(),
            sessions: Vec::new(),
            process_network: false,
            local_network: Default::default(),
        };
        snapshot.hardware.cpu_sensors = Some(goodgood_core::hardware::CpuSensors {
            package_celsius: Some(72.4),
            ..Default::default()
        });
        snapshot
    }

    #[test]
    fn a_tray_reading_shows_its_short_figure_and_full_tooltip() {
        let settings = Settings {
            tray_metric: TrayMetric::from("cpuTemperature".to_owned()),
            ..Default::default()
        };
        let sample = tray_sample(&snapshot(), &settings);
        assert_eq!(sample.number.as_deref(), Some("72°"));
        assert!(!sample.bar);
        assert_eq!(sample.load, 72);
        assert!(sample.title.contains("72 °C"));
        // The legacy four keep the load's digits and the bar.
        let settings = Settings {
            tray_metric: TrayMetric::CPU,
            ..Default::default()
        };
        let legacy = tray_sample(&snapshot(), &settings);
        assert_eq!(legacy.number, None);
        assert!(legacy.bar);
        // An unreadable reading shows the missing mark instead of a zero.
        let settings = Settings {
            tray_metric: TrayMetric::from("gpuTemperature".to_owned()),
            ..Default::default()
        };
        let missing = tray_sample(&snapshot(), &settings);
        assert!(missing.number.is_some());
        assert_ne!(missing.number.as_deref(), Some("0°"));
        assert!(!missing.bar);
    }
}

#[cfg(test)]
mod update_badge_tests {
    use super::{TrayBadges, UpdateNotice};

    #[test]
    fn update_and_proposal_dots_are_tracked_separately() {
        let showing = |update, proposal| TrayBadges { update, proposal }.visible();
        assert!(!showing(false, false));
        assert!(showing(true, false));
        assert!(showing(false, true));
        assert!(showing(true, true));
        // Releasing one leaves the other visible until both end.
        assert!(showing(true, false) && showing(false, true));
        assert!(!showing(false, false));
    }

    #[test]
    fn the_update_dot_follows_the_status_and_the_skipped_version() {
        let mut update = UpdateNotice::empty();
        for state in ["available", "downloading", "ready", "installing"] {
            update.set_status(state, Some("2027.2.0"));
            update.set_dismissed("");
            assert!(update.dot(), "{state}");
            assert_eq!(update.pending_version(), Some("2027.2.0"));
            update.set_dismissed("2027.2.0");
            assert!(!update.dot(), "{state} skipped");
            // The tray menu still offers a pending update while its dot is hid.
            assert_eq!(update.pending_version(), Some("2027.2.0"));
            update.set_dismissed("2027.1.0");
            assert!(update.dot(), "{state} another version skipped");
        }
        for state in ["disabled", "idle", "checking", "upToDate", "error", ""] {
            update.set_status(state, Some("2027.2.0"));
            update.set_dismissed("");
            assert!(!update.dot(), "{state}");
            assert_eq!(update.pending_version(), None, "{state}");
        }
        update.set_status("ready", None);
        assert!(!update.dot());
        update.set_status("ready", Some(""));
        assert!(!update.dot());
        assert_eq!(update.pending_version(), None);
    }
}
