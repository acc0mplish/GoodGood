//! Printing an audit report through GDI.
//!
//! The print dialog and the drawing both run on worker threads, so the
//! interface keeps answering while the dialog is open and while the job
//! spools. The drawing uses the same page list as PDF with vector text and
//! shapes. Bundled fonts are added to the process with `AddFontMemResourceEx`;
//! system fallback fonts are selected by their GDI family name.

use std::fs;
use std::os::windows::fs::MetadataExt;
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use goodgood_core::{audit::report::Options, i18n, tr};
use goodgood_document::print::{self as print_pages, FontFace, Op, Pages};
use serde::Serialize;

use super::{evidence, report};

use windows::Win32::Foundation::{COLORREF, GetLastError, GlobalFree, HGLOBAL, RECT};
use windows::Win32::Graphics::Gdi::{
    AddFontMemResourceEx, BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CLIP_DEFAULT_PRECIS, CreateFontW,
    CreatePen, CreateSolidBrush, DEFAULT_CHARSET, DEFAULT_QUALITY, DIB_RGB_COLORS, DeleteDC,
    DeleteObject, ETO_OPTIONS, ExtTextOutW, FF_DONTCARE, FW_BOLD, FW_NORMAL, FillRect,
    GetDeviceCaps, GetStockObject, HDC, HFONT, HORZRES, LOGPIXELSX, LOGPIXELSY, NULL_BRUSH,
    NULL_PEN, OUT_DEFAULT_PRECIS, PHYSICALOFFSETX, PHYSICALOFFSETY, PS_SOLID, Rectangle, RoundRect,
    SRCCOPY, SelectObject, SetBkMode, SetTextAlign, SetTextColor, StretchDIBits, TA_BASELINE,
    TA_LEFT, TRANSPARENT, VERTRES,
};

/// `DOCINFOW` from wingdi.h.
#[repr(C)]
struct DocInfoW {
    cb_size: i32,
    doc_name: PCWSTR,
    output: PCWSTR,
    datatype: PCWSTR,
    fw_type: u32,
}

#[link(name = "gdi32")]
unsafe extern "system" {
    #[link_name = "StartDocW"]
    fn start_doc_w(hdc: HDC, info: *const DocInfoW) -> i32;
    #[link_name = "StartPage"]
    fn start_page(hdc: HDC) -> i32;
    #[link_name = "EndPage"]
    fn end_page(hdc: HDC) -> i32;
    #[link_name = "EndDoc"]
    fn end_doc(hdc: HDC) -> i32;
    #[link_name = "AbortDoc"]
    fn abort_doc(hdc: HDC) -> i32;
}
use windows::Win32::Security::Cryptography::{BCRYPT_USE_SYSTEM_PREFERRED_RNG, BCryptGenRandom};
use windows::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;
use windows::Win32::System::Com::{
    COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoInitializeEx, CoUninitialize,
};
use windows::Win32::System::Memory::{GlobalLock, GlobalUnlock};
use windows::Win32::UI::Controls::Dialogs::{
    CommDlgExtendedError, PD_NOPAGENUMS, PD_NOSELECTION, PD_RESULT_PRINT, PD_RETURNDC, PRINTDLGEXW,
    PrintDlgExW, START_PAGE_GENERAL,
};
use windows::core::PCWSTR;

/// Printing stops after this long, so a stuck printer driver does not hold the
/// worker thread forever.
const PRINT_TIMEOUT: Duration = Duration::from_secs(120);

/// The printable size and offsets of a printer device context, in device
/// units, from the `GetDeviceCaps` values used to place an A4 page.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct DeviceCaps {
    pub dpi_x: f32,
    pub dpi_y: f32,
    pub horz_res: f32,
    pub vert_res: f32,
    pub offset_x: f32,
    pub offset_y: f32,
}

/// Maps page points (1/72 inch, origin top left) to printer device units.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct PageFit {
    /// Device units per point.
    pub scale: f32,
    pub origin_x: f32,
    pub origin_y: f32,
    pub width: f32,
    pub height: f32,
}

impl PageFit {
    pub(crate) fn x(&self, points: f32) -> f32 {
        self.origin_x + points * self.scale
    }

    pub(crate) fn y(&self, points: f32) -> f32 {
        self.origin_y + points * self.scale
    }

    pub(crate) fn length(&self, points: f32) -> f32 {
        points * self.scale
    }

    /// A negative GDI character height for `points`.
    pub(crate) fn font_height(&self, points: f32) -> i32 {
        -((points * self.scale).round() as i32).max(1)
    }
}

