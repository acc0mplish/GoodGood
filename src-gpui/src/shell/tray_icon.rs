//! The live tray icon, drawn at the size the shell asks for: the GG mark with
//! its columns lit by the recent CPU loads, a hundred dots lit by the current
//! load, or the load as a figure.
//!
//! The marks are laid out on whole pixels for 16, 20, 24 and 32 px (the
//! taskbar at 100–200 % scaling); other sizes take the layout that fills them
//! best, scaled by a whole factor and centred, so every dot stays sharp. A
//! figure comes from the system's text renderer (the `text` callback), which
//! returns its coverage.

/// How many recent loads a live icon keeps. The trend shows the newest
/// `SHOWN` of them.
use goodgood_core::thresholds::Tone;
pub(crate) const RECENT: usize = 6;

/// The trend's columns: one per recent load, the newest on the right.
const SHOWN: usize = 5;

/// What the icon shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Look {
    /// The GG mark with a column of lit dots per recent sample, lit up to its
    /// load, the newest on the right; the mark's dots show where no column
    /// is lit.
    Load,
    /// A hundred dots (twenty-five below 32 px) lit as far as the load.
    Share,
    /// The load as a figure over a thin bar.
    Number,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Spec {
    pub look: Look,
    /// CPU load in percent; none before the first sample.
    pub load: Option<u8>,
    /// A short figure for a number icon, up to four characters; none shows
    /// the load's digits.
    pub number: Option<[char; 4]>,
    pub number_len: usize,
    /// Draw the bar under a number icon's figure.
    pub bar: bool,
    /// The recent loads, oldest first, ending with `load`.
    pub recent: [Option<u8>; RECENT],
    /// The taskbar is light: dark glyphs on it.
    pub light: bool,
    /// A new version is ready.
    pub badge: bool,
    /// Percent from which samples turn amber and red.
    pub caution: u8,
    pub danger: u8,
}

/// Where a figure goes, in pixels: left, top, right, bottom.
pub(crate) type Rect = [f32; 4];

type Rgb = [f32; 3];

fn hex(value: u32) -> Rgb {
    [
        ((value >> 16) & 255) as f32 / 255.,
        ((value >> 8) & 255) as f32 / 255.,
        (value & 255) as f32 / 255.,
    ]
}

struct Colors {
    ink: Rgb,
    load: Rgb,
    high: Rgb,
    danger: Rgb,
    accent: Rgb,
}

/// The interface's colours for each taskbar: the glyph matches the system's
/// own icons, the figure's bar the CPU series, the marks' data and the badge
/// the accent.
fn colors(light: bool) -> Colors {
    if light {
        Colors {
            ink: hex(0x1a1a1a),
            load: hex(0x0a8bbd),
            high: hex(0xc27a00),
            danger: hex(0xc42b1c),
            accent: hex(0x0067c0),
        }
    } else {
        Colors {
            ink: hex(0xffffff),
            load: hex(0x46cff4),
            high: hex(0xf4b446),
            danger: hex(0xff6a5c),
            accent: hex(0x4cc2ff),
        }
    }
}

/// The severity of a sample under the configured icon thresholds.
fn level(load: u8, spec: &Spec) -> Tone {
    if load >= spec.danger {
        Tone::Danger
    } else if load >= spec.caution {
        Tone::Caution
    } else {
        Tone::Normal
    }
}

/// The data colour for a sample: the accent, amber at caution and red at
/// danger.
fn tint(load: u8, spec: &Spec, colors: &Colors) -> Rgb {
    match level(load, spec) {
        Tone::Normal => colors.accent,
        Tone::Caution => colors.high,
        Tone::Danger => colors.danger,
    }
}

/// Premultiplied RGBA, one pixel per entry.
struct Canvas {
    size: u32,
    pixels: Vec<[f32; 4]>,
}

impl Canvas {
    fn new(size: u32) -> Self {
        Self {
            size,
            pixels: vec![[0.; 4]; (size * size) as usize],
        }
    }

