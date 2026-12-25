//! Draws one item's evidence as a picture, off screen and without a window, so
//! it also works in an unattended setup. The picture says it
//! was made from values that were read: it must not pass for a screenshot of a
//! Windows dialog.

use std::ptr;

use windows::Win32::Foundation::{COLORREF, RECT};
use windows::Win32::Graphics::Gdi::{
    ANTIALIASED_QUALITY, BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CLIP_DEFAULT_PRECIS,
    CreateCompatibleDC, CreateDIBSection, CreateFontW, CreateSolidBrush, DEFAULT_CHARSET,
    DIB_RGB_COLORS, DRAW_TEXT_FORMAT, DT_CALCRECT, DT_EDITCONTROL, DT_NOPREFIX, DT_WORDBREAK,
    DeleteDC, DeleteObject, DrawTextW, FW_NORMAL, FW_SEMIBOLD, FillRect,
    GGI_MARK_NONEXISTING_GLYPHS, GdiFlush, GetGlyphIndicesW, HBITMAP, HDC, HFONT, HGDIOBJ,
    OUT_DEFAULT_PRECIS, SelectObject, SetBkMode, SetTextColor, TRANSPARENT,
};
use windows::core::PCWSTR;

use crate::util::wide;

const WIDTH: i32 = 1200;
const MARGIN: i32 = 36;
const PAD: i32 = 10;
/// The label column of the rows and the table.
const LABEL: i32 = 280;
/// Far more than the texts of an item need; a taller picture is refused.
const MAX_HEIGHT: i32 = 12_000;

const INK: u32 = 0x1b1f24;
const MUTED: u32 = 0x57606a;
const LINE: u32 = 0xc9ced6;
const SHADE: u32 = 0xf1f3f6;
const PAPER: u32 = 0xffffff;

pub(super) struct Sheet {
    pub title: String,
    /// Says what the picture is, under the title.
    pub notice: String,
    /// 0xRRGGBB, of the present status.
    pub accent: u32,
    pub rows: Vec<(String, String)>,
    pub headers: Vec<String>,
    /// Each as long as the headers.
    pub table: Vec<Vec<String>>,
    pub footer: String,
    /// The language tag of the texts, for a font that has them.
    pub language: String,
}

/// Deletes the object it holds, which must not be selected any more.
pub(super) struct Object(pub HGDIOBJ);

impl Drop for Object {
    fn drop(&mut self) {
        unsafe {
            let _ = DeleteObject(self.0);
        }
    }
}

/// Dropped before the objects selected into it.
struct Memory(HDC);

impl Drop for Memory {
    fn drop(&mut self) {
        unsafe {
            let _ = DeleteDC(self.0);
        }
    }
}

pub(super) fn color(rgb: u32) -> COLORREF {
    COLORREF((rgb & 0xff) << 16 | (rgb & 0xff00) | rgb >> 16)
}

pub(super) fn face(language: &str) -> &'static str {
    match language.split('-').next() {
        Some("ko") => "Malgun Gothic",
        Some("ja") => "Yu Gothic UI",
        _ => "Segoe UI",
    }
}

fn font(face: &str, pixels: i32, weight: i32) -> Option<HFONT> {
    slanted_font(face, pixels, weight, 0)
}

/// `slant`: tenths of a degree the text climbs.
pub(super) fn slanted_font(face: &str, pixels: i32, weight: i32, slant: i32) -> Option<HFONT> {
    let face = wide(face);
    let font = unsafe {
        CreateFontW(
            -pixels,
            0,
            slant,
            slant,
            weight,
            0,
            0,
            0,
            DEFAULT_CHARSET,
            OUT_DEFAULT_PRECIS,
            CLIP_DEFAULT_PRECIS,
            ANTIALIASED_QUALITY,
            0,
            PCWSTR(face.as_ptr()),
        )
    };
    (!font.is_invalid()).then_some(font)
}

