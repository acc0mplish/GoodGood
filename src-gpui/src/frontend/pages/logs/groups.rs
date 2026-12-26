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
}

fn fraction(bounds: Bounds<Pixels>, x: Pixels) -> f32 {
    let width = f32::from(bounds.size.width);
    if width <= 0. {
        return 0.;
    }
    ((f32::from(x) - f32::from(bounds.left())) / width).clamp(0., 1.)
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
    let drag = window.use_keyed_state("logs-bars-drag", cx, |_, _| BarDrag::default());
    let desktop = cx.entity().downgrade();
    let owner_id = cx.entity_id();
    let area = canvas(
        |bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::Normal),
        move |bounds, hitbox, window, cx| {
            let overlay = {
                let state = drag.read(cx);
                state.active.then_some((state.start, state.current))
            };
            draw_bars(bounds, &bins, &p, overlay, window);
            let down = drag.clone();
            window.on_mouse_event(move |event: &MouseDownEvent, phase, window, cx| {
                if phase != DispatchPhase::Capture
                    || event.button != MouseButton::Left
                    || !hitbox.is_hovered(window)
                    || crate::frontend::menus::in_the_way(cx)
                {
                    return;
                }
                let at = fraction(bounds, event.position.x);
                down.update(cx, |drag, _| {
                    drag.active = true;
                    drag.start = at;
                    drag.current = at;
                });
                cx.notify(owner_id);
            });
            let moving = drag.clone();
            let moving_owner = desktop.clone();
            window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
                if phase != DispatchPhase::Capture || !moving.read(cx).active {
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
            let up = drag.clone();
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
    Some(
        div()
            .flex_shrink_0()
            .flex()
            .flex_col()
            .mx(px(12.))
            .mt(px(8.))
            .child(
                div()
                    .relative()
                    .w_full()
                    .h(px(BAR_HEIGHT))
                    .cursor_crosshair()
                    .child(area),
            )
            .child(
                div()
                    .flex()
                    .justify_between()
                    .text_size(theme::font(11.))
                    .text_color(p.faint)
                    .child(short_time(from))
                    .child(short_time(to)),
            ),
    )
}

pub(super) fn list(this: &mut Desktop, window: &mut Window, cx: &mut Context<Desktop>) -> Div {
    let p = this.palette;
    let wide = window.viewport_size().width >= px(WIDE_MIN);
    let multi = this.logs.channels.len() > 1;
    let chosen = this.logs.selected;
    let events = this.logs.events.clone();
    let rows = this.logs.shown.clone();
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
                    let (glyph, color, _) = level_look(event, &p);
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
                        .items_center();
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
                        .child(short_time(group.last));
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
    use super::{bins_lit, zoom_from_drag};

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