    /// Paints `color` at `alpha` over the canvas, weighted by `coverage` at
    /// each pixel's centre (and its index, for coverage given per pixel).
    fn fill(&mut self, color: Rgb, alpha: f32, coverage: impl Fn(f32, f32, usize) -> f32) {
        for (index, pixel) in self.pixels.iter_mut().enumerate() {
            let x = (index as u32 % self.size) as f32 + 0.5;
            let y = (index as u32 / self.size) as f32 + 0.5;
            let a = alpha * coverage(x, y, index).clamp(0., 1.);
            if a <= 0. {
                continue;
            }
            for channel in 0..3 {
                pixel[channel] = color[channel] * a + pixel[channel] * (1. - a);
            }
            pixel[3] = a + pixel[3] * (1. - a);
        }
    }

    /// Clears what `coverage` covers, as far as it covers it.
    fn erase(&mut self, coverage: impl Fn(f32, f32) -> f32) {
        for (index, pixel) in self.pixels.iter_mut().enumerate() {
            let x = (index as u32 % self.size) as f32 + 0.5;
            let y = (index as u32 / self.size) as f32 + 0.5;
            let keep = 1. - coverage(x, y).clamp(0., 1.);
            for channel in pixel.iter_mut() {
                *channel *= keep;
            }
        }
    }

    /// Straight RGBA bytes, as icons store them.
    fn rgba(&self) -> Vec<u8> {
        let mut bytes = Vec::with_capacity(self.pixels.len() * 4);
        for pixel in &self.pixels {
            let a = pixel[3];
            for channel in &pixel[..3] {
                let straight = if a > 0. { channel / a } else { 0. };
                bytes.push((straight.clamp(0., 1.) * 255.).round() as u8);
            }
            bytes.push((a.clamp(0., 1.) * 255.).round() as u8);
        }
        bytes
    }
}

/// How much of the pixel at (x, y) a disc covers.
fn disc(x: f32, y: f32, cx: f32, cy: f32, r: f32) -> f32 {
    (r + 0.5 - ((x - cx).powi(2) + (y - cy).powi(2)).sqrt()).clamp(0., 1.)
}

/// How much of the pixel at (x, y) a rounded rectangle covers.
fn rounded(x: f32, y: f32, rect: Rect, radius: f32) -> f32 {
    let [left, top, right, bottom] = rect;
    let (hw, hh) = ((right - left) / 2., (bottom - top) / 2.);
    let radius = radius.min(hw).min(hh).max(0.);
    let qx = (x - (left + hw)).abs() - (hw - radius);
    let qy = (y - (top + hh)).abs() - (hh - radius);
    let outside = (qx.max(0.).powi(2) + qy.max(0.).powi(2)).sqrt();
    let distance = outside + qx.max(qy).min(0.) - radius;
    (0.5 - distance).clamp(0., 1.)
}

/// A layout drawn for `size` pixels, placed on a larger icon: scaled by a
/// whole factor and centred on whole pixels.
#[derive(Clone, Copy)]
struct Place {
    scale: f32,
    offset: f32,
}

impl Place {
    /// Of `sizes` (the layouts' own), the one that fills `size` best, and how.
    fn fit(sizes: &[u32], size: u32) -> (usize, Place) {
        // Below the smallest layout (the shell never asks), that one, unscaled.
        let mut best = (0, u32::MAX, sizes[0], 1);
        for (index, &own) in sizes.iter().enumerate() {
            if own > size {
                continue;
            }
            let factor = size / own;
            let left = size - own * factor;
            // The least room left over; of equals, the layout made bigger.
            if (left, u32::MAX - own) < (best.1, u32::MAX - best.2) {
                best = (index, left, own, factor);
            }
        }
        let (index, left, _, factor) = best;
        let left = if left == u32::MAX { 0 } else { left };
        (
            index,
            Place {
                scale: factor as f32,
                offset: (left / 2) as f32,
            },
        )
    }

    fn at(self, value: f32) -> f32 {
        self.offset + value * self.scale
    }

