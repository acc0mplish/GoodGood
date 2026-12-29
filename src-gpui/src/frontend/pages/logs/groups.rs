//! Grouped events, trend bars and the time bar.
use super::*;
use goodgood_core::event_log::list::{Bin, TREND};

const BAR_HEIGHT: f32 = 36.;
const GROUP_ROW_HEIGHT: f32 = 44.;
const TREND_HEIGHT: f32 = 24.;
const BAR_GAP: f32 = 2.;
const TREND_GAP: f32 = 1.;

#[derive(Default)]
struct BarDrag {
    active: bool,
    start: f32,
    current: f32,
    hover: Option<usize>,
}

fn fraction(bounds: Bounds<Pixels>, x: Pixels) -> f32 {
    let width = f32::from(bounds.size.width);
    if width <= 0. {
        return 0.;
    }
    ((f32::from(x) - f32::from(bounds.left())) / width).clamp(0., 1.)
}

fn bin_at(x: f32, width: f32, count: usize) -> Option<usize> {
    if width <= 0. || count == 0 || !x.is_finite() || !width.is_finite() {
        return None;
    }
    let fraction = (f64::from(x) / f64::from(width)).clamp(0., 1.);
    Some(((fraction * count as f64).floor() as usize).min(count - 1))
}

fn bin_span(from: i64, to: i64, count: usize, index: usize) -> Option<(i64, i64)> {
    if count == 0 || index >= count {
        return None;
    }
    let span = to as i128 - from as i128;
    let at = |step: usize| (from as i128 + span * step as i128 / count as i128) as i64;
    Some((at(index), at(index + 1)))
}

fn draw_trend(bounds: Bounds<Pixels>, trend: &[u32], color: Hsla, window: &mut Window) {
    let width = f32::from(bounds.size.width);
    let height = f32::from(bounds.size.height);
    let count = trend.len();
    if width <= 0. || height <= 0. || count == 0 {
        return;
    }
    let max = trend.iter().copied().max().unwrap_or(0);
    if max == 0 {
        return;
    }
    let slot = width / count as f32;
    let bar = (slot - TREND_GAP).max(1.);
    for (index, &value) in trend.iter().enumerate() {
        if value == 0 {
            continue;
        }
        let h = (height * value as f32 / max as f32).max(1.);
        let x = slot * index as f32 + (slot - bar) / 2.;
        let rect = Bounds::new(
            bounds.origin + point(px(x), px(height - h)),
            size(px(bar), px(h)),
        );
        window.paint_quad(gpui_kit::fill(rect, color));
    }
}

fn trend_canvas(trend: [u32; TREND], color: Hsla) -> impl IntoElement {
    canvas(
        |_, _, _| {},
        move |bounds, _, window, _| draw_trend(bounds, &trend, color, window),
    )
    .w(px(GROUP_TREND_WIDTH))
    .h(px(TREND_HEIGHT))
    .flex_shrink_0()
}

fn draw_bars(
    bounds: Bounds<Pixels>,
    bins: &[Bin],
    p: &Palette,
    drag: Option<(f32, f32)>,
    window: &mut Window,
) {
    let width = f32::from(bounds.size.width);
    let height = f32::from(bounds.size.height);
    if width <= 0. || height <= 0. {
        return;
    }
    let count = bins.len();
    if count > 0 {
        let total = |bin: &Bin| bin.iter().map(|&value| u64::from(value)).sum::<u64>();
        let max = bins.iter().map(total).max().unwrap_or(0);
        if max > 0 {
            let slot = width / count as f32;
            let bar = (slot - BAR_GAP).max(1.);
            for (index, bin) in bins.iter().enumerate() {
                let [error, warning, other] = *bin;
                let x = slot * index as f32 + (slot - bar) / 2.;
                let mut y = height;
                for (value, color) in [(other, p.muted), (warning, p.caution), (error, p.danger)] {
                    if value == 0 {
                        continue;
                    }
                    let segment = height * value as f32 / max as f32;
                    y = (y - segment).max(0.);
                    let rect = Bounds::new(
                        bounds.origin + point(px(x), px(y)),
                        size(px(bar), px(segment)),
                    );
                    window.paint_quad(gpui_kit::fill(rect, color));
                }
            }
        }
    }
    if let Some((a, b)) = drag {
        let (low, high) = if a <= b { (a, b) } else { (b, a) };
        let low = low.clamp(0., 1.);
        let high = high.clamp(0., 1.);
        if high > low {
            let rect = Bounds::new(
                bounds.origin + point(px(width * low), px(0.)),
                size(px(width * (high - low)), px(height)),
            );
            window.paint_quad(gpui_kit::fill(rect, p.accent.opacity(0.25)));
        }
    }
}