/// Fits the A4 page inside the printable area at the printer's resolution,
/// shrinking it when the printable area is smaller. `PHYSICALOFFSETX/Y` places
/// the printable area inside the physical page; `StartPage` starts each page
/// there, and the centered A4 page stays inside the printable area.
pub(crate) fn fit_page(caps: DeviceCaps, page_width: f32, page_height: f32) -> PageFit {
    let natural = caps.dpi_x.min(caps.dpi_y) / 72.0;
    let fit_x = caps.horz_res / page_width;
    let fit_y = caps.vert_res / page_height;
    let scale = natural.min(fit_x).min(fit_y).max(0.0);
    let width = page_width * scale;
    let height = page_height * scale;
    let origin_x = caps.offset_x + (caps.horz_res - width).max(0.0) / 2.0;
    let origin_y = caps.offset_y + (caps.vert_res - height).max(0.0) / 2.0;
    PageFit {
        scale,
        origin_x,
        origin_y,
        width,
        height,
    }
}

/// The GDI family and weight for a page font. Bundled families use the name
/// from their name table; system files use the family Windows knows them by.
pub(crate) fn gdi_face(face: FontFace) -> Result<(&'static str, i32), String> {
    let (family, weight) = match face {
        FontFace::Bundled { family, bold } => (
            family.gdi_name(bold),
            if bold {
                FW_BOLD.0 as i32
            } else {
                FW_NORMAL.0 as i32
            },
        ),
        FontFace::Fallback { file, bold } => (
            fallback_family(file).ok_or_else(|| format!("unknown fallback font {file}"))?,
            if bold {
                FW_BOLD.0 as i32
            } else {
                FW_NORMAL.0 as i32
            },
        ),
    };
    Ok((family, weight))
}

/// The GDI family name of each system fallback file.
fn fallback_family(file: &str) -> Option<&'static str> {
    match file {
        "malgun.ttf" | "malgunbd.ttf" => Some("Malgun Gothic"),
        "YuGothR.ttc" | "YuGothB.ttc" => Some("Yu Gothic"),
        "meiryo.ttc" => Some("Meiryo"),
        "seguisym.ttf" => Some("Segoe UI Symbol"),
        _ => None,
    }
}

/// The colour of a page operation as a GDI `COLORREF`.
fn color_ref(color: [f32; 3]) -> COLORREF {
    let channel = |value: f32| (value.clamp(0.0, 1.0) * 255.0).round() as u32;
    COLORREF(channel(color[0]) | (channel(color[1]) << 8) | (channel(color[2]) << 16))
}

/// What the printer chooser returned.
#[derive(Debug, Serialize, PartialEq, Eq)]
#[serde(tag = "state", rename_all = "camelCase")]
pub enum Setup {
    Cancelled,
    Selected { dc: i64, printer: String },
    Failed { error: String },
}

/// What came of drawing the report to the printer.
#[derive(Debug, Serialize, PartialEq, Eq)]
#[serde(tag = "state", rename_all = "camelCase")]
pub enum Outcome {
    Printed {
        pages: usize,
        /// Where "Microsoft Print to PDF" wrote its file, when that printer
        /// was chosen.
        output: Option<String>,
    },
    Cancelled,
    TimedOut,
    Failed {
        error: String,
    },
}

fn wide(value: &str) -> Vec<u16> {
    value.encode_utf16().chain(Some(0)).collect()
}

/// The device name from a `DEVNAMES` block: the offset after `wDeviceOffset`
/// (the second `WORD`).
fn device_name_at(get: impl Fn(usize) -> u16) -> Option<String> {
    let offset = usize::from(get(1));
    let mut units = Vec::new();
    for index in 0..2048 {
        let unit = get(offset + index);
        if unit == 0 {
            break;
        }
        units.push(unit);
    }
    Some(String::from_utf16_lossy(&units))
}

unsafe fn device_name(hdevnames: HGLOBAL) -> Option<String> {
    if hdevnames.0.is_null() {
        return None;
    }
    let pointer = unsafe { GlobalLock(hdevnames) } as *const u16;
    if pointer.is_null() {
        return None;
    }
    let name = device_name_at(|index| unsafe { *pointer.add(index) });
    let _ = unsafe { GlobalUnlock(hdevnames) };
    name
}