    fn rect(self, left: f32, top: f32, side_x: f32, side_y: f32) -> Rect {
        [
            self.at(left),
            self.at(top),
            self.at(left + side_x),
            self.at(top + side_y),
        ]
    }
}

/// How many of `rows` dots a load lights: at least one once sampled.
fn lit(load: u8, rows: usize) -> usize {
    ((f32::from(load.min(100)) / 100. * rows as f32).round() as usize).clamp(1, rows)
}

/// The dot lattice at one size, shared by the Share and Load looks: a side
/// of five (each dot 4 %) up to 24 px, the full ten at 32.
struct Hundred {
    size: u32,
    side: usize,
    dot: f32,
    pitch: f32,
    origin: f32,
}

const HUNDREDS: [Hundred; 4] = [
    Hundred {
        size: 16,
        side: 5,
        dot: 2.,
        pitch: 3.,
        origin: 1.,
    },
    Hundred {
        size: 20,
        side: 5,
        dot: 2.,
        pitch: 4.,
        origin: 1.,
    },
    Hundred {
        size: 24,
        side: 5,
        dot: 2.,
        pitch: 5.,
        origin: 1.,
    },
    Hundred {
        size: 32,
        side: 10,
        dot: 2.,
        pitch: 3.,
        origin: 1.,
    },
];

/// The mark on a five-dot side: one G. Two G's do not read on five columns,
/// so the mark keeps to the one letter that does. Its top right dot stays
/// unlit by the mark, so the badge, which takes that dot, leaves the mark whole.
const MARK_FIVE: [&str; 5] = [".###.", "#....", "#.###", "#...#", ".###."];

/// The mark on the ten-dot lattice: the two G's, four columns each with two
/// empty columns between them.
const MARK_TEN: [&str; 10] = [
    "..........",
    ".##....##.",
    "#..#..#..#",
    "#.....#...",
    "#.##..#.##",
    "#..#..#..#",
    "#..#..#..#",
    "#..#..#..#",
    ".##....##.",
    "..........",
];

/// Whether the dot in `row`, `column` belongs to the mark the dots draw.
/// Anything outside the side is not part of it.
fn in_mark(side: usize, column: usize, row: usize) -> bool {
    let marks: &[&str] = match side {
        5 => &MARK_FIVE,
        10 => &MARK_TEN,
        _ => return false,
    };
    marks
        .get(row)
        .is_some_and(|line| line.as_bytes().get(column) == Some(&b'#'))
}

/// The hundred dots: lit from the bottom row up, left to right, as far as
/// the load; the rest in the taskbar's ink, the mark stronger.
fn hundred(canvas: &mut Canvas, spec: &Spec, colors: &Colors) {
    let sizes = HUNDREDS.map(|h| h.size);
    let (index, place) = Place::fit(&sizes, canvas.size);
    let h = &HUNDREDS[index];
    let total = h.side * h.side;
    let lit = spec
        .load
        .map(|load| (f32::from(load.min(100)) / 100. * total as f32).round() as usize)
        .unwrap_or(0);
    let color = spec.load.map(|load| tint(load, spec, colors));
    let corner = h.dot * place.scale / 4.;
    for row in 0..h.side {
        for column in 0..h.side {
            // The badge takes the top right dot's place.
            if spec.badge && row == 0 && column == h.side - 1 {
                continue;
            }
            let rect = place.rect(
                h.origin + column as f32 * h.pitch,
                h.origin + row as f32 * h.pitch,
                h.dot,
                h.dot,
            );
            let rank = (h.side - 1 - row) * h.side + column;
            let (paint, alpha) = match color {
                Some(color) if rank < lit => (color, 1.),
                _ if in_mark(h.side, column, row) => (colors.ink, 0.42),
                _ => (colors.ink, 0.2),
            };
            canvas.fill(paint, alpha, |x, y, _| rounded(x, y, rect, corner));
        }
    }
    if spec.badge {
        badge(canvas, h, place, colors, (h.dot * 0.9 + 0.6) * place.scale);
    }
}

