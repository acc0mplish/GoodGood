//! The hundred dots: a 10 × 10 lattice whose dots draw a dot-matrix chart of
//! the last ten CPU samples: a column per sample, lit up to its load, every
//! dot of one size. Before the chart, the GG logo's wave plays (`wave`) and
//! fades into it.
//!
//! The dots never move. When a sample arrives every column takes the one of
//! its right neighbour and the newest enters at the right, so a sample keeps
//! its dots, their size and their colours all the way to the left.
//!
//! On the about page the page only reserves the room (`placeholder`); a layer
//! of its own above the desktop draws the intro and the dots (`HundredLayer`,
//! beside the chart layer and under the dialogs), so the intro's frames and
//! each new sample redraw that layer, not the page. The onboarding's first
//! step draws them in place (`hundred`).
use super::wave::{Logo, paint_logo};
use super::*;

/// The dots' size on the about page.
const ABOUT_SIZE: f32 = 72.;
/// The radius of every dot, of the pitch.
const EVEN: f32 = 0.34;
/// The opacity of an unlit dot.
const FAINT: f32 = 0.12;

/// The chart's columns, oldest (0) to newest (9), from `loads` (percent,
/// oldest first): the last ten loads as 0–1, None where a sample is unknown
/// or not taken yet.
fn columns(loads: impl DoubleEndedIterator<Item = Option<f64>>) -> [Option<f32>; 10] {
    let mut columns = [None; 10];
    for (column, load) in columns.iter_mut().rev().zip(loads.rev()) {
        *column = load.map(|load| (load as f32 / 100.).clamp(0., 1.));
    }
    columns
}

/// How a chart dot in `row` shows a column of `load` (0–1): its opacity and
/// how much of the tint it takes. A column is lit up to its load (at least
/// its bottom dot), the top dot solid, those under it half, those above
/// faint; an unknown column is faint throughout.
fn light(load: Option<f32>, row: usize) -> (f32, f32) {
    let Some(load) = load else {
        return (FAINT, 0.);
    };
    let lit = ((load * 10.).round() as usize).clamp(1, 10);
    // 1 for the bottom row.
    let height = 10 - row;
    if height == lit {
        (1., 1.)
    } else if height < lit {
        (0.5, 1.)
    } else {
        (FAINT, 0.)
    }
}

/// Whether a column of `load` takes the amber, as the tray and the charts do
/// from 80 %.
fn high(load: Option<f32>) -> bool {
    load.is_some_and(|load| load >= 0.8)
}

/// The chart of the last ten CPU samples, drawn `alpha` opaque.
#[derive(Clone, Copy)]
struct Chart {
    /// Oldest (0) to newest (9), see `columns`.
    columns: [Option<f32>; 10],
    /// The intro fades the chart in; 1 once it is over.
    alpha: f32,
    accent: Hsla,
    amber: Hsla,
    ink: Hsla,
}

impl Chart {
    fn new(desktop: &Desktop, alpha: f32) -> Self {
        let columns = desktop
            .timeline
            .samples
            .get("system.cpu")
            .map(|samples| columns(samples.iter().map(|(_, load)| *load)))
            .unwrap_or_default();
        Self {
            columns,
            alpha,
            accent: desktop.palette.accent,
            amber: desktop.palette.io,
            ink: desktop.palette.ink,
        }
    }