/// Shows `PrintDlgExW` on a worker thread while the interface keeps pumping
/// its messages; the dialog is modal to the main window. The returned device
/// context is deleted by the worker that prints with it.
fn setup(app: &crate::native_runtime::Host) -> Setup {
    // Common dialogs may use shell extensions that need COM on this thread.
    let com = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) };
    let owner = app.get_window("main").and_then(|window| window.hwnd().ok());
    let mut dialog = PRINTDLGEXW {
        lStructSize: size_of::<PRINTDLGEXW>() as u32,
        hwndOwner: owner.unwrap_or_default(),
        Flags: PD_RETURNDC | PD_NOPAGENUMS | PD_NOSELECTION,
        nMinPage: 1,
        nMaxPage: 1,
        nCopies: 1,
        nStartPage: START_PAGE_GENERAL,
        ..Default::default()
    };
    let result = unsafe { PrintDlgExW(&mut dialog) };
    let state = if let Err(error) = result {
        let code = error.code();
        // HRESULT_FROM_WIN32(ERROR_CANCELLED) is the dialog's cancel.
        if code.0 as u32 & 0xFFFF == 1223 {
            Setup::Cancelled
        } else {
            let dialog_error = unsafe { CommDlgExtendedError() };
            Setup::Failed {
                error: format!(
                    "{:#x}",
                    if dialog_error.0 != 0 {
                        dialog_error.0
                    } else {
                        code.0 as u32
                    }
                ),
            }
        }
    } else if dialog.dwResultAction != PD_RESULT_PRINT {
        Setup::Cancelled
    } else if dialog.hDC.is_invalid() {
        Setup::Failed {
            error: "no printer device context".into(),
        }
    } else {
        let printer = unsafe { device_name(dialog.hDevNames) }.unwrap_or_default();
        Setup::Selected {
            dc: dialog.hDC.0 as isize as i64,
            printer,
        }
    };
    unsafe {
        if let Setup::Selected { .. } = &state {
            // The device context now belongs to the worker.
        } else if !dialog.hDC.is_invalid() {
            let _ = DeleteDC(dialog.hDC);
        }
        if !dialog.hDevMode.0.is_null() {
            let _ = GlobalFree(Some(dialog.hDevMode));
        }
        if !dialog.hDevNames.0.is_null() {
            let _ = GlobalFree(Some(dialog.hDevNames));
        }
    }
    if com.is_ok() {
        unsafe { CoUninitialize() };
    }
    match state {
        Setup::Cancelled => log::info!("audit print dialog; state=cancelled"),
        Setup::Selected { .. } => log::info!("audit print dialog; state=selected"),
        Setup::Failed { .. } => log::warn!("audit print dialog; state=failed"),
    }
    state
}

/// A printer device context that is deleted when the job ends.
struct Dc(HDC);

impl Drop for Dc {
    fn drop(&mut self) {
        unsafe {
            let _ = DeleteDC(self.0);
        }
    }
}

/// Adds the bundled faces to the process once, without installing them.
fn bundled_fonts() -> Result<(), String> {
    static FONTS: OnceLock<Result<(), String>> = OnceLock::new();
    FONTS
        .get_or_init(|| {
            for family in goodgood_document::font::Family::ALL {
                let faces = family.load().map_err(|error| error.to_string())?;
                for face in faces.all() {
                    let mut added = 0u32;
                    let handle = unsafe {
                        AddFontMemResourceEx(
                            face.as_ptr().cast(),
                            face.len() as u32,
                            None,
                            std::ptr::from_mut(&mut added),
                        )
                    };
                    if handle.0.is_null() || added == 0 {
                        return Err(format!("could not load bundled font {}", family.name()));
                    }
                }
            }
            Ok(())
        })
        .clone()
}

struct Fonts {
    fonts: Vec<((FontFace, i32), HFONT)>,
}

impl Fonts {
    fn new() -> Self {
        Self { fonts: Vec::new() }
    }

    fn get(&mut self, face: FontFace, height: i32) -> Result<HFONT, String> {
        if let Some((_, font)) = self
            .fonts
            .iter()
            .find(|((kept, kept_height), _)| *kept == face && *kept_height == height)
        {
            return Ok(*font);
        }
        let (family, weight) = gdi_face(face)?;
        let name = wide(family);
        let font = unsafe {
            CreateFontW(
                height,
                0,
                0,
                0,
                weight,
                0,
                0,
                0,
                DEFAULT_CHARSET,
                OUT_DEFAULT_PRECIS,
                CLIP_DEFAULT_PRECIS,
                DEFAULT_QUALITY,
                FF_DONTCARE.0 as u32,
                PCWSTR(name.as_ptr()),
            )
        };
        if font.is_invalid() {
            return Err(format!("could not create font {family}"));
        }
        self.fonts.push(((face, height), font));
        Ok(font)
    }
}