/// The trend: the newest `SHOWN` loads, one column of the lattice each (two
/// at 32 px), lit from the bottom as far as the load. Where no column is lit,
/// the mark's dots show in the taskbar's ink, so the GG reads at rest.
fn trend(canvas: &mut Canvas, spec: &Spec, colors: &Colors) {
    let sizes = HUNDREDS.map(|h| h.size);
    let (index, place) = Place::fit(&sizes, canvas.size);
    let h = &HUNDREDS[index];
    let per = h.side / SHOWN;
    let shown = &spec.recent[RECENT - SHOWN..];
    for row in 0..h.side {
        for column in 0..h.side {
            // The badge takes the top right dot's place.
            if spec.badge && row == 0 && column == h.side - 1 {
                continue;
            }
            let rect = place.rect(
                h.origin + column as f32 * h.pitch,
                h.origin + row as f32 * h.pitch,
                h.dot,
                h.dot,
            );
            let up = h.side - 1 - row;
            let paint = match shown[column / per] {
                Some(load) if up < lit(load, h.side) => Some(tint(load, spec, colors)),
                _ if in_mark(h.side, column, row) => Some(colors.ink),
                _ => None,
            };
            if let Some(paint) = paint {
                canvas.fill(paint, 1., |x, y, _| {
                    rounded(x, y, rect, h.dot * place.scale / 4.)
                });
            }
        }
    }
    if spec.badge {
        // Inside the dot's place: the columns leave a one-pixel gap, and a
        // larger disc would tint the neighbouring dots.
        badge(canvas, h, place, colors, h.dot * 0.8 * place.scale);
    }
}

/// The update badge: an accent disc of radius `r` on the top right dot's place.
fn badge(canvas: &mut Canvas, h: &Hundred, place: Place, colors: &Colors, r: f32) {
    let centre = h.origin + (h.side - 1) as f32 * h.pitch + h.dot / 2.;
    let (cx, cy) = (place.at(centre), place.at(h.origin + h.dot / 2.));
    canvas.fill(colors.accent, 1., |x, y, _| disc(x, y, cx, cy, r));
}

/// The bar's place: whole pixels along the bottom, one pixel from the edges.
fn bar_rect(size: u32, thick: f32) -> Rect {
    let scale = size as f32 / 16.;
    let side = (1.5 * scale).floor().max(1.);
    let height = (thick * scale).round().max(2.);
    let bottom = size as f32 - (0.75 * scale).round().max(1.);
    [side, bottom - height, size as f32 - side, bottom]
}

fn bar(canvas: &mut Canvas, rect: Rect, load: Option<u8>, spec: &Spec, colors: &Colors) {
    let radius = (rect[3] - rect[1]) / 2.;
    canvas.fill(colors.ink, 0.22, |x, y, _| rounded(x, y, rect, radius));
    let Some(load) = load.filter(|load| *load > 0) else {
        return;
    };
    let tint = match level(load, spec) {
        Tone::Normal => colors.load,
        Tone::Caution => colors.high,
        Tone::Danger => colors.danger,
    };
    let end = rect[0] + (rect[2] - rect[0]) * f32::from(load.min(100)) / 100.;
    canvas.fill(tint, 1., |x, y, _| {
        rounded(x, y, [rect[0], rect[1], end, rect[3]], radius)
    });
}

/// Sets a figure in `font` pixels inside a rectangle and returns its
/// coverage, one byte per pixel of the icon, or none when it cannot.
pub(crate) type Text<'a> = dyn Fn(&str, Rect, f32) -> Option<Vec<u8>> + 'a;

