//! The GG logo's wave, drawn ahead of time for the intro of the hundred dots.
//!
//! `resources/web/goodgood-gg-wave.svg` animates the GG with SMIL, which the
//! native renderer does not play. Its keyframes are read once; each frame of
//! the loop is interpolated, written as a still SVG and rasterized on the
//! background executor when an opening begins. The intro then shows the frame
//! of its elapsed time and gives the frames back when it ends.
use super::*;
use std::{
    cell::RefCell,
    fmt::Write as _,
    sync::{Mutex, OnceLock},
};

/// The source, and the markers of its motion group, whose three paths the
/// frames animate.
const SOURCE: &str = include_str!("../../../resources/web/goodgood-gg-wave.svg");
const MOTION: &str = "<g class=\"motion\">";
const STILL: &str = "<g class=\"still\">";
/// The attribute that holds a path's shape, with its opening quote.
const SHAPE: &str = " d=\"";
/// The loop of the source in seconds; its keyframes are spaced evenly over it.
const LOOP: f32 = 3.2;
/// Frames per second of the intro.
const FPS: f32 = 30.;
/// The intro in milliseconds: the logo plays alone until `LOGO_END`, then
/// fades into the chart until `FADE_END`.
pub(super) const LOGO_END: f32 = 1200.;
pub(super) const FADE_END: f32 = 1800.;
/// The frames of the intro: one for each `1 / FPS` of it.
pub(super) const FRAMES: usize = 54;

/// The source split around its three shapes.
struct Wave {
    /// The root, title and gradients of the source, without its style sheet
    /// (the frames have no still group to hide).
    head: String,
    /// The motion group's text around the shapes: `pieces[i]` precedes shape
    /// `i`, and the last piece follows the last shape.
    pieces: Vec<String>,
    shapes: Vec<Keys>,
}

/// One shape's keyframes: the commands of its path (`M`, `L`, `Z`) and, for
/// each keyframe, the coordinates of its points in order.
struct Keys {
    commands: Vec<char>,
    frames: Vec<Vec<f32>>,
}

impl Keys {
    fn parse(values: &str) -> Option<Self> {
        let mut commands: Option<Vec<char>> = None;
        let mut frames = Vec::new();
        for keyframe in values.split(';') {
            let mut frame_commands = Vec::new();
            let mut numbers = Vec::new();
            for token in keyframe.split_whitespace() {
                let mut token = token;
                if let Some(letter) = token.chars().next().filter(char::is_ascii_alphabetic) {
                    frame_commands.push(letter);
                    token = &token[letter.len_utf8()..];
                }
                if !token.is_empty() {
                    numbers.push(token.parse::<f32>().ok()?);
                }
            }
            let expected = commands.get_or_insert_with(|| frame_commands.clone());
            if *expected != frame_commands {
                return None;
            }
            frames.push(numbers);
        }
        let commands = commands?;
        // Each `M` or `L` takes one point, `Z` none.
        let points = commands.iter().filter(|&&command| command != 'Z').count();
        if frames.len() < 2 || frames.iter().any(|frame| frame.len() != points * 2) {
            return None;
        }
        Some(Self { commands, frames })
    }

    /// The coordinates at `phase` seconds into the loop, interpolated linearly
    /// between the two keyframes around it.
    fn values(&self, phase: f32) -> Vec<f32> {
        let steps = (self.frames.len() - 1) as f32;
        let position = (phase / LOOP * steps).clamp(0., steps);
        let index = (position.floor() as usize).min(self.frames.len() - 2);
        let t = position - index as f32;
        self.frames[index]
            .iter()
            .zip(&self.frames[index + 1])
            .map(|(from, to)| from + (to - from) * t)
            .collect()
    }

    /// The path data at `phase` seconds into the loop.
    fn at(&self, phase: f32) -> String {
        let values = self.values(phase);
        let (points, _) = values.as_chunks::<2>();
        let mut points = points.iter();
        let mut path = String::new();
        for command in &self.commands {
            if !path.is_empty() {
                path.push(' ');
            }
            path.push(*command);
            if *command != 'Z' {
                let point = points.next().unwrap_or(&[0., 0.]);
                let _ = write!(path, "{:.4} {:.4}", point[0], point[1]);
            }
        }
        path
    }
}

impl Wave {
    /// The still SVG of the frame at `phase` seconds into the loop.
    fn svg(&self, phase: f32) -> String {
        let mut svg = self.head.clone();
        for (index, piece) in self.pieces.iter().enumerate() {
            svg.push_str(piece);
            if let Some(shape) = self.shapes.get(index) {
                svg.push_str(&shape.at(phase));
            }
        }
        svg.push_str("</svg>");
        svg
    }
}