    fn paint(&self, bounds: Bounds<Pixels>, window: &mut Window) {
        if self.alpha <= 0. {
            return;
        }
        let pitch = bounds.size.width / 10.;
        let Self {
            accent, amber, ink, ..
        } = *self;
        // One dot of the lattice: how strong, how much of it takes a tint and
        // how much of that tint is amber.
        let mut dot = |column: usize, row: usize, alpha: f32, tinted: f32, warm: f32| {
            let radius = pitch * EVEN;
            let centre = point(
                bounds.origin.x + pitch * (column as f32 + 0.5),
                bounds.origin.y + pitch * (row as f32 + 0.5),
            );
            let rect = Bounds::new(
                point(centre.x - radius, centre.y - radius),
                size(radius * 2., radius * 2.),
            );
            let layers = [
                (ink, 1. - tinted),
                (accent, tinted * (1. - warm)),
                (amber, tinted * warm),
            ];
            for (colour, share) in layers {
                if share > 0. && alpha > 0. {
                    let fill = Hsla {
                        a: alpha * share,
                        ..colour
                    };
                    window.paint_quad(gpui_kit::fill(rect, fill).corner_radii(radius));
                }
            }
        };
        for row in 0..10 {
            for column in 0..10 {
                let load = self.columns[column];
                let (alpha, tinted) = light(load, row);
                let warm = if high(load) { 1. } else { 0. };
                dot(column, row, alpha * self.alpha, tinted, warm);
            }
        }
    }
}

/// The logo's frame as an element that fills its parent.
fn logo_canvas(image: Arc<RenderImage>) -> impl IntoElement {
    canvas(
        |_, _, _| {},
        move |bounds, _, window, _| paint_logo(bounds, window, image),
    )
    .size_full()
}

/// The dots drawn in place, `size` across, for the onboarding's first step.
/// The intro (the logo, then the chart) plays each time the step opens: `key`
/// keeps its state while the step is shown, and the chart then follows the
/// step's redraws.
pub(super) fn hundred(
    key: &'static str,
    size: f32,
    desktop: &Desktop,
    window: &mut Window,
    cx: &mut App,
) -> impl IntoElement + use<> {
    let logo = window.use_keyed_state(key, cx, |_, _| Logo::default());
    let pixels = (size * window.scale_factor()).round() as u32;
    let plan = logo.update(cx, |logo, cx| {
        if !logo.started() {
            logo.begin(pixels, cx);
        }
        logo.plan(window)
    });
    if plan.moving {
        window.request_animation_frame();
    }
    let chart = Chart::new(desktop, plan.chart);
    let mut dots = div().relative().size(px(size)).flex_shrink_0();
    if let Some((image, alpha)) = plan.logo {
        dots = dots.child(
            div()
                .absolute()
                .inset_0()
                .opacity(alpha)
                .child(logo_canvas(image)),
        );
    }
    dots.child(
        canvas(
            |_, _, _| {},
            move |bounds, _, window, _| chart.paint(bounds, window),
        )
        .absolute()
        .inset_0(),
    )
}

/// Where the about page left room for the dots, written as it lays out and
/// read by the layer that draws them.
#[derive(Default)]
pub(super) struct Place {
    /// The room, before the page's own movement (`Desktop::page_shift`).
    bounds: Option<Bounds<Pixels>>,
    /// What of the page shows (its scrolling clips it).
    mask: Option<ContentMask<Pixels>>,
    /// The page opening that laid it out (`Desktop::page_epoch`).
    epoch: Option<u64>,
    /// The intro of that opening.
    logo: Logo,
}

/// The room for the dots on the about page; a new opening of the page plays
/// the intro again.
pub(super) fn placeholder(place: Rc<RefCell<Place>>, epoch: u64) -> impl IntoElement {
    canvas(
        move |bounds, window, cx| {
            let mut place = place.borrow_mut();
            place.bounds = Some(bounds);
            place.mask = Some(window.content_mask());
            if place.epoch != Some(epoch) {
                // The previous opening's intro ends here and gives back its frames.
                place.logo.end(window);
                place.logo = Logo::default();
                place.epoch = Some(epoch);
                let pixels = (ABOUT_SIZE * window.scale_factor()).round() as u32;
                place.logo.begin(pixels, cx);
            }
        },
        |_, _, _, _| {},
    )
    .size(px(ABOUT_SIZE))
    .flex_shrink_0()
}

/// Runs `paint` over the room the about page left, moved with the page and
/// clipped to what of the page shows.
fn in_place(
    place: &Place,
    shift: Point<Pixels>,
    window: &mut Window,
    paint: impl FnOnce(Bounds<Pixels>, &mut Window),
) {
    let (Some(bounds), Some(mask)) = (place.bounds, place.mask) else {
        return;
    };
    let bounds = Bounds::new(bounds.origin + shift, bounds.size);
    let mask = ContentMask {
        bounds: Bounds::new(mask.bounds.origin + shift, mask.bounds.size),
    };
    window.with_content_mask(Some(mask), |window| paint(bounds, window));
}