/// The icon's straight RGBA pixels, `size` square.
pub(crate) fn render(spec: Spec, size: u32, text: &Text) -> Vec<u8> {
    let scale = size as f32 / 16.;
    let colors = colors(spec.light);
    let mut canvas = Canvas::new(size);
    match (spec.look, spec.load) {
        (Look::Share, _) => hundred(&mut canvas, &spec, &colors),
        // Before the first sample the figure has nothing to show: the mark does.
        (Look::Load, _) | (Look::Number, None) => trend(&mut canvas, &spec, &colors),
        (Look::Number, Some(load)) => {
            let load = load.min(100);
            let custom = spec.number.filter(|_| spec.number_len > 0);
            let digits = match custom {
                Some(chars) => chars[..spec.number_len.min(4)].iter().collect::<String>(),
                None => load.to_string(),
            };
            let room = if spec.badge { 11.6 } else { 16. };
            let narrow = custom.is_some() && spec.number_len > 2;
            let font = (if narrow || (custom.is_none() && digits.len() > 2) {
                8.
            } else {
                10.5
            }) * scale;
            let rect = bar_rect(size, 1.5);
            let area = if spec.bar {
                [0., 0., room * scale, rect[1] - 0.5 * scale]
            } else {
                [0., 0., size as f32, size as f32]
            };
            if let Some(coverage) = text(&digits, area, font)
                && coverage.len() == (size * size) as usize
            {
                let tint = if custom.is_some() {
                    colors.ink
                } else {
                    match level(load, &spec) {
                        Tone::Normal => colors.ink,
                        Tone::Caution => colors.high,
                        Tone::Danger => colors.danger,
                    }
                };
                canvas.fill(tint, 1., |_, _, index| f32::from(coverage[index]) / 255.);
            }
            if spec.bar {
                bar(&mut canvas, rect, Some(load), &spec, &colors);
            }
            if spec.badge {
                let (cx, cy) = (13.2 * scale, 3. * scale);
                canvas.erase(|x, y| disc(x, y, cx, cy, 3.7 * scale));
                canvas.fill(colors.accent, 1., |x, y, _| disc(x, y, cx, cy, 2.5 * scale));
            }
        }
    }
    canvas.rgba()
}

#[cfg(test)]
mod tests {
    use super::{
        HUNDREDS, Look, MARK_FIVE, MARK_TEN, RECENT, Rect, Spec, bar_rect, hex, in_mark, render,
    };

    fn none(_: &str, _: Rect, _: f32) -> Option<Vec<u8>> {
        None
    }

    fn pixel(rgba: &[u8], size: u32, x: u32, y: u32) -> [u8; 4] {
        let at = ((y * size + x) * 4) as usize;
        rgba[at..at + 4].try_into().unwrap()
    }

    fn rgb(value: u32) -> [u8; 3] {
        hex(value).map(|channel| (channel * 255.).round() as u8)
    }

    /// The same load for every recent sample.
    fn spec(look: Look, load: Option<u8>, light: bool) -> Spec {
        Spec {
            look,
            load,
            number: None,
            number_len: 0,
            bar: true,
            recent: [load; RECENT],
            light,
            badge: false,
            caution: 80,
            danger: 101,
        }
    }

    /// Pixels of exactly `color`, fully opaque.
    fn count(rgba: &[u8], color: [u8; 3]) -> usize {
        rgba.chunks(4)
            .filter(|p| p[3] == 255 && p[..3] == color)
            .count()
    }

    #[test]
    fn every_size_the_shell_asks_for_is_filled() {
        for size in [16, 20, 24, 28, 32, 40, 48] {
            let rgba = render(spec(Look::Share, Some(40), false), size, &none);
            assert_eq!(rgba.len(), (size * size * 4) as usize);
            let ink = rgba.chunks(4).map(|p| f32::from(p[3]) / 255.).sum::<f32>();
            assert!(ink > (size * size) as f32 / 16., "Share {size}: {ink}");
            // The trend at rest: the mark's 13 dots (32 at 32 px) and the
            // bottom dots, each at least 2 × 2 fully inked pixels.
            let rgba = render(spec(Look::Load, Some(0), false), size, &none);
            let inked = rgba.chunks(4).filter(|p| p[3] == 255).count();
            assert!(inked >= 13 * 4, "Load {size}: {inked}");
        }
    }

