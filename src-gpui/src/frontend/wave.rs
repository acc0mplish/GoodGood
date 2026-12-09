//! The GG logo's wave, drawn ahead of time for the about page and the
//! onboarding's first step, which play it in a loop.
//!
//! `resources/web/goodgood-gg-wave.svg` animates the GG with SMIL, which the
//! native renderer does not play. Its keyframes are read once; each frame of
//! the loop is interpolated, written as a still SVG and rasterized on the
//! background executor when an opening begins. The logo then shows the frame
//! of its elapsed time, wrapping at the end of the loop, and gives the frames
//! back when it is left.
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
/// Frames per second of the loop. The logo is drawn again at every frame of
/// the display; this is how often what it shows changes, so on a 165 Hz
/// display one frame lasts about 2.75 display frames rather than 5.5.
const FPS: f32 = 60.;
/// The frames of the loop: one for each `1 / FPS` of `LOOP`, so the frame
/// after the last is the first again.
pub(super) const FRAMES: usize = 192;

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

/// The first `count` frames of the loop, `pixels` across, rasterized here (on
/// the background executor). `first` receives the first frame as soon as it
/// renders. None when the source or a frame does not render.
fn render_frames(
    source: Arc<dyn AssetSource>,
    pixels: u32,
    count: usize,
    mut first: impl FnMut(Arc<RenderImage>),
) -> Option<Vec<Arc<RenderImage>>> {
    let wave = parsed()?;
    let renderer = SvgRenderer::new(source);
    let side = DevicePixels(i32::try_from(pixels).ok()?);
    let mut frames = Vec::with_capacity(count);
    for index in 0..count {
        let svg = wave.svg(index as f32 / FPS);
        let parsed = renderer.parse_svg(svg.as_bytes()).ok()?;
        let frame = renderer
            .render_parsed(&parsed, SvgSize::ExactSize(size(side, side)))
            .ok()?;
        if index == 0 {
            first(frame.clone());
        }
        frames.push(frame);
    }
    Some(frames)
}

/// The loop's frame `elapsed` into it. The loop starts again every `LOOP`
/// seconds, so the last frame is followed by the first.
fn loop_frame(elapsed: Duration) -> usize {
    let frames = elapsed.as_secs_f64() * f64::from(FPS);
    (frames as u64 % FRAMES as u64) as usize
}

/// Whether the logo moves: motion is on and every frame of the loop is
/// rendered. While the frames render, or under reduced motion (only the
/// first frame), the logo stays still.
fn moves(full: bool, rendered: usize) -> bool {
    full && rendered == FRAMES
}

thread_local! {
    /// Frames whose intro ended after its window went away; the next intro
    /// gives them back to a window.
    static ORPHANS: RefCell<Vec<Arc<RenderImage>>> = const { RefCell::new(Vec::new()) };
}

/// The logo of one opening: the loop while its frames render and play.
#[derive(Default)]
pub(super) struct Logo {
    /// The size the frames were begun at, in device pixels.
    pixels: u32,
    /// Whether the frames were begun with motion on.
    full: bool,
    state: State,
}

#[derive(Default)]
enum State {
    /// Not begun.
    #[default]
    Idle,
    /// Rendering on the background; `first` shows meanwhile.
    Rendering(Arc<Mutex<Progress>>),
    /// The loop, played from `since`; its frames are given back when the logo ends.
    Looping {
        frames: Vec<Arc<RenderImage>>,
        since: Instant,
    },
    /// One frame, still: under reduced motion, or when the loop did not render.
    Still(Arc<RenderImage>),
    /// Nothing to show: not even the first frame rendered.
    Blank,
}

/// What the background render has produced so far.
#[derive(Default)]
struct Progress {
    /// The first frame, as soon as it renders.
    first: Option<Arc<RenderImage>>,
    /// The frames, once the render is over; empty when it failed.
    done: Option<Vec<Arc<RenderImage>>>,
}

impl Drop for Logo {
    fn drop(&mut self) {
        let images = self.take_images();
        ORPHANS.with_borrow_mut(|orphans| orphans.extend(images));
    }
}

/// What the logo shows at one moment.
pub(super) struct Plan {
    /// The frame to paint, when there is one.
    pub(super) frame: Option<Arc<RenderImage>>,
    /// Whether the logo needs the next frame.
    pub(super) moving: bool,
}

/// The state once the render is over: the loop when it moves, else the first
/// frame, else nothing.
fn settled(full: bool, frames: Vec<Arc<RenderImage>>, first: Option<Arc<RenderImage>>) -> State {
    if moves(full, frames.len()) {
        return State::Looping {
            frames,
            since: Instant::now(),
        };
    }
    match first.or_else(|| frames.into_iter().next()) {
        Some(frame) => State::Still(frame),
        None => State::Blank,
    }
}

impl Logo {
    /// Whether the logo has begun.
    pub(super) fn started(&self) -> bool {
        !matches!(self.state, State::Idle)
    }