fn zoom_from_drag(from: i64, to: i64, a: f32, b: f32) -> Option<(i64, i64)> {
    model::drag_range(from, to, a, b)
}

fn bins_lit(bins: &[Bin]) -> bool {
    bins.iter().any(|bin| bin.iter().any(|&value| value > 0))
}

fn finish_drag(
    drag: &Entity<BarDrag>,
    owner: &WeakEntity<Desktop>,
    from: i64,
    to: i64,
    window: &mut Window,
    cx: &mut App,
) {
    let points = drag.update(cx, |drag, _| {
        if !drag.active {
            return None;
        }
        drag.active = false;
        Some((drag.start, drag.current))
    });
    let Some((a, b)) = points else {
        return;
    };
    let Some(range) = zoom_from_drag(from, to, a, b) else {
        return;
    };
    let Some(desktop) = owner.upgrade() else {
        return;
    };
    desktop.update(cx, |this, cx| {
        this.act(Action::Logs(LogsAction::Zoom(Some(range))), window, cx);
    });
}

pub(super) fn bars(this: &Desktop, window: &mut Window, cx: &mut Context<Desktop>) -> Option<Div> {
    let shown = &this.logs.shown;
    if !bins_lit(&shown.bins) {
        return None;
    }
    let bins = shown.bins.clone();
    let (from, to) = (shown.from, shown.to);
    let p = this.palette;
    let count = bins.len();
    let tip_bins = bins.clone();
    let paint_bins = bins;
    let drag = window.use_keyed_state("logs-bars-drag", cx, |_, _| BarDrag::default());
    let paint = drag.clone();
    let desktop = cx.entity().downgrade();
    let owner_id = cx.entity_id();
    let area = canvas(
        |bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::Normal),
        move |bounds, hitbox, window, cx| {
            let overlay = {
                let state = paint.read(cx);
                state.active.then_some((state.start, state.current))
            };
            draw_bars(bounds, &paint_bins, &p, overlay, window);
            let down = paint.clone();
            let down_hitbox = hitbox.clone();
            window.on_mouse_event(move |event: &MouseDownEvent, phase, window, cx| {
                if phase != DispatchPhase::Capture
                    || event.button != MouseButton::Left
                    || !down_hitbox.is_hovered(window)
                    || crate::frontend::menus::in_the_way(cx)
                {
                    return;
                }
                let at = fraction(bounds, event.position.x);
                down.update(cx, |drag, _| {
                    drag.active = true;
                    drag.start = at;
                    drag.current = at;
                    drag.hover = None;
                });
                cx.notify(owner_id);
            });
            let moving = paint.clone();
            let moving_owner = desktop.clone();
            window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
                if phase != DispatchPhase::Capture {
                    return;
                }
                if !moving.read(cx).active {
                    let hover = hitbox
                        .is_hovered(window)
                        .then(|| {
                            let x = f32::from(event.position.x - bounds.left());
                            bin_at(x, f32::from(bounds.size.width), count)
                        })
                        .flatten();
                    let changed = moving.update(cx, |drag, _| {
                        std::mem::replace(&mut drag.hover, hover) != hover
                    });
                    if changed {
                        cx.notify(owner_id);
                    }
                    return;
                }
                if event.pressed_button != Some(MouseButton::Left) {
                    finish_drag(&moving, &moving_owner, from, to, window, cx);
                    return;
                }
                let at = fraction(bounds, event.position.x);
                let changed = moving.update(cx, |drag, _| {
                    if drag.current == at {
                        return false;
                    }
                    drag.current = at;
                    true
                });
                if changed {
                    cx.notify(owner_id);
                }
            });
            let leaving = paint.clone();
            window.on_mouse_event(move |_: &MouseExitEvent, phase, _, cx| {
                if phase != DispatchPhase::Capture {
                    return;
                }
                let changed = leaving.update(cx, |drag, _| drag.hover.take().is_some());
                if changed {
                    cx.notify(owner_id);
                }
            });
            let up = paint.clone();
            let up_owner = desktop.clone();
            window.on_mouse_event(move |event: &MouseUpEvent, phase, window, cx| {
                if phase != DispatchPhase::Capture
                    || event.button != MouseButton::Left
                    || !up.read(cx).active
                {
                    return;
                }
                let at = fraction(bounds, event.position.x);
                up.update(cx, |drag, _| drag.current = at);
                finish_drag(&up, &up_owner, from, to, window, cx);
            });
        },
    )
    .size_full();
    let hover = {
        let state = drag.read(cx);
        if state.active || crate::frontend::menus::in_the_way(cx) || this.logs_dialog_open() {
            None
        } else {
            state.hover
        }
    };
    let zone = this.logs.zone;
    let tip = hover.and_then(|index| {
        let bin = tip_bins.get(index)?;
        let (start, end) = bin_span(from, to, count, index)?;
        Some((
            index,
            tr!(
                "logs.bar.tip",
                from = short_time(start, zone),
                to = short_time(end, zone),
                errors = theme::count(bin[0] as f64),
                warnings = theme::count(bin[1] as f64),
                others = theme::count(bin[2] as f64)
            ),
        ))
    });
    let mut track = div()
        .relative()
        .w_full()
        .h(px(BAR_HEIGHT))
        .cursor_crosshair()
        .child(area);
    if let Some((index, tip)) = tip {
        let center = (index as f32 + 0.5) / count.max(1) as f32;
        let tip = div()
            .absolute()
            .top(px(BAR_HEIGHT))
            .px(px(8.))
            .py(px(4.))
            .rounded(px(4.))
            .border_1()
            .border_color(p.stroke)
            .bg(widgets::solid(p.flyout))
            .whitespace_nowrap()
            .text_size(theme::font(11.))
            .text_color(p.ink)
            .child(tip);
        let tip = if center >= 0.5 {
            tip.right(relative((1.0 - center).clamp(0., 0.8)))
        } else {
            tip.left(relative(center.clamp(0., 0.8)))
        };
        track = track.child(deferred(tip));
    }
    Some(
        div()
            .flex_shrink_0()
            .flex()
            .flex_col()
            .mx(px(12.))
            .mt(px(8.))
            .child(track)
            .child(
                div()
                    .flex()
                    .justify_between()
                    .text_size(theme::font(11.))
                    .text_color(p.faint)
                    .child(short_time(from, zone))
                    .child(short_time(to, zone)),
            ),
    )
}