    #[test]
    fn the_lattice_is_centred_at_every_size() {
        // Whole-pixel layout: at full load the lattice fills the icon with the
        // same margin on both sides, to a pixel.
        for size in [16, 20, 24, 28, 32, 40, 48] {
            let rgba = render(spec(Look::Load, Some(100), false), size, &none);
            let (mut min_x, mut max_x, mut min_y, mut max_y) = (size, 0, size, 0);
            for y in 0..size {
                for x in 0..size {
                    if pixel(&rgba, size, x, y)[3] > 0 {
                        min_x = min_x.min(x);
                        max_x = max_x.max(x);
                        min_y = min_y.min(y);
                        max_y = max_y.max(y);
                    }
                }
            }
            let (left, right) = (min_x, size - 1 - max_x);
            let (top, bottom) = (min_y, size - 1 - max_y);
            assert!(left.abs_diff(right) <= 1, "{size} px: {left} / {right}");
            assert!(top.abs_diff(bottom) <= 1, "{size} px: {top} / {bottom}");
        }
    }

    #[test]
    fn the_columns_light_from_the_bottom_by_load() {
        // 16 px: columns of one dot each, centres at 2 + 3 × column, row.
        // The oldest recent load is not shown; the five newest are.
        let mut s = spec(Look::Load, Some(40), false);
        s.recent = [Some(100), Some(40), Some(0), Some(80), Some(100), Some(20)];
        let rgba = render(s, 16, &none);
        let at = |column: u32, row: u32| pixel(&rgba, 16, 2 + 3 * column, 2 + 3 * row);
        let accent = rgb(0x4cc2ff);
        let amber = rgb(0xf4b446);
        // Lit counts: 40 % → 2, idle → 1, 80 % → 4 (amber), 100 % → 5 (amber), 20 % → 1.
        for (column, lit, colour) in [
            (0, 2, accent),
            (1, 1, accent),
            (2, 4, amber),
            (3, 5, amber),
            (4, 1, accent),
        ] {
            for row in 0..5u32 {
                let up = 4 - row;
                let p = at(column, row);
                if up < lit {
                    assert_eq!(p[..3], colour, "column {column} row {row}");
                    assert_eq!(p[3], 255, "column {column} row {row}");
                } else {
                    assert_ne!(p[..3], colour, "column {column} row {row} is not lit");
                }
            }
        }
    }

    #[test]
    fn at_32_px_each_sample_spans_two_columns() {
        // Five samples over ten columns: columns 0 and 1 share the first load.
        let mut s = spec(Look::Load, None, false);
        s.recent = [None, Some(40), None, None, None, None];
        let rgba = render(s, 32, &none);
        let accent = rgb(0x4cc2ff);
        for column in [0u32, 1] {
            // Four dots lit from the bottom: rows 6 to 9 (centres at 2 + 3 × row).
            let lit = |row: u32| pixel(&rgba, 32, 2 + 3 * column, 2 + 3 * row)[..3] == accent;
            assert!((6..10).all(lit), "column {column}");
            assert!(!lit(5), "column {column}");
        }
    }

    #[test]
    fn the_mark_shows_in_the_taskbar_ink_where_no_column_is_lit() {
        // At 16 px the mark's dot at column 0, row 1 is in the G; column 1, row 1
        // is not. Before the first sample the mark stands alone.
        for (light, ink) in [(true, rgb(0x1a1a1a)), (false, rgb(0xffffff))] {
            let rgba = render(spec(Look::Load, None, light), 16, &none);
            assert_eq!(
                pixel(&rgba, 16, 2, 5),
                [ink[0], ink[1], ink[2], 255],
                "light={light}"
            );
            assert_eq!(pixel(&rgba, 16, 5, 5)[3], 0, "light={light}");
            // An idle sample lights only the bottom dot of its column; the mark
            // still shows above it.
            let idle = render(spec(Look::Load, Some(0), light), 16, &none);
            assert_eq!(pixel(&idle, 16, 2, 5), [ink[0], ink[1], ink[2], 255]);
            let accent = if light { 0x0067c0 } else { 0x4cc2ff };
            assert_eq!(pixel(&idle, 16, 2, 14)[..3], rgb(accent), "light={light}");
        }
    }