/// The value of `name="…"` in `text`.
fn attribute<'a>(text: &'a str, name: &str) -> Option<&'a str> {
    let key = format!("{name}=\"");
    let start = text.find(&key)? + key.len();
    let length = text[start..].find('"')?;
    Some(&text[start..start + length])
}

fn parse(source: &str) -> Option<Wave> {
    let motion = source.find(MOTION)?;
    let still = source.find(STILL)?;
    let root = &source[..motion];
    let style = root.find("<style>")?;
    let style_end = style + root[style..].find("</style>")? + "</style>".len();
    let head = format!("{}{}", &root[..style], &root[style_end..]);
    let region = &source[motion..still];
    let mut pieces = vec![String::new()];
    let mut shapes = Vec::new();
    let mut cursor = 0;
    while let Some(found) = region[cursor..].find(SHAPE) {
        let value = cursor + found + SHAPE.len();
        let value_end = value + region[value..].find('"')?;
        let path_end = value_end + region[value_end..].find("</path>")?;
        // The animation sits inside the path, after the end of its tag.
        let tag_end = value_end + region[value_end..path_end].find('>')? + 1;
        let values = attribute(&region[tag_end..path_end], "values")?;
        pieces.last_mut()?.push_str(&region[cursor..value]);
        shapes.push(Keys::parse(values)?);
        // The closing quote and tag stay; the animation does not.
        pieces.push(region[value_end..tag_end].to_owned());
        cursor = path_end;
    }
    pieces.last_mut()?.push_str(&region[cursor..]);
    if shapes.len() != 3 {
        return None;
    }
    Some(Wave {
        head,
        pieces,
        shapes,
    })
}

/// The parsed source, or None when it does not have the expected structure.
fn parsed() -> Option<&'static Wave> {
    static WAVE: OnceLock<Option<Wave>> = OnceLock::new();
    WAVE.get_or_init(|| parse(SOURCE)).as_ref()
}

/// The frames of the intro, `pixels` across, rasterized here (on the
/// background executor). None when the source or any frame does not render.
fn render_frames(source: Arc<dyn AssetSource>, pixels: u32) -> Option<Vec<Arc<RenderImage>>> {
    let wave = parsed()?;
    let renderer = SvgRenderer::new(source);
    let side = DevicePixels(i32::try_from(pixels).ok()?);
    (0..FRAMES)
        .map(|index| {
            let svg = wave.svg(index as f32 / FPS);
            let parsed = renderer.parse_svg(svg.as_bytes()).ok()?;
            renderer
                .render_parsed(&parsed, SvgSize::ExactSize(size(side, side)))
                .ok()
        })
        .collect()
}

/// The frame shown `elapsed` ms into the intro.
fn frame_index(elapsed: f32) -> usize {
    ((elapsed.max(0.) * FPS / 1000.) as usize).min(FRAMES - 1)
}

/// The logo's and the chart's opacity `elapsed` ms into the intro.
fn fade(elapsed: f32) -> (f32, f32) {
    let t = ((elapsed - LOGO_END) / (FADE_END - LOGO_END)).clamp(0., 1.);
    let eased = theme::ease_out(t);
    (1. - eased, eased)
}

/// What the intro does at one moment.
#[derive(Debug, PartialEq)]
enum Step {
    /// Frames still rendering inside the logo's time: the room stays empty.
    Wait,
    /// The logo's time passed without frames, or they failed: the chart alone.
    Skip,
    /// The frame and the opacities of the logo and the chart.
    Play { index: usize, logo: f32, chart: f32 },
    /// The intro is over.
    End,
}

/// What the intro does `elapsed` ms in, given whether the frames are still
/// rendering (None), rendered (`Some(true)`) or failed (`Some(false)`).
fn step(elapsed: f32, rendered: Option<bool>) -> Step {
    match rendered {
        None if elapsed < LOGO_END => Step::Wait,
        None | Some(false) => Step::Skip,
        Some(true) if elapsed < FADE_END => {
            let (logo, chart) = fade(elapsed);
            Step::Play {
                index: frame_index(elapsed),
                logo,
                chart,
            }
        }
        Some(true) => Step::End,
    }
}

thread_local! {
    /// Frames whose intro ended after its window went away; the next intro
    /// gives them back to a window.
    static ORPHANS: RefCell<Vec<Arc<RenderImage>>> = const { RefCell::new(Vec::new()) };
}

/// The intro of one opening: its frames while they render and play.
#[derive(Default)]
pub(super) struct Logo {
    shown: Option<Instant>,
    state: State,
}

#[derive(Default)]
enum State {
    /// The intro has not begun.
    #[default]
    Idle,
    /// Rendering on the background; the slot takes the frames, or none when
    /// the render failed.
    Rendering(Arc<Mutex<Option<Vec<Arc<RenderImage>>>>>),
    /// Playing; the frames are given back when the intro ends.
    Playing(Vec<Arc<RenderImage>>),
    /// The chart alone: skipped, ended or without animation.
    Chart,
}

