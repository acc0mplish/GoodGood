//! The GG logo of the about page and of the onboarding's first step. Its wave
//! plays in a loop (`wave`); with reduced animations the logo stays on its
//! first frame.
//!
//! On the about page the page only reserves the room (`placeholder`); a layer
//! of its own above the desktop draws the logo (`HundredLayer`, beside the
//! chart layer and under the dialogs), so each frame of the loop redraws that
//! layer, not the page. The onboarding's first step draws it in place
//! (`hundred`).
use super::wave::{Logo, paint_logo};
use super::*;

/// The logo's size on the about page.
const ABOUT_SIZE: f32 = 72.;

/// The logo's frame as an element that fills its parent.
fn logo_canvas(image: Arc<RenderImage>) -> impl IntoElement {
    canvas(
        |_, _, _| {},
        move |bounds, _, window, _| paint_logo(bounds, window, image),
    )
    .size_full()
}

/// The logo's size on the about page in device pixels.
fn about_pixels(window: &Window) -> u32 {
    (ABOUT_SIZE * window.scale_factor()).round() as u32
}

/// Whether the logo asks for its next frame: it moves, its page is shown, and
/// the main window is visible and not minimized. A hidden window gets no
/// frames, so the loop stops there and resumes at the next draw.
fn frame_requested(moving: bool, page_shown: bool, visible: bool, minimized: bool) -> bool {
    moving && page_shown && visible && !minimized
}

/// The main window's `(visible, minimized)`; a window that is not found
/// counts as hidden.
fn main_window(desktop: &Desktop) -> (bool, bool) {
    desktop
        .host
        .get_window("main")
        .map_or((false, false), |window| {
            (
                window.is_visible().unwrap_or(false),
                window.is_minimized().unwrap_or(false),
            )
        })
}

/// The logo drawn in place, `size` across, for the onboarding's first step.
/// The loop plays while the step is shown: `key` keeps its state while the
/// step is drawn.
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
        logo.plan(pixels, window, cx)
    });
    let (visible, minimized) = main_window(desktop);
    if frame_requested(plan.moving, true, visible, minimized) {
        window.request_animation_frame();
    }
    let mut logo_box = div().relative().size(px(size)).flex_shrink_0();
    if let Some(image) = plan.frame {
        logo_box = logo_box.child(div().absolute().inset_0().child(logo_canvas(image)));
    }
    logo_box
}

/// Where the about page left room for the logo, written as it lays out and
/// read by the layer that draws it.
#[derive(Default)]
pub(super) struct Place {
    /// The room, before the page's own movement (`Desktop::page_shift`).
    bounds: Option<Bounds<Pixels>>,
    /// What of the page shows (its scrolling clips it).
    mask: Option<ContentMask<Pixels>>,
    /// The page opening that laid it out (`Desktop::page_epoch`).
    epoch: Option<u64>,
    /// The logo of that opening.
    logo: Logo,
}

/// The room for the logo on the about page; a new opening of the page plays
/// the loop again from its first frame.
pub(super) fn placeholder(place: Rc<RefCell<Place>>, epoch: u64) -> impl IntoElement {
    canvas(
        move |bounds, window, cx| {
            let mut place = place.borrow_mut();
            place.bounds = Some(bounds);
            place.mask = Some(window.content_mask());
            if place.epoch != Some(epoch) {
                // The previous opening's logo ends here and gives back its frames.
                place.logo.end(window);
                place.logo = Logo::default();
                place.epoch = Some(epoch);
                place.logo.begin(about_pixels(window), cx);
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

/// Draws the about page's logo above the desktop, where the page left room.
/// Its frame request is made from its own render, so each loop frame
/// redraws this layer and not the page.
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
            place.logo.plan(about_pixels(window), window, cx)
        };
        let (visible, minimized) = main_window(desktop);
        if frame_requested(plan.moving, true, visible, minimized) {
            window.request_animation_frame();
        }
        let mut layer = layer;
        if let Some(image) = plan.frame {
            let (place, shift) = (self.place.clone(), self.shift.clone());
            layer = layer.child(
                div().absolute().inset_0().child(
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
        layer
    }
}

#[cfg(test)]
mod tests {
    use super::frame_requested;

    /// The logo asks for a frame only while it moves, its page is shown and
    /// the main window is visible and not minimized.
    #[test]
    fn a_hidden_page_or_window_asks_for_no_frame() {
        assert!(frame_requested(true, true, true, false));
        assert!(!frame_requested(false, true, true, false));
        assert!(!frame_requested(true, false, true, false));
        assert!(!frame_requested(true, true, false, false));
        assert!(!frame_requested(true, true, true, true));
    }
}