/// Draws the about page's intro and dots above the desktop, where the page
/// left room. It renders with every frame of the window, so a new sample
/// (which redraws the status bar) reaches it without redrawing the page.
pub(super) struct HundredLayer {
    desktop: WeakEntity<Desktop>,
    place: Rc<RefCell<Place>>,
    shift: Rc<Cell<Point<Pixels>>>,
}

impl HundredLayer {
    pub(super) fn new(
        desktop: WeakEntity<Desktop>,
        place: Rc<RefCell<Place>>,
        shift: Rc<Cell<Point<Pixels>>>,
    ) -> Self {
        Self {
            desktop,
            place,
            shift,
        }
    }
}

impl Render for HundredLayer {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let layer = div().absolute().inset_0();
        let Some(desktop) = self.desktop.upgrade() else {
            return layer;
        };
        let desktop = desktop.read(cx);
        let plan = {
            let mut place = self.place.borrow_mut();
            // Only while the about page that left the room is the one shown.
            let showing = desktop.page == "about"
                && place.epoch == Some(desktop.page_epoch)
                && place.logo.started();
            if !showing {
                place.logo.end(window);
                return layer;
            }
            place.logo.plan(window)
        };
        if plan.moving {
            window.request_animation_frame();
        }
        let chart = Chart::new(desktop, plan.chart);
        let mut layer = layer;
        if let Some((image, alpha)) = plan.logo {
            let (place, shift) = (self.place.clone(), self.shift.clone());
            layer = layer.child(
                div().absolute().inset_0().opacity(alpha).child(
                    canvas(
                        |_, _, _| {},
                        move |_, _, window, _| {
                            let place = place.borrow();
                            in_place(&place, shift.get(), window, |bounds, window| {
                                paint_logo(bounds, window, image)
                            });
                        },
                    )
                    .size_full(),
                ),
            );
        }
        let (place, shift) = (self.place.clone(), self.shift.clone());
        layer.child(
            canvas(
                |_, _, _| {},
                move |_, _, window, _| {
                    let place = place.borrow();
                    in_place(&place, shift.get(), window, |bounds, window| {
                        chart.paint(bounds, window)
                    });
                },
            )
            .absolute()
            .inset_0(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::{FAINT, columns, high, light};

    #[test]
    fn each_sample_keeps_its_column_until_the_next_one_moves_it_left() {
        let loads = |count: usize| (0..count).map(|n| Some(n as f64 * 5.));
        // The newest at the right, the ten last ones only.
        let full = columns(loads(14));
        assert_eq!(full[9], Some(0.65));
        assert_eq!(full[0], Some(0.2));
        // One sample later each load stands a column further left, unchanged.
        let next = columns(loads(15));
        assert_eq!(next[..9], full[1..]);
        // Unknown samples and those not taken yet stay unknown.
        let short = columns([Some(40.), None, Some(150.)].into_iter());
        assert_eq!(short[6..], [None, Some(0.4), None, Some(1.)]);
    }

    #[test]
    fn a_column_is_lit_up_to_its_load() {
        // 40 %: the fourth dot from the bottom (row 6) solid, half below,
        // faint above.
        assert_eq!(light(Some(0.4), 6), (1., 1.));
        assert_eq!(light(Some(0.4), 9), (0.5, 1.));
        assert_eq!(light(Some(0.4), 5), (FAINT, 0.));
        // Even an idle column lights its bottom dot; a full one its top.
        assert_eq!(light(Some(0.), 9), (1., 1.));
        assert_eq!(light(Some(1.), 0), (1., 1.));
        // Unknown: faint throughout, never amber.
        assert_eq!(light(None, 9), (FAINT, 0.));
        assert!(!high(None) && high(Some(0.8)) && !high(Some(0.79)));
    }
}