impl Drop for Fonts {
    fn drop(&mut self) {
        for (_, font) in &self.fonts {
            unsafe {
                let _ = DeleteObject((*font).into());
            }
        }
    }
}

fn cancelled_error() -> bool {
    // ERROR_CANCELLED, ERROR_PRINT_CANCELLED, IDCANCEL.
    matches!(unsafe { GetLastError() }.0, 1223 | 1220 | 2)
}

#[allow(clippy::too_many_arguments)]
fn draw_rect(
    hdc: HDC,
    fit: &PageFit,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    color: [f32; 3],
    radius: f32,
) -> bool {
    let left = fit.x(x).round() as i32;
    let top = fit.y(y).round() as i32;
    let right = (fit.x(x + w).round() as i32).max(left + 1);
    let bottom = (fit.y(y + h).round() as i32).max(top + 1);
    let brush = unsafe { CreateSolidBrush(color_ref(color)) };
    if brush.is_invalid() {
        return false;
    }
    if radius > 0.0 {
        let corner = ((fit.length(radius * 2.0)).round() as i32).max(1);
        unsafe {
            let old_pen = SelectObject(hdc, GetStockObject(NULL_PEN));
            let old_brush = SelectObject(hdc, brush.into());
            let _ = RoundRect(hdc, left, top, right, bottom, corner, corner);
            let _ = SelectObject(hdc, old_brush);
            let _ = SelectObject(hdc, old_pen);
            let _ = DeleteObject(brush.into());
        }
        return true;
    }
    let rect = RECT {
        left,
        top,
        right,
        bottom,
    };
    unsafe {
        FillRect(hdc, &rect, brush);
        let _ = DeleteObject(brush.into());
    }
    true
}

#[allow(clippy::too_many_arguments)]
fn stroke_rect(
    hdc: HDC,
    fit: &PageFit,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    color: [f32; 3],
    line_width: f32,
    radius: f32,
) -> bool {
    let left = fit.x(x).round() as i32;
    let top = fit.y(y).round() as i32;
    let right = (fit.x(x + w).round() as i32).max(left + 1);
    let bottom = (fit.y(y + h).round() as i32).max(top + 1);
    let width = ((fit.length(line_width)).round() as i32).max(1);
    let pen = unsafe { CreatePen(PS_SOLID, width, color_ref(color)) };
    if pen.is_invalid() {
        return false;
    }
    unsafe {
        let old_pen = SelectObject(hdc, pen.into());
        let old_brush = SelectObject(hdc, GetStockObject(NULL_BRUSH));
        if radius > 0.0 {
            let corner = ((fit.length(radius * 2.0)).round() as i32).max(1);
            let _ = RoundRect(hdc, left, top, right, bottom, corner, corner);
        } else {
            let _ = Rectangle(hdc, left, top, right, bottom);
        }
        let _ = SelectObject(hdc, old_brush);
        let _ = SelectObject(hdc, old_pen);
        let _ = DeleteObject(pen.into());
    }
    true
}

fn draw_text(
    hdc: HDC,
    fit: &PageFit,
    fonts: &mut Fonts,
    text: &print_pages::Text,
    deadline: Instant,
) -> Result<bool, String> {
    let height = fit.font_height(text.size);
    let font = fonts.get(text.font, height)?;
    unsafe {
        let old = SelectObject(hdc, font.into());
        let _ = SetTextColor(hdc, color_ref(text.color));
        let mut timed_out = false;
        for glyph in &text.glyphs {
            if Instant::now() >= deadline {
                timed_out = true;
                break;
            }
            let mut units = [0u16; 2];
            let encoded = glyph.ch.encode_utf16(&mut units);
            let x = fit.x(glyph.x).round() as i32;
            let y = fit.y(text.baseline).round() as i32;
            let _ = ExtTextOutW(
                hdc,
                x,
                y,
                ETO_OPTIONS(0),
                None,
                PCWSTR(encoded.as_ptr()),
                encoded.len() as u32,
                None,
            );
        }
        let _ = SelectObject(hdc, old);
        if timed_out {
            return Ok(false);
        }
    }
    Ok(true)
}