pub(super) fn list(this: &mut Desktop, window: &mut Window, cx: &mut Context<Desktop>) -> Div {
    let p = this.palette;
    let wide = window.viewport_size().width >= px(WIDE_MIN);
    let events = this.logs.events.clone();
    let rows = this.logs.shown.clone();
    let multi = multi_channel(this.logs.file.is_some(), &this.logs.channels, &rows);
    let chosen = this.logs.selected;
    let zone = this.logs.zone;
    let owner = cx.entity().downgrade();
    let base = this.logs.scroll.0.borrow().base_handle.clone();
    let list = uniform_list(
        "logs-groups",
        rows.groups.len(),
        move |range: Range<usize>, _, cx| {
            if let Some(entity) = owner.upgrade() {
                entity.update(cx, |this, _| this.logs_visible(range.clone()));
            }
            let tabular = theme::tabular();
            range
                .filter_map(|index| {
                    let group = rows.groups.get(index)?;
                    let event = events.get(group.newest)?;
                    let (glyph, color) = group_look(group, event, &p);
                    let (text, faint) = owner
                        .read_with(&*cx, |t, _| content(t, event))
                        .unwrap_or_default();
                    let channel = channel_name(&group.channel);
                    let channel = visible(&channel);
                    let provider = visible(&group.provider);
                    let source = if multi {
                        format!("{channel} · {provider}")
                    } else {
                        provider.into_owned()
                    };
                    let second = match group.subject.as_deref() {
                        Some(subject) => format!("{source} · {}", visible(subject)),
                        None => source,
                    };
                    let icon_cell = div()
                        .w(px(LEVEL_WIDTH))
                        .flex_shrink_0()
                        .flex()
                        .items_center()
                        .justify_center();
                    let first = div()
                        .min_w_0()
                        .truncate()
                        .when(faint, |d| d.text_color(p.faint))
                        .child(text);
                    let second = div()
                        .min_w_0()
                        .truncate()
                        .text_size(theme::font(11.))
                        .text_color(p.muted)
                        .child(second);
                    let content_cell = div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .justify_center()
                        .gap(px(2.))
                        .child(first)
                        .child(second);
                    let count_cell = div()
                        .w(px(GROUP_COUNT_WIDTH))
                        .flex_shrink_0()
                        .pr(px(12.))
                        .text_right()
                        .font_features(tabular.clone())
                        .child(theme::count(group.count as f64));
                    let trend_cell = trend_canvas(group.trend, color);
                    let last_cell = div()
                        .w(px(TIME_WIDTH))
                        .flex_shrink_0()
                        .min_w_0()
                        .truncate()
                        .text_color(p.muted)
                        .font_features(tabular.clone())
                        .child(short_time(group.last, zone));
                    let id_cell = div()
                        .w(px(ID_WIDTH))
                        .flex_shrink_0()
                        .min_w_0()
                        .truncate()
                        .text_right()
                        .text_color(p.muted)
                        .font_features(tabular.clone())
                        .child(group.id.to_string());
                    let selected = chosen == Some(index);
                    let click = owner.clone();
                    let (menu_owner, menu_provider, menu_id, menu_time) = (
                        owner.clone(),
                        group.provider.to_string(),
                        group.id,
                        group.last,
                    );
                    let mut row = div()
                        .id(("logs-group-row", index))
                        .w_full()
                        .role(Role::ListBoxOption)
                        .aria_selected(selected)
                        .h(px(GROUP_ROW_HEIGHT))
                        .flex()
                        .items_center()
                        .gap(px(CELL_GAP))
                        .px(px(10.));
                    row = row
                        .overflow_hidden()
                        .text_size(theme::font(12.))
                        .text_color(p.ink)
                        .cursor_pointer()
                        .when(selected, |row| row.bg(p.hover_strong))
                        .when(!selected, |row| row.hover(move |s| s.bg(p.hover)))
                        .on_click(move |event: &ClickEvent, window, cx| {
                            if let Some(view) = click.upgrade() {
                                view.update(cx, |this, cx| {
                                    let action = LogsAction::Select(Some(index));
                                    this.act(Action::Logs(action), window, cx);
                                    if event.click_count() >= 2 {
                                        let action = LogsAction::OpenGroup(index);
                                        this.act(Action::Logs(action), window, cx);
                                    }
                                });
                            }
                        })
                        .on_mouse_down(
                            MouseButton::Right,
                            move |mouse: &MouseDownEvent, window, cx| {
                                cx.stop_propagation();
                                if let Some(view) = menu_owner.upgrade() {
                                    let provider = menu_provider.clone();
                                    view.update(cx, |this, cx| {
                                        this.logs_open_row_menu(
                                            menu_id,
                                            provider,
                                            menu_time,
                                            Some(index),
                                            mouse.position,
                                            window,
                                            cx,
                                        )
                                    });
                                }
                            },
                        );
                    row = row
                        .child(icon_cell.child(icon(glyph, color).size(px(15.))))
                        .child(content_cell)
                        .child(count_cell);
                    if wide {
                        row = row.child(trend_cell);
                    }
                    Some(row.child(last_cell).child(id_cell))
                })
                .collect::<Vec<_>>()
        },
    )
    .size_full()
    .with_sizing_behavior(ListSizingBehavior::Auto)
    .track_scroll(&this.logs.scroll);
    div()
        .relative()
        .flex_1()
        .min_h_0()
        .child(list)
        .child(scrollbar::scrollbar("logs-scrollbar", &base, p.dark))
}