    /// Begins the logo now, `pixels` across. The frames render on the
    /// background; with reduced animations only the first one renders.
    pub(super) fn begin(&mut self, pixels: u32, cx: &App) {
        let full = !cx.reduce_motion();
        self.pixels = pixels;
        self.full = full;
        let progress = Arc::new(Mutex::new(Progress::default()));
        let target = progress.clone();
        let source = cx.asset_source().clone();
        let count = if full { FRAMES } else { 1 };
        cx.background_executor()
            .spawn(async move {
                let first_target = target.clone();
                let frames = render_frames(source, pixels, count, move |first| {
                    if let Ok(mut progress) = first_target.lock() {
                        progress.first = Some(first);
                    }
                })
                .unwrap_or_else(|| {
                    goodgood_core::diagnostics::warn("goodgood logo frames", "render failed");
                    Vec::new()
                });
                if let Ok(mut progress) = target.lock() {
                    progress.done = Some(frames);
                }
            })
            .detach();
        self.state = State::Rendering(progress);
    }

    /// The frame to show at this moment and whether the logo keeps moving.
    /// `pixels` is the size the logo should have now: a change of it or of
    /// the motion setting begins the logo again.
    pub(super) fn plan(&mut self, pixels: u32, window: &mut Window, cx: &App) -> Plan {
        release_orphans(window);
        if self.started() && (self.pixels != pixels || self.full == cx.reduce_motion()) {
            self.end(window);
            self.begin(pixels, cx);
        }
        if let State::Rendering(progress) = &self.state {
            let done = progress.lock().ok().and_then(|mut progress| {
                progress
                    .done
                    .take()
                    .map(|frames| (frames, progress.first.clone()))
            });
            if let Some((frames, first)) = done {
                self.state = settled(self.full, frames, first);
            }
        }
        match &self.state {
            State::Idle | State::Blank => Plan {
                frame: None,
                moving: false,
            },
            State::Rendering(progress) => Plan {
                frame: progress
                    .lock()
                    .ok()
                    .and_then(|progress| progress.first.clone()),
                moving: true,
            },
            State::Looping { frames, since } => Plan {
                frame: frames.get(loop_frame(since.elapsed())).cloned(),
                moving: true,
            },
            State::Still(frame) => Plan {
                frame: Some(frame.clone()),
                moving: false,
            },
        }
    }

    /// Takes the images the logo holds, leaving it idle.
    fn take_images(&mut self) -> Vec<Arc<RenderImage>> {
        match std::mem::take(&mut self.state) {
            State::Idle | State::Blank => Vec::new(),
            State::Rendering(progress) => {
                let progress = progress
                    .lock()
                    .map(|mut progress| std::mem::take(&mut *progress))
                    .unwrap_or_default();
                progress
                    .done
                    .unwrap_or_else(|| progress.first.into_iter().collect())
            }
            State::Looping { frames, .. } => frames,
            State::Still(frame) => vec![frame],
        }
    }

    /// Ends the logo and gives its images back to the window.
    pub(super) fn end(&mut self, window: &mut Window) {
        for image in self.take_images() {
            let _ = window.drop_image(image);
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
    use super::{FPS, FRAMES, LOOP, loop_frame, moves, parsed};
    use gpui_kit::AssetSource;
    use std::{
        sync::Arc,
        time::{Duration, Instant},
    };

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

    /// The loop's frame follows the elapsed time and wraps at each `LOOP`.
    #[test]
    fn the_loop_frame_follows_the_elapsed_time_and_wraps() {
        assert_eq!(loop_frame(Duration::ZERO), 0);
        // Halfway into the second frame, whenever the frame is.
        let second = Duration::from_secs_f32(1.5 / FPS);
        assert_eq!(loop_frame(second), 1);
        assert_eq!(loop_frame(Duration::from_millis(3199)), FRAMES - 1);
        assert_eq!(loop_frame(Duration::from_secs_f32(LOOP)), 0);
        let second_loop = Duration::from_secs_f32(LOOP * 5.) + second;
        assert_eq!(loop_frame(second_loop), 1);
        assert_eq!(loop_frame(Duration::from_secs(3600)), 0);
    }

    /// The frames cover exactly one loop, so the last one leads back to the
    /// first without a jump, as the keyframes do.
    #[test]
    fn the_frames_cover_one_loop() {
        assert!((FRAMES as f32 / FPS - LOOP).abs() < 1e-4);
    }

    /// The logo moves only with motion on and every frame rendered: a logo
    /// still rendering or under reduced motion stays still.
    #[test]
    fn the_logo_moves_only_when_every_frame_is_rendered() {
        assert!(moves(true, FRAMES));
        assert!(!moves(true, 0));
        assert!(!moves(true, 1));
        assert!(!moves(false, FRAMES));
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
            let frames = super::render_frames(source.clone(), pixels, FRAMES, |_| {});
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