#[allow(clippy::too_many_arguments)]
fn draw_image(
    hdc: HDC,
    fit: &PageFit,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    width: u32,
    height: u32,
    rgb: &[u8],
) -> bool {
    if width == 0 || height == 0 || rgb.len() < width as usize * height as usize * 3 {
        return true;
    }
    let mut pixels = Vec::with_capacity(width as usize * height as usize * 4);
    for pixel in rgb.as_chunks::<3>().0 {
        pixels.extend_from_slice(&[pixel[2], pixel[1], pixel[0], 0]);
    }
    let info = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: width as i32,
            biHeight: -(height as i32),
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };
    let left = fit.x(x).round() as i32;
    let top = fit.y(y).round() as i32;
    let right = (fit.x(x + w).round() as i32).max(left + 1);
    let bottom = (fit.y(y + h).round() as i32).max(top + 1);
    unsafe {
        StretchDIBits(
            hdc,
            left,
            top,
            right - left,
            bottom - top,
            0,
            0,
            width as i32,
            height as i32,
            Some(pixels.as_ptr().cast()),
            &info,
            DIB_RGB_COLORS,
            SRCCOPY,
        ) != 0
    }
}

fn draw_page(
    hdc: HDC,
    fit: &PageFit,
    fonts: &mut Fonts,
    page: &print_pages::Page,
    deadline: Instant,
) -> Result<bool, String> {
    for op in &page.ops {
        if Instant::now() >= deadline {
            return Ok(false);
        }
        match op {
            Op::Rect {
                x,
                y,
                w,
                h,
                fill,
                stroke,
                line_width,
                radius,
            } => {
                if let Some(color) = fill
                    && !draw_rect(hdc, fit, *x, *y, *w, *h, *color, *radius)
                {
                    return Err("could not fill a rectangle".into());
                }
                if let Some(color) = stroke
                    && !stroke_rect(hdc, fit, *x, *y, *w, *h, *color, *line_width, *radius)
                {
                    return Err("could not stroke a rectangle".into());
                }
            }
            Op::Missing { x, y, w, h } => {
                if !stroke_rect(hdc, fit, *x, *y, *w, *h, [0.0, 0.0, 0.0], 0.6, 0.0) {
                    return Err("could not draw an empty box".into());
                }
            }
            Op::Image {
                x,
                y,
                w,
                h,
                width,
                height,
                rgb,
            } => {
                if !draw_image(hdc, fit, *x, *y, *w, *h, *width, *height, rgb) {
                    return Err("could not draw a picture".into());
                }
            }
            Op::Text(text) => {
                if !draw_text(hdc, fit, fonts, text, deadline)? {
                    return Ok(false);
                }
            }
        }
    }
    Ok(true)
}

fn random_name() -> Result<String, String> {
    let mut bytes = [0u8; 16];
    let status = unsafe { BCryptGenRandom(None, &mut bytes, BCRYPT_USE_SYSTEM_PREFERRED_RNG) };
    if status.is_err() {
        return Err("random name unavailable".into());
    }
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut name = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        name.push(HEX[usize::from(byte >> 4)] as char);
        name.push(HEX[usize::from(byte & 0x0f)] as char);
    }
    Ok(name)
}

fn is_reparse(metadata: &fs::Metadata) -> bool {
    metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0
}

/// Accepts only a path whose metadata lookup is NotFound and that is neither
/// an existing file nor a reparse point (including a dangling link).
fn missing_output(path: &std::path::Path) -> Result<(), String> {
    match fs::symlink_metadata(path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Ok(metadata) if is_reparse(&metadata) => {
            Err("temporary print output is a reparse point".into())
        }
        Ok(_) => Err("temporary print output already exists".into()),
        Err(error) => Err(format!("could not check temporary print output: {error}")),
    }
}

fn unique_output_path() -> Result<std::path::PathBuf, String> {
    let folder = std::env::temp_dir();
    for _ in 0..1000 {
        let directory = folder.join(format!("goodgood-print-{}", random_name()?));
        match fs::symlink_metadata(&directory) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            _ => continue,
        }
        match fs::create_dir(&directory) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => {
                return Err(format!("could not create temporary print folder: {error}"));
            }
        }
        let metadata = match fs::symlink_metadata(&directory) {
            Ok(metadata) => metadata,
            Err(error) => {
                let _ = fs::remove_dir(&directory);
                return Err(format!("could not check temporary print folder: {error}"));
            }
        };
        if !metadata.is_dir() || is_reparse(&metadata) {
            let _ = fs::remove_dir(&directory);
            continue;
        }
        let path = directory.join(format!("report-{}.pdf", random_name()?));
        match missing_output(&path) {
            Ok(()) => return Ok(path),
            Err(_) => {
                let _ = fs::remove_dir(&directory);
            }
        }
    }
    Err("no free temporary print file".into())
}