#[cfg(test)]
mod tests {
    use super::{bin_at, bin_span, bins_lit, zoom_from_drag};

    #[test]
    fn a_pointer_position_picks_the_bin_under_it() {
        assert_eq!(bin_at(0., 480., 48), Some(0));
        assert_eq!(bin_at(9.9, 480., 48), Some(0));
        assert_eq!(bin_at(10., 480., 48), Some(1));
        assert_eq!(bin_at(479., 480., 48), Some(47));
        assert_eq!(bin_at(480., 480., 48), Some(47));
        assert_eq!(bin_at(-5., 480., 48), Some(0));
        assert_eq!(bin_at(10., 0., 48), None);
        assert_eq!(bin_at(10., 480., 0), None);
        assert_eq!(bin_span(0, 1000, 10, 2), Some((200, 300)));
        assert_eq!(bin_span(0, 1000, 10, 10), None);
        assert_eq!(bin_span(0, 1000, 0, 0), None);
    }

    #[test]
    fn a_click_or_short_drag_changes_no_zoom() {
        assert_eq!(zoom_from_drag(0, 1000, 0.5, 0.5), None);
        assert_eq!(zoom_from_drag(0, 1000, 0.5, 0.504), None);
        assert_eq!(zoom_from_drag(0, 1000, 0.8, 0.2), Some((200, 800)));
    }

    #[test]
    fn all_zero_bins_draw_no_time_bar() {
        assert!(!bins_lit(&[]));
        assert!(!bins_lit(&[[0, 0, 0], [0, 0, 0]]));
        assert!(bins_lit(&[[0, 0, 0], [1, 0, 0]]));
        assert!(bins_lit(&[[0, 2, 0]]));
        assert!(bins_lit(&[[0, 0, 3]]));
    }
}