    #[test]
    fn the_badge_takes_only_the_top_right_dot() {
        // All samples at full load: the lattice is lit, the badge sits on the
        // top right dot's place and leaves its neighbours alone.
        let full = |badge| Spec {
            badge,
            ..spec(Look::Load, Some(100), false)
        };
        let plain = render(full(false), 16, &none);
        assert_eq!(pixel(&plain, 16, 14, 2)[..3], rgb(0xf4b446));
        let badged = render(full(true), 16, &none);
        assert_eq!(pixel(&badged, 16, 14, 2), [0x4c, 0xc2, 0xff, 255]);
        assert_eq!(pixel(&badged, 16, 11, 2)[..3], rgb(0xf4b446));
        assert_eq!(pixel(&badged, 16, 14, 5)[..3], rgb(0xf4b446));
    }

    #[test]
    fn the_badge_corner_is_never_part_of_the_mark() {
        for side in [5, 10] {
            assert!(!in_mark(side, side - 1, 0), "side {side}");
        }
    }

    #[test]
    fn the_badge_draws_on_every_look_size_and_theme() {
        for look in [Look::Load, Look::Share, Look::Number] {
            for size in [16, 20, 24, 28, 32, 40, 48] {
                for light in [false, true] {
                    let plain = render(spec(look, Some(50), light), size, &none);
                    let badged = render(
                        Spec {
                            badge: true,
                            ..spec(look, Some(50), light)
                        },
                        size,
                        &none,
                    );
                    assert_ne!(
                        plain, badged,
                        "{look:?} {size}px light={light} badge did not draw"
                    );
                }
            }
        }
    }

    #[test]
    fn the_dots_are_apart_and_inside_the_icon() {
        for h in &HUNDREDS {
            assert!(h.pitch - h.dot >= 1., "{}px: dots touch", h.size);
            let last = h.origin + (h.side - 1) as f32 * h.pitch + h.dot;
            assert!(last <= h.size as f32, "{}px: {last}", h.size);
        }
    }

    #[test]
    fn the_hundred_dots_light_as_far_as_the_load() {
        // At 16 px each of the 25 dots is 4 %: 48 % lights 12.
        let size = 16;
        let dots = |rgba: &[u8], color: [u8; 3]| count(rgba, color) / 4;
        let shown = render(spec(Look::Share, Some(48), false), size, &none);
        assert_eq!(dots(&shown, rgb(0x4cc2ff)), 12);
        let high = render(spec(Look::Share, Some(92), false), size, &none);
        assert_eq!(dots(&high, rgb(0xf4b446)), 23);
        // At 32 px the full hundred: one dot per percent.
        let full = render(spec(Look::Share, Some(37), false), 32, &none);
        assert_eq!(dots(&full, rgb(0x4cc2ff)), 37);
        // The danger threshold paints lit dots red instead of amber.
        let mut danger = spec(Look::Share, Some(92), false);
        danger.danger = 90;
        let danger = render(danger, size, &none);
        assert_eq!(dots(&danger, rgb(0xff6a5c)), 23);
        // Before the first sample only the mark and its ground show, nothing lit.
        let before = render(spec(Look::Share, None, false), size, &none);
        assert_eq!(dots(&before, rgb(0x4cc2ff)), 0);
        assert!(before.chunks(4).any(|p| p[3] > 0));
    }

    /// The mark's dots in a side's grid, as (column, row) pairs.
    fn marked(side: usize) -> Vec<(usize, usize)> {
        (0..side)
            .flat_map(|row| (0..side).map(move |column| (column, row)))
            .filter(|&(column, row)| in_mark(side, column, row))
            .collect()
    }