impl Drop for Logo {
    fn drop(&mut self) {
        if let State::Playing(frames) = std::mem::take(&mut self.state) {
            ORPHANS.with_borrow_mut(|orphans| orphans.extend(frames));
        }
    }
}

/// What the intro shows at one moment.
pub(super) struct Plan {
    /// The frame and its opacity, while the logo shows.
    pub(super) logo: Option<(Arc<RenderImage>, f32)>,
    /// The chart's opacity.
    pub(super) chart: f32,
    /// Whether the intro needs the next frame.
    pub(super) moving: bool,
}

impl Plan {
    fn chart() -> Self {
        Self {
            logo: None,
            chart: 1.,
            moving: false,
        }
    }

    fn waiting() -> Self {
        Self {
            logo: None,
            chart: 0.,
            moving: true,
        }
    }
}

impl Logo {
    /// Whether the intro has begun.
    pub(super) fn started(&self) -> bool {
        !matches!(self.state, State::Idle)
    }

    /// Begins the intro now, `pixels` across. The frames render on the
    /// background; with reduced animations the intro is the chart alone.
    pub(super) fn begin(&mut self, pixels: u32, cx: &App) {
        self.shown = Some(Instant::now());
        if cx.reduce_motion() {
            self.state = State::Chart;
            return;
        }
        let slot = Arc::new(Mutex::new(None));
        let target = slot.clone();
        let source = cx.asset_source().clone();
        cx.background_executor()
            .spawn(async move {
                let frames = render_frames(source, pixels).unwrap_or_else(|| {
                    goodgood_core::diagnostics::warn("goodgood logo frames", "render failed");
                    Vec::new()
                });
                if let Ok(mut slot) = target.lock() {
                    *slot = Some(frames);
                }
            })
            .detach();
        self.state = State::Rendering(slot);
    }

    /// The intro's frame and opacities at this moment.
    pub(super) fn plan(&mut self, window: &mut Window) -> Plan {
        release_orphans(window);
        if let State::Rendering(slot) = &self.state {
            let rendered = slot.lock().ok().and_then(|mut slot| slot.take());
            if let Some(frames) = rendered {
                self.state = if frames.is_empty() {
                    State::Chart
                } else {
                    State::Playing(frames)
                };
            }
        }
        let elapsed = self
            .shown
            .map_or(0., |shown| shown.elapsed().as_secs_f32() * 1000.);
        let rendered = match &self.state {
            State::Chart => return Plan::chart(),
            State::Playing(_) => Some(true),
            State::Idle | State::Rendering(_) => None,
        };
        match step(elapsed, rendered) {
            Step::Wait => Plan::waiting(),
            Step::Skip => {
                self.state = State::Chart;
                Plan::chart()
            }
            Step::Play { index, logo, chart } => match &self.state {
                State::Playing(frames) => Plan {
                    logo: frames.get(index).map(|frame| (frame.clone(), logo)),
                    chart,
                    moving: true,
                },
                _ => Plan::waiting(),
            },
            Step::End => {
                self.end(window);
                Plan::chart()
            }
        }
    }

    /// Ends the intro and gives its frames back to the window.
    pub(super) fn end(&mut self, window: &mut Window) {
        if let State::Playing(frames) = std::mem::replace(&mut self.state, State::Chart) {
            for frame in frames {
                let _ = window.drop_image(frame);
            }
        }
    }
}

/// Gives back the frames of intros that ended after their window went away.
fn release_orphans(window: &mut Window) {
    for frame in ORPHANS.with_borrow_mut(std::mem::take) {
        let _ = window.drop_image(frame);
    }
}

/// Paints one frame of the logo over `bounds`, on whole device pixels.
pub(super) fn paint_logo(bounds: Bounds<Pixels>, window: &mut Window, image: Arc<RenderImage>) {
    let origin = point(
        window.pixel_snap(bounds.origin.x),
        window.pixel_snap(bounds.origin.y),
    );
    let _ = window.paint_image(
        Bounds::new(origin, bounds.size),
        Bounds::new(origin, bounds.size),
        Corners::default(),
        image,
        0,
        false,
    );
}

#[cfg(test)]
mod tests {
    use super::{FADE_END, FPS, FRAMES, LOGO_END, LOOP, Step, fade, frame_index, parsed, step};
    use gpui_kit::AssetSource;
    use std::{sync::Arc, time::Instant};