fn is_microsoft_pdf(printer: &str) -> bool {
    printer
        .trim()
        .eq_ignore_ascii_case("Microsoft Print to PDF")
}

fn print_pages_to(hdc: HDC, printer: &str, pages: &Pages, title: &str) -> Outcome {
    if let Err(error) = bundled_fonts() {
        return Outcome::Failed { error };
    }
    let cap = |index| unsafe { GetDeviceCaps(Some(hdc), index) } as f32;
    let caps = DeviceCaps {
        dpi_x: cap(LOGPIXELSX),
        dpi_y: cap(LOGPIXELSY),
        horz_res: cap(HORZRES),
        vert_res: cap(VERTRES),
        offset_x: cap(PHYSICALOFFSETX),
        offset_y: cap(PHYSICALOFFSETY),
    };
    let fit = fit_page(caps, print_pages::PAGE_WIDTH, print_pages::PAGE_HEIGHT);
    // Only "Microsoft Print to PDF" writes to a file of ours: a real printer
    // gets the job through its port, and giving it a file name would divert
    // the spooled output into that temporary file instead of the printer.
    let pdf_output_path = if is_microsoft_pdf(printer) {
        match unique_output_path() {
            Ok(path) => Some(path),
            Err(error) => return Outcome::Failed { error },
        }
    } else {
        None
    };
    let output_wide = pdf_output_path
        .as_ref()
        .map(|path| wide(&path.to_string_lossy()));
    let document_wide = wide(title);
    let info = DocInfoW {
        cb_size: size_of::<DocInfoW>() as i32,
        doc_name: PCWSTR(document_wide.as_ptr()),
        output: output_wide
            .as_ref()
            .map_or(PCWSTR::null(), |output| PCWSTR(output.as_ptr())),
        datatype: PCWSTR::null(),
        fw_type: 0,
    };
    let job = unsafe { start_doc_w(hdc, &info) };
    if job <= 0 {
        let error = unsafe { GetLastError() };
        if cancelled_error() {
            return Outcome::Cancelled;
        }
        return Outcome::Failed {
            error: format!("StartDocW failed ({})", error.0),
        };
    }
    let deadline = Instant::now() + PRINT_TIMEOUT;
    let mut fonts = Fonts::new();
    let mut timed_out = false;
    let mut failed = None;
    for page in &pages.pages {
        if Instant::now() >= deadline {
            timed_out = true;
            break;
        }
        let started = unsafe { start_page(hdc) };
        if started <= 0 {
            let error = unsafe { GetLastError() };
            if cancelled_error() {
                failed = Some(Outcome::Cancelled);
            } else {
                failed = Some(Outcome::Failed {
                    error: format!("StartPage failed ({})", error.0),
                });
            }
            break;
        }
        unsafe {
            let _ = SetBkMode(hdc, TRANSPARENT);
            let _ = SetTextAlign(hdc, TA_BASELINE | TA_LEFT);
        }
        match draw_page(hdc, &fit, &mut fonts, page, deadline) {
            Ok(true) => {}
            Ok(false) => {
                timed_out = true;
                unsafe {
                    let _ = end_page(hdc);
                }
                break;
            }
            Err(error) => {
                failed = Some(Outcome::Failed { error });
                unsafe {
                    let _ = end_page(hdc);
                }
                break;
            }
        }
        let ended = unsafe { end_page(hdc) };
        if ended <= 0 {
            let error = unsafe { GetLastError() };
            if cancelled_error() {
                failed = Some(Outcome::Cancelled);
            } else {
                failed = Some(Outcome::Failed {
                    error: format!("EndPage failed ({})", error.0),
                });
            }
            break;
        }
    }
    drop(fonts);
    if let Some(outcome) = failed {
        unsafe {
            let _ = abort_doc(hdc);
        }
        return outcome;
    }
    if timed_out {
        unsafe {
            let _ = abort_doc(hdc);
        }
        return Outcome::TimedOut;
    }
    let done = unsafe { end_doc(hdc) };
    if done <= 0 {
        let error = unsafe { GetLastError() };
        if cancelled_error() {
            return Outcome::Cancelled;
        }
        return Outcome::Failed {
            error: format!("EndDoc failed ({})", error.0),
        };
    }
    let pdf_output = pdf_output_path.map(|path| path.to_string_lossy().into_owned());
    log::info!(
        "audit report printed; pages={}; bytes_output={}",
        pages.pages.len(),
        pdf_output.is_some()
    );
    Outcome::Printed {
        pages: pages.pages.len(),
        output: pdf_output,
    }
}