/// Whether the font drawn with has every letter of `sample`. Windows hands out
/// another font when the named one is missing, which may not.
pub(super) fn has_font(language: &str, sample: &str) -> bool {
    let units: Vec<u16> = sample
        .chars()
        .filter(|character| character.is_alphanumeric())
        .collect::<String>()
        .encode_utf16()
        .collect();
    let Some(font) = font(face(language), 18, FW_NORMAL.0 as i32) else {
        return false;
    };
    let font = Object(font.into());
    let dc = unsafe { CreateCompatibleDC(None) };
    if dc.is_invalid() {
        return false;
    }
    let memory = Memory(dc);
    let mut glyphs = vec![0u16; units.len()];
    let found = unsafe {
        SelectObject(memory.0, font.0);
        GetGlyphIndicesW(
            memory.0,
            PCWSTR(units.as_ptr()),
            units.len() as i32,
            glyphs.as_mut_ptr(),
            GGI_MARK_NONEXISTING_GLYPHS,
        )
    };
    found == units.len() as u32 && !glyphs.contains(&0xffff)
}

/// A black surface to draw on, four bytes a pixel from the top.
pub(super) struct Canvas {
    memory: Memory,
    /// Deleted after the context it is selected into.
    _bitmap: Object,
    bits: *const u8,
    size: usize,
}

impl Canvas {
    pub(super) fn new(width: i32, height: i32) -> Option<Self> {
        let size = usize::try_from(width).ok()? * usize::try_from(height).ok()? * 4;
        let dc = unsafe { CreateCompatibleDC(None) };
        if dc.is_invalid() {
            return None;
        }
        let memory = Memory(dc);
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width,
                // Top-down.
                biHeight: -height,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits = ptr::null_mut();
        let bitmap: HBITMAP =
            unsafe { CreateDIBSection(Some(dc), &info, DIB_RGB_COLORS, &mut bits, None, 0) }
                .ok()?;
        let bitmap = Object(bitmap.into());
        if bits.is_null() {
            return None;
        }
        unsafe {
            SelectObject(dc, bitmap.0);
        }
        Some(Self {
            memory,
            _bitmap: bitmap,
            bits: bits.cast::<u8>().cast_const(),
            size,
        })
    }

    pub(super) fn dc(&self) -> HDC {
        self.memory.0
    }

    /// After `GdiFlush`.
    pub(super) fn pixels(&self) -> &[u8] {
        unsafe { std::slice::from_raw_parts(self.bits, self.size) }
    }
}

struct Pen {
    dc: HDC,
    /// Off while the height is measured.
    draws: bool,
    title: HFONT,
    body: HFONT,
    strong: HFONT,
}

impl Pen {
    /// Writes a wrapped text and returns its height.
    fn text(&self, value: &str, font: HFONT, rgb: u32, left: i32, top: i32, width: i32) -> i32 {
        if value.is_empty() {
            return 0;
        }
        let mut units: Vec<u16> = value.encode_utf16().collect();
        let mut area = RECT {
            left,
            top,
            right: left + width,
            bottom: top,
        };
        // An unbroken path or hash wraps too.
        let format: DRAW_TEXT_FORMAT = DT_WORDBREAK | DT_EDITCONTROL | DT_NOPREFIX;
        unsafe {
            SelectObject(self.dc, font.into());
            let height = DrawTextW(self.dc, &mut units, &mut area, format | DT_CALCRECT);
            if self.draws {
                area.right = left + width;
                SetTextColor(self.dc, color(rgb));
                DrawTextW(self.dc, &mut units, &mut area, format);
            }
            height
        }
    }

    fn fill(&self, rgb: u32, left: i32, top: i32, right: i32, bottom: i32) {
        if !self.draws {
            return;
        }
        let area = RECT {
            left,
            top,
            right,
            bottom,
        };
        unsafe {
            let brush = CreateSolidBrush(color(rgb));
            FillRect(self.dc, &area, brush);
            let _ = DeleteObject(brush.into());
        }
    }