    /// The keyframes of each shape: 33 of them, one structure each.
    #[test]
    fn the_keyframes_parse_to_one_structure_per_shape() {
        let wave = parsed().expect("the source parses");
        let points: Vec<usize> = wave
            .shapes
            .iter()
            .map(|shape| {
                assert_eq!(shape.frames.len(), 33);
                shape
                    .commands
                    .iter()
                    .filter(|&&command| command != 'Z')
                    .count()
            })
            .collect();
        assert_eq!(points, [318, 85, 73]);
        assert_eq!(wave.pieces.len(), 4);
    }

    /// At each keyframe's time the interpolation is the keyframe itself.
    #[test]
    fn the_interpolation_meets_the_keyframes() {
        let wave = parsed().expect("the source parses");
        for shape in &wave.shapes {
            for (index, keyframe) in shape.frames.iter().enumerate() {
                let phase = index as f32 * LOOP / 32.;
                for (value, expected) in shape.values(phase).iter().zip(keyframe) {
                    assert!((value - expected).abs() < 1e-3, "keyframe {index}");
                }
            }
        }
    }

    /// The loop closes: the last keyframe is the first, so the wave repeats
    /// without a jump.
    #[test]
    fn the_loop_closes_without_a_jump() {
        let wave = parsed().expect("the source parses");
        for shape in &wave.shapes {
            let first = &shape.frames[0];
            assert_eq!(&shape.frames[32], first);
            let end = shape.values(LOOP - 1e-4);
            for (value, expected) in end.iter().zip(first) {
                assert!((value - expected).abs() < 1e-2);
            }
        }
    }

    /// The frame SVG keeps the gradients and the clip of the motion group, and
    /// has no animation, style sheet or still group left.
    #[test]
    fn the_frame_keeps_the_motion_group_only() {
        let svg = parsed().expect("the source parses").svg(0.4);
        assert_eq!(svg.matches("<linearGradient").count(), 3);
        assert_eq!(svg.matches("<clipPath").count(), 1);
        assert!(svg.contains("clip-path=\"url(#motion-clip)\""));
        assert!(!svg.contains("<animate") && !svg.contains("<style") && !svg.contains("still"));
        assert!(svg.ends_with("</svg>"));
    }

    #[test]
    fn the_frame_follows_the_elapsed_time() {
        assert_eq!(frame_index(0.), 0);
        assert_eq!(frame_index(-5.), 0);
        assert_eq!(frame_index(1000. / FPS * 5. + 1.), 5);
        assert_eq!(frame_index(FADE_END), FRAMES - 1);
    }

    #[test]
    fn the_logo_fades_into_the_chart() {
        let close =
            |(a, b): (f32, f32), (c, d): (f32, f32)| (a - c).abs() < 1e-4 && (b - d).abs() < 1e-4;
        assert!(close(fade(0.), (1., 0.)));
        assert!(close(fade(LOGO_END), (1., 0.)));
        assert!(close(fade(FADE_END), (0., 1.)));
        let (logo, chart) = fade((LOGO_END + FADE_END) / 2.);
        assert!(logo > 0. && logo < 1. && chart > 0. && chart < 1.);
        assert!(fade(1400.).1 < fade(1600.).1);
    }

    /// A logo whose frames are not ready when its time ends is skipped for
    /// the chart; ready frames play and then end.
    #[test]
    fn a_logo_without_frames_at_its_end_is_skipped() {
        assert_eq!(step(0., None), Step::Wait);
        assert_eq!(step(LOGO_END - 1., None), Step::Wait);
        assert_eq!(step(LOGO_END, None), Step::Skip);
        assert_eq!(step(0., Some(false)), Step::Skip);
        assert_eq!(step(FADE_END, Some(true)), Step::End);
        match step(0., Some(true)) {
            Step::Play { index, logo, chart } => {
                assert_eq!(index, 0);
                assert!((logo - 1.).abs() < 1e-4 && chart.abs() < 1e-4);
            }
            other => panic!("expected a frame, got {other:?}"),
        }
    }

    /// Timing of the frames on this machine; prints only, asserts nothing.
    /// `cargo test -p goodgood --lib frame_timing -- --ignored --nocapture`
    #[test]
    #[ignore = "timing only"]
    fn frame_timing() {
        let source: Arc<dyn AssetSource> = Arc::new(());
        for (label, pixels) in [
            ("72 px at 100 %", 72),
            ("108 px at 150 %", 108),
            ("144 px at 200 %", 144),
        ] {
            let started = Instant::now();
            let frames = super::render_frames(source.clone(), pixels);
            let elapsed = started.elapsed();
            println!(
                "{label}: frames={} total_ms={:.1} per_frame_ms={:.2} bytes={}",
                frames.as_ref().map_or(0, Vec::len),
                elapsed.as_secs_f64() * 1000.,
                elapsed.as_secs_f64() * 1000. / FRAMES as f64,
                FRAMES * (pixels as usize) * (pixels as usize) * 4,
            );
        }
    }
}