/// Draws the kept report on the printer device context handed over by the
/// print dialog, on a worker thread. Always deletes the device context.
fn job(
    app: &crate::native_runtime::Host,
    dc: i64,
    printer: &str,
    checked_at: i64,
    attachments: &[evidence::Attach],
    exceptions: std::collections::BTreeMap<String, String>,
) -> Outcome {
    let device = Dc(HDC(dc as _));
    let Some(report) = evidence::report_at(checked_at) else {
        return Outcome::Failed {
            error: tr!("auditPage.report.stale"),
        };
    };
    let options = Options {
        include_sensitive: false,
        asset_id: None,
        checked_at: crate::cli::local_time(report.checked_at),
        exceptions,
    };
    let font = report::font_from_preferences(app);
    // The printout hides original values, so photographs that show names stay out.
    let attached =
        match evidence::report_attachments(&report, report.checked_at, attachments, false) {
            Ok(attached) => attached,
            Err(error) => return Outcome::Failed { error },
        };
    let mut pictures =
        goodgood_core::audit::evidence::pictures(&report, &i18n::text, &options, &[]);
    pictures.extend(
        attached
            .iter()
            .map(|one| (one.item().to_owned(), one.png().to_vec())),
    );
    let document =
        goodgood_app::report::document(&report, &i18n::text, &options, &[], &pictures, font);
    let pages = match print_pages::pages(&document) {
        Ok(pages) => pages,
        Err(error) => {
            return Outcome::Failed {
                error: error.to_string(),
            };
        }
    };
    print_pages_to(device.0, printer, &pages, &document.title)
}