    #[test]
    fn the_mark_is_a_pattern_at_every_grid_size() {
        for hundred in &HUNDREDS {
            let side = hundred.side;
            let rows: &[&str] = if side == 5 { &MARK_FIVE } else { &MARK_TEN };
            assert_eq!(rows.len(), side, "{}px", hundred.size);
            assert!(
                rows.iter().all(|line| line.len() == side),
                "{}px",
                hundred.size
            );
            let dots = marked(side);
            let total = side * side;
            // Neither empty nor a block: the ground shows between the strokes.
            assert!(
                dots.len() * 5 > total && dots.len() * 3 < total * 2,
                "{}px: {} of {total}",
                hundred.size,
                dots.len()
            );
            // It reaches both edges of the grid rather than sitting in a corner.
            assert!(
                dots.iter().any(|&(column, _)| column == 0)
                    && dots.iter().any(|&(column, _)| column == side - 1),
                "{}px",
                hundred.size
            );
        }
    }

    #[test]
    fn the_two_letters_at_32_px_stay_apart() {
        let dots = marked(10);
        let left = dots.iter().any(|&(column, _)| column < 4);
        let right = dots.iter().any(|&(column, _)| column >= 6);
        let gap = dots.iter().all(|&(column, _)| !(4..6).contains(&column));
        assert!(left && right && gap);
    }

    #[test]
    fn dots_outside_a_grid_are_not_part_of_the_mark() {
        for side in [5, 10] {
            assert!(!in_mark(side, side, 0));
            assert!(!in_mark(side, 0, side));
        }
        assert!(!in_mark(7, 0, 0));
    }

    #[test]
    fn the_mark_is_drawn_stronger_than_the_ground() {
        // At 16 px the dot at column c, row r starts at 1 + 3c, 1 + 3r. Before
        // the first sample the mark is 42 % ink and the ground 20 %.
        let size = 16;
        let rgba = render(spec(Look::Share, None, false), size, &none);
        // Column 0, row 1 is in the mark; column 0, row 0 is not.
        assert_eq!(pixel(&rgba, size, 1, 4)[3], 107);
        assert_eq!(pixel(&rgba, size, 1, 1)[3], 51);
    }

    #[test]
    fn a_figure_is_set_from_the_text_coverage() {
        let size = 16;
        let asked = std::cell::RefCell::new(None);
        let text = |digits: &str, area: Rect, font: f32| {
            *asked.borrow_mut() = Some((digits.to_owned(), area, font));
            Some(vec![255; (size * size) as usize])
        };
        let rgba = render(spec(Look::Number, Some(7), false), size, &text);
        let (digits, area, _) = asked.borrow().clone().unwrap();
        assert_eq!(digits, "7");
        assert!(area[3] <= bar_rect(size, 1.5)[1]);
        assert_eq!(pixel(&rgba, size, 8, 2), [255, 255, 255, 255]);
        // Before the first sample there is no figure to set: the mark shows.
        let asked_before = asked.borrow().clone();
        let mark = render(spec(Look::Number, None, false), size, &text);
        assert_eq!(*asked.borrow(), asked_before);
        assert_eq!(mark, render(spec(Look::Load, None, false), size, &none));
    }

    #[test]
    fn a_number_icon_can_show_a_chosen_figure_without_its_load_bar() {
        let size = 16;
        let asked = std::cell::RefCell::new(None);
        let text = |digits: &str, area: Rect, _font: f32| {
            *asked.borrow_mut() = Some((digits.to_owned(), area));
            Some(vec![255; (size * size) as usize])
        };
        let mut spec = spec(Look::Number, Some(50), false);
        spec.number = Some(['7', '2', '°', ' ']);
        spec.number_len = 3;
        spec.bar = false;
        let rgba = render(spec, size, &text);
        let (digits, area) = asked.borrow().clone().unwrap();
        assert_eq!(digits, "72°");
        assert_eq!(area, [0., 0., size as f32, size as f32]);
        // The chosen figure fills the icon; the bar is not drawn below it.
        assert_eq!(pixel(&rgba, size, 8, 14), [255, 255, 255, 255]);
        let mut plain = spec;
        plain.number = None;
        plain.number_len = 0;
        plain.bar = true;
        let with_bar = render(plain, size, &text);
        assert_eq!(asked.borrow().as_ref().unwrap().0, "50");
        assert_ne!(with_bar, rgba);
    }
}
