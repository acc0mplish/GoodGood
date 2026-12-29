//! Says on a picture which computer it is of and when it was made: in a title
//! bar above it, which leaves the picture as it was, or as a watermark over it,
//! which cutting the picture does not take away.

use std::io::Cursor;

use serde::{Deserialize, Serialize};
use windows::Win32::Foundation::{RECT, SIZE};
use windows::Win32::Graphics::Gdi::{
    DRAW_TEXT_FORMAT, DT_CALCRECT, DT_EDITCONTROL, DT_NOPREFIX, DT_WORDBREAK, DrawTextW,
    FW_SEMIBOLD, GdiFlush, GetTextExtentPoint32W, SelectObject, SetBkMode, SetTextColor,
    TRANSPARENT, TextOutW,
};

use super::image::{Canvas, Object, color, face, slanted_font};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Style {
    #[default]
    TitleBar,
    Watermark,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mark {
    pub style: Style,
    /// The computer's name.
    pub host: String,
}

impl Mark {
    /// Of this computer. None when Windows does not tell its name.
    pub fn here(style: Style) -> Option<Self> {
        crate::audit::context::host_name().map(|host| Self { style, host })
    }
}

const BAR: [u8; 3] = [0x1f, 0x29, 0x37];
const BAR_TEXT: u32 = 0xffffff;
const PAD: i32 = 10;
/// Tenths of a degree the watermark climbs.
const SLANT: i32 = 200;
/// How much of the watermark covers what is under it, of 255.
const COVER: u32 = 30;
/// Characters of the watermark: an asset id has no limit of its own.
const LONGEST: usize = 120;
/// Where along the diagonal the watermark sits, as a share of the picture.
/// Three sparse marks say whose picture it is without covering the content.
const PLACES: [f32; 3] = [0.25, 0.5, 0.75];

struct Pixels {
    width: i32,
    height: i32,
    /// Three bytes each.
    rgb: Vec<u8>,
}

/// Only what `encode` wrote is read here.
fn decode(png: &[u8]) -> Option<Pixels> {
    let mut decoder = png::Decoder::new(Cursor::new(png));
    decoder.set_transformations(png::Transformations::normalize_to_color8());
    let mut reader = decoder.read_info().ok()?;
    let mut rgb = vec![0; reader.output_buffer_size()?];
    let frame = reader.next_frame(&mut rgb).ok()?;
    if frame.color_type != png::ColorType::Rgb {
        return None;
    }
    rgb.truncate(frame.buffer_size());
    Some(Pixels {
        width: frame.width.try_into().ok()?,
        height: frame.height.try_into().ok()?,
        rgb,
    })
}

/// The picture with `parts` on it. None when it cannot be drawn: a picture
/// without its mark must not pass for one with it.
pub(super) fn draw(png: &[u8], style: Style, parts: &[&str], language: &str) -> Option<Vec<u8>> {
    let mut pixels = decode(png)?;
    match style {
        Style::TitleBar => title_bar(&mut pixels, &parts.join("  |  "), language)?,
        Style::Watermark => watermark(&mut pixels, &parts.join(" · "), language)?,
    }
    super::encode(
        pixels.width as u32,
        pixels.height as u32,
        png::ColorType::Rgb,
        &pixels.rgb,
    )
}

fn title_bar(pixels: &mut Pixels, line: &str, language: &str) -> Option<()> {
    let size = (pixels.width / 60).clamp(14, 20);
    let font = Object(slanted_font(face(language), size, FW_SEMIBOLD.0 as i32, 0)?.into());
    let inner = pixels.width - 2 * PAD;
    let mut units: Vec<u16> = line.encode_utf16().collect();
    let format: DRAW_TEXT_FORMAT = DT_WORDBREAK | DT_EDITCONTROL | DT_NOPREFIX;
    let mut area = RECT {
        left: PAD,
        top: PAD,
        right: PAD + inner,
        bottom: PAD,
    };
    let measured = Canvas::new(1, 1)?;
    let height = unsafe {
        SelectObject(measured.dc(), font.0);
        DrawTextW(measured.dc(), &mut units, &mut area, format | DT_CALCRECT)
    };
    drop(measured);
    if height <= 0 {
        return None;
    }
    let bar = height + 2 * PAD;
    let canvas = Canvas::new(pixels.width, bar)?;
    area.right = PAD + inner;
    unsafe {
        SelectObject(canvas.dc(), font.0);
        SetBkMode(canvas.dc(), TRANSPARENT);
        SetTextColor(canvas.dc(), color(BAR_TEXT));
        DrawTextW(canvas.dc(), &mut units, &mut area, format);
        let _ = GdiFlush();
    }
    // White on black is how much of each pixel the letters cover.
    let mut rgb = Vec::with_capacity(pixels.rgb.len() + (pixels.width * bar * 3) as usize);
    for [covered, ..] in canvas.pixels().as_chunks::<4>().0 {
        rgb.extend(BAR.map(|under| mix(under, 255, u32::from(*covered))));
    }
    rgb.append(&mut pixels.rgb);
    pixels.rgb = rgb;
    pixels.height += bar;
    Some(())
}

fn watermark(pixels: &mut Pixels, line: &str, language: &str) -> Option<()> {
    let size = (pixels.width / 58).clamp(12, 20);
    let font = Object(slanted_font(face(language), size, FW_SEMIBOLD.0 as i32, SLANT)?.into());
    let units: Vec<u16> = line
        .chars()
        .take(LONGEST)
        .collect::<String>()
        .encode_utf16()
        .collect();
    let canvas = Canvas::new(pixels.width, pixels.height)?;
    let mut extent = SIZE::default();
    unsafe {
        SelectObject(canvas.dc(), font.0);
        SetBkMode(canvas.dc(), TRANSPARENT);
        SetTextColor(canvas.dc(), color(0xffffff));
        GetTextExtentPoint32W(canvas.dc(), &units, &mut extent)
            .ok()
            .ok()?;
    }
    if extent.cx <= 0 {
        return None;
    }
    // Three marks along the diagonal when there is room for them; a picture
    // too small for that gets one in the middle.
    let fits = pixels.width >= extent.cx * 2 + 2 * PAD && pixels.height >= extent.cy * 3;
    let places: &[f32] = if fits { &PLACES } else { &[0.5] };
    for share in places {
        let left = (share * pixels.width as f32 - extent.cx as f32 / 2.0).round() as i32;
        let top = (share * pixels.height as f32 - extent.cy as f32 / 2.0).round() as i32;
        unsafe {
            let _ = TextOutW(canvas.dc(), left, top, &units);
        }
    }
    unsafe {
        let _ = GdiFlush();
    }
    let covered = canvas.pixels().as_chunks::<4>().0;
    for (pixel, [covered, ..]) in pixels.rgb.as_chunks_mut::<3>().0.iter_mut().zip(covered) {
        if *covered == 0 {
            continue;
        }
        // Dark on light and light on dark.
        let light = pixel.iter().map(|one| u32::from(*one)).sum::<u32>() > 3 * 128;
        let ink = if light { 0x10 } else { 0xf0 };
        let share = u32::from(*covered) * COVER / 255;
        *pixel = pixel.map(|under| mix(under, ink, share));
    }
    Some(())
}

/// `share` of 255 of `over`, the rest of `under`.
fn mix(under: u8, over: u8, share: u32) -> u8 {
    ((u32::from(under) * (255 - share) + u32::from(over) * share) / 255) as u8
}

#[cfg(test)]
mod tests {
    use super::{Style, decode, draw};

    fn plain(width: u32, height: u32, shade: u8) -> Vec<u8> {
        let rgb = vec![shade; (width * height * 3) as usize];
        super::super::encode(width, height, png::ColorType::Rgb, &rgb).unwrap()
    }

    #[test]
    fn a_title_bar_leaves_the_picture_below_it_as_it_was() {
        let png = plain(400, 100, 200);
        let long = "A-VERY-LONG-ASSET-NAME ".repeat(6);
        let parts = ["SRV-EXAMPLE", "2026-01-01 00:00:00"];
        let short = decode(&draw(&png, Style::TitleBar, &parts, "en-US").unwrap()).unwrap();
        assert_eq!(short.width, 400);
        assert!(short.height > 100);
        let below = short.rgb.len() - 400 * 100 * 3;
        assert!(short.rgb[below..].iter().all(|byte| *byte == 200));
        assert!(short.rgb[..below].iter().any(|byte| *byte > 240));
        // What does not fit in a line gets another.
        let parts = ["SRV-EXAMPLE", long.trim()];
        let tall = decode(&draw(&png, Style::TitleBar, &parts, "en-US").unwrap()).unwrap();
        assert!(tall.height > short.height);
    }

    #[test]
    fn a_watermark_is_sparse_seen_on_light_and_dark_and_answers_both_corners() {
        for shade in [255, 128, 0] {
            let png = plain(900, 600, shade);
            let marked = draw(&png, Style::Watermark, &["SRV-EXAMPLE", "12:00"], "en-US");
            let marked = decode(&marked.unwrap()).unwrap();
            assert_eq!((marked.width, marked.height), (900, 600));
            let changed = |x: usize, y: usize| marked.rgb[(y * 900 + x) * 3].abs_diff(shade) > 8;
            // Three marks along the diagonal, no more and no fewer.
            let mut columns = vec![false; 900];
            let mut count = 0usize;
            for y in 0..600 {
                for (x, column) in columns.iter_mut().enumerate() {
                    if changed(x, y) {
                        *column = true;
                        count += 1;
                    }
                }
            }
            let mut groups = 0;
            let mut gap = 100;
            for found in columns {
                if found {
                    if gap > 8 {
                        groups += 1;
                    }
                    gap = 0;
                } else {
                    gap += 1;
                }
            }
            assert_eq!(groups, 3, "{shade}");
            // Sparse enough not to cover the content: under 2% of the picture.
            assert!(count * 50 < 900 * 600, "{shade} {count}");
            // The diagonal marks leave the opposite corners at rest.
            for y in 0..100 {
                for x in 800..900 {
                    assert!(!changed(x, y), "{shade} top right {x} {y}");
                }
            }
            for y in 500..600 {
                for x in 0..100 {
                    assert!(!changed(x, y), "{shade} bottom left {x} {y}");
                }
            }
        }
        // A picture too small for three marks gets one in the middle.
        let png = plain(300, 100, 128);
        let marked =
            decode(&draw(&png, Style::Watermark, &["SRV-EXAMPLE", "12:00"], "en-US").unwrap())
                .unwrap();
        let mut columns = vec![false; 300];
        for y in 0..100 {
            for (x, column) in columns.iter_mut().enumerate() {
                if marked.rgb[(y * 300 + x) * 3].abs_diff(128) > 8 {
                    *column = true;
                }
            }
        }
        let mut groups = 0;
        let mut gap = 100;
        for found in columns {
            if found {
                if gap > 8 {
                    groups += 1;
                }
                gap = 0;
            } else {
                gap += 1;
            }
        }
        assert_eq!(groups, 1);
    }
}