/// Shows the printer chooser and draws the kept report on the chosen device
/// context in the same worker thread: the context is created, used and deleted
/// there, and the interface stays free while the dialog is open.
pub(super) fn run(
    app: &crate::native_runtime::Host,
    checked_at: i64,
    attachments: &[evidence::Attach],
    exceptions: std::collections::BTreeMap<String, String>,
) -> Outcome {
    if evidence::report_at(checked_at).is_none() {
        return Outcome::Failed {
            error: tr!("auditPage.report.stale"),
        };
    }
    match setup(app) {
        Setup::Cancelled => Outcome::Cancelled,
        Setup::Failed { error } => Outcome::Failed { error },
        Setup::Selected { dc, printer } => {
            job(app, dc, &printer, checked_at, attachments, exceptions)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{
        DeviceCaps, FontFace, color_ref, device_name_at, fallback_family, fit_page, gdi_face,
    };
    use goodgood_document::font::Family;

    fn caps(dpi: f32, horz: f32, vert: f32, offset_x: f32, offset_y: f32) -> DeviceCaps {
        DeviceCaps {
            dpi_x: dpi,
            dpi_y: dpi,
            horz_res: horz,
            vert_res: vert,
            offset_x,
            offset_y,
        }
    }

    #[test]
    fn points_become_printer_units_and_fit_the_printable_area() {
        // 600 dpi A4 with a smaller printable area: the page shrinks to fit.
        let fit = fit_page(caps(600.0, 4800.0, 6700.0, 120.0, 90.0), 595.28, 841.84);
        let expected_scale = (4800.0 / 595.28f32).min(6700.0 / 841.84).min(600.0 / 72.0);
        assert!((fit.scale - expected_scale).abs() < 0.001);
        assert!((fit.width - 595.28 * fit.scale).abs() < 0.1);
        assert!((fit.height - 841.84 * fit.scale).abs() < 0.1);
        assert!(fit.origin_x >= 120.0 && fit.origin_y >= 90.0);
        assert!(fit.origin_x + fit.width <= 120.0 + 4800.0 + 0.1);
        assert!(fit.origin_y + fit.height <= 90.0 + 6700.0 + 0.1);
        assert!((fit.x(0.0) - fit.origin_x).abs() < 0.001);
        assert!((fit.y(18.0) - (fit.origin_y + 18.0 * fit.scale)).abs() < 0.001);
        assert_eq!(fit.font_height(10.0), -(10.0 * fit.scale).round() as i32);
    }

    #[test]
    fn a_larger_printer_keeps_a4_at_its_own_size_and_centers_it() {
        // 300 dpi with a larger printable area: A4 stays at the natural size.
        let fit = fit_page(caps(300.0, 3000.0, 4000.0, 50.0, 60.0), 595.28, 841.84);
        assert!((fit.scale - 300.0 / 72.0).abs() < 0.001);
        assert!(fit.width < 3000.0);
        assert!((fit.origin_x - (50.0 + (3000.0 - fit.width) / 2.0)).abs() < 0.1);
        assert!((fit.origin_y - (60.0 + (4000.0 - fit.height) / 2.0)).abs() < 0.1);
        assert!(fit.font_height(8.0) <= -33);
    }

    #[test]
    fn zero_caps_do_not_panic() {
        let fit = fit_page(caps(0.0, 0.0, 0.0, 0.0, 0.0), 595.28, 841.84);
        assert_eq!(fit.scale, 0.0);
        assert_eq!(fit.font_height(10.0), -1);
    }

    #[test]
    fn pdf_output_uses_a_fresh_unpredictable_folder_without_a_precreated_link() {
        let first = super::unique_output_path().unwrap();
        let second = super::unique_output_path().unwrap();
        assert_ne!(first.parent(), second.parent());
        for path in [&first, &second] {
            let directory = path.parent().unwrap();
            let metadata = std::fs::symlink_metadata(directory).unwrap();
            assert!(metadata.is_dir());
            assert!(!super::is_reparse(&metadata));
            assert!(std::fs::symlink_metadata(path).is_err());
            assert_eq!(super::missing_output(path.as_path()), Ok(()));
        }
        let existing = first.parent().unwrap().join("existing.pdf");
        std::fs::write(&existing, b"x").unwrap();
        assert!(
            super::missing_output(&existing)
                .unwrap_err()
                .contains("exists")
        );
        let link = first.parent().unwrap().join("dangling.pdf");
        if std::os::windows::fs::symlink_file("missing-target", &link).is_ok() {
            assert!(
                super::missing_output(&link)
                    .unwrap_err()
                    .contains("reparse")
            );
        }
        for path in [&first, &second] {
            let directory = path.parent().unwrap();
            let _ = std::fs::remove_dir_all(directory);
        }
    }

    #[test]
    fn bundled_and_fallback_fonts_map_to_gdi_names_and_weights() {
        let (name, weight) = gdi_face(FontFace::Bundled {
            family: Family::Pretendard,
            bold: false,
        })
        .unwrap();
        assert_eq!(name, "Pretendard");
        assert_eq!(weight, 400);
        let (name, weight) = gdi_face(FontFace::Bundled {
            family: Family::Freesentation,
            bold: true,
        })
        .unwrap();
        assert_eq!(name, "Freesentation");
        assert_eq!(weight, 700);
        for (file, expected) in [
            ("malgun.ttf", "Malgun Gothic"),
            ("malgunbd.ttf", "Malgun Gothic"),
            ("YuGothR.ttc", "Yu Gothic"),
            ("YuGothB.ttc", "Yu Gothic"),
            ("meiryo.ttc", "Meiryo"),
            ("seguisym.ttf", "Segoe UI Symbol"),
        ] {
            assert_eq!(fallback_family(file), Some(expected), "{file}");
            let (name, _) = gdi_face(FontFace::Fallback {
                file,
                bold: file.ends_with("bd.ttf") || file.ends_with("B.ttc"),
            })
            .unwrap();
            assert_eq!(name, expected);
        }
        assert_eq!(
            gdi_face(FontFace::Fallback {
                file: "other.ttf",
                bold: false
            }),
            Err("unknown fallback font other.ttf".into())
        );
    }

    #[test]
    fn page_colours_become_colorrefs() {
        assert_eq!(color_ref([0.0, 0.0, 0.0]).0, 0x000000);
        assert_eq!(color_ref([1.0, 1.0, 1.0]).0, 0xffffff);
        assert_eq!(color_ref([1.0, 0.0, 0.0]).0, 0x0000ff);
        assert_eq!(color_ref([0.0, 0.0, 1.0]).0, 0xff0000);
    }

    #[test]
    fn the_printer_name_is_read_after_the_driver_name() {
        // wDriverOffset=4, wDeviceOffset=8, wOutputOffset=18, wDefault=0.
        let words = [
            4u16,
            8,
            18,
            0,
            b'P' as u16,
            b'D' as u16,
            b'F' as u16,
            0,
            b'M' as u16,
            b'i' as u16,
            b'c' as u16,
            b'r' as u16,
            b'o' as u16,
            b's' as u16,
            b'o' as u16,
            b'f' as u16,
            b't' as u16,
            0,
        ];
        assert_eq!(
            device_name_at(|index| words[index]).as_deref(),
            Some("Microsoft")
        );
    }
}