    /// Draws the whole sheet, or only measures it, and returns its height.
    fn sheet(&self, sheet: &Sheet) -> i32 {
        let inner = WIDTH - 2 * MARGIN;
        let mut top = MARGIN;
        self.fill(sheet.accent, 0, 0, WIDTH, 8);
        top += self.text(&sheet.title, self.title, INK, MARGIN, top, inner) + PAD;
        top += self.text(&sheet.notice, self.body, MUTED, MARGIN, top, inner) + 2 * PAD;

        for (label, value) in &sheet.rows {
            let label = self.text(label, self.strong, INK, MARGIN, top, LABEL - PAD);
            let value = self.text(value, self.body, INK, MARGIN + LABEL, top, inner - LABEL);
            top += label.max(value) + 6;
        }
        top += PAD;

        let columns = sheet.headers.len().max(2) as i32;
        let share = (inner - LABEL) / (columns - 1);
        let edges = |column: i32| match column {
            0 => (MARGIN, MARGIN + LABEL),
            n => (MARGIN + LABEL + (n - 1) * share, MARGIN + LABEL + n * share),
        };
        let right = edges(columns - 1).1;
        for (index, row) in std::iter::once(&sheet.headers)
            .chain(&sheet.table)
            .enumerate()
        {
            let measure = Self {
                draws: false,
                ..*self
            };
            let write = |pen: &Self| {
                (0..columns)
                    .zip(row)
                    .map(|(column, value)| {
                        let (left, end) = edges(column);
                        let font = if index == 0 || column == 0 {
                            pen.strong
                        } else {
                            pen.body
                        };
                        let width = end - left - 2 * PAD;
                        pen.text(value, font, INK, left + PAD, top + PAD, width)
                    })
                    .max()
                    .unwrap_or(0)
            };
            let height = write(&measure) + 2 * PAD;
            if index == 0 {
                self.fill(SHADE, MARGIN, top, right, top + height);
                self.fill(LINE, MARGIN, top, right, top + 1);
            }
            write(self);
            self.fill(LINE, MARGIN, top + height - 1, right, top + height);
            for column in 0..=columns {
                let at = if column == columns {
                    right - 1
                } else {
                    edges(column).0
                };
                self.fill(LINE, at, top, at + 1, top + height);
            }
            top += height;
        }
        top += 2 * PAD;
        top += self.text(&sheet.footer, self.body, MUTED, MARGIN, top, inner);
        top + MARGIN
    }
}

/// The sheet as a PNG file. None when Windows gives no drawing surface.
pub(super) fn draw(sheet: &Sheet) -> Option<Vec<u8>> {
    let face = face(&sheet.language);
    let title = Object(font(face, 28, FW_SEMIBOLD.0 as i32)?.into());
    let body = Object(font(face, 18, FW_NORMAL.0 as i32)?.into());
    let strong = Object(font(face, 18, FW_SEMIBOLD.0 as i32)?.into());
    // Declared after the fonts, so it is deleted first and they are free.
    let measured = Canvas::new(1, 1)?;
    let mut pen = Pen {
        dc: measured.dc(),
        draws: false,
        title: HFONT(title.0.0),
        body: HFONT(body.0.0),
        strong: HFONT(strong.0.0),
    };
    let height = pen.sheet(sheet);
    if !(1..=MAX_HEIGHT).contains(&height) {
        return None;
    }

    let canvas = Canvas::new(WIDTH, height)?;
    unsafe {
        SetBkMode(canvas.dc(), TRANSPARENT);
    }
    pen.dc = canvas.dc();
    pen.draws = true;
    pen.fill(PAPER, 0, 0, WIDTH, height);
    pen.sheet(sheet);
    unsafe {
        let _ = GdiFlush();
    }
    // BGRX to RGB: the drawing leaves no alpha.
    let rgb: Vec<u8> = canvas
        .pixels()
        .as_chunks::<4>()
        .0
        .iter()
        .flat_map(|[blue, green, red, _]| [*red, *green, *blue])
        .collect();
    super::encode(WIDTH as u32, height as u32, png::ColorType::Rgb, &rgb)
}
