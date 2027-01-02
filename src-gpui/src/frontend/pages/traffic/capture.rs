//! Capture settings on the traffic page: history limit, clear on start and
//! the pause state hint.
use super::*;

pub(in crate::frontend) const MIN_CAPTURE_LIMIT: u64 = goodgood_app::traffic::CAPTURE_MIN as u64;
pub(in crate::frontend) const MAX_CAPTURE_LIMIT: u64 = goodgood_app::traffic::CAPTURE_MAX as u64;

/// Parses a typed capture row limit; only whole numbers inside the offered
/// range are accepted.
pub(in crate::frontend) fn parse_capture_limit(text: &str) -> Option<u64> {
    let parsed = text.trim().parse::<u64>().ok()?;
    (MIN_CAPTURE_LIMIT..=MAX_CAPTURE_LIMIT)
        .contains(&parsed)
        .then_some(parsed)
}

pub(in crate::frontend) fn capture_limit_from_settings(settings: &Value) -> u64 {
    settings["trafficCaptureLimit"]
        .as_u64()
        .filter(|limit| (MIN_CAPTURE_LIMIT..=MAX_CAPTURE_LIMIT).contains(limit))
        .unwrap_or(goodgood_app::traffic::CAPTURE_DEFAULT as u64)
}

pub(in crate::frontend) fn clear_on_start_from_settings(settings: &Value) -> bool {
    boolean(settings, "trafficClearOnStart")
}

impl Desktop {
    /// Capture settings editor shown under the traffic page strip: storage
    /// limit, clear-on-start and the effect of clearing while paused.
    pub(in crate::frontend::pages::traffic) fn traffic_capture_panel(
        &self,
        status: &Value,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let p = self.palette;
        let mut panel = div()
            .flex_shrink_0()
            .flex()
            .flex_col()
            .gap(px(5.))
            .px(px(10.))
            .py(px(6.))
            .border_b_1()
            .border_color(p.stroke)
            .bg(p.control_face)
            .text_size(theme::font(11.));
        let header = div()
            .flex()
            .items_center()
            .gap_2()
            .child(
                div()
                    .font_weight(theme::LABEL_WEIGHT)
                    .text_color(p.ink)
                    .child(label("connections.traffic.capture.title")),
            )
            .child(
                div()
                    .text_color(p.faint)
                    .child(label("connections.traffic.capture.limitHint")),
            );
        panel = panel.child(header);
        let mut row = div().flex().flex_wrap().items_center().gap_2();
        if let Some(input) = self.forms.get("trafficCaptureLimit").cloned() {
            row = row.child(
                div()
                    .text_color(p.muted)
                    .child(label("connections.traffic.capture.limit")),
            );
            row = row.child(div().w(px(84.)).child(self.text_field(
                &input,
                widgets::input(&input),
                widgets::Field::Boxed,
                label("connections.traffic.capture.limit").into(),
                false,
                window,
                cx,
            )));
        }
        row = row
            .child(
                self.btn_small(
                    "traffic-capture-clear-on-start",
                    label("connections.traffic.capture.clearOnStart"),
                    if self.traffic_clear_on_start_draft {
                        Some("CheckIcon")
                    } else {
                        None
                    },
                    if self.traffic_clear_on_start_draft {
                        widgets::Tone::Accent
                    } else {
                        widgets::Tone::Ghost
                    },
                )
                .on_click(cx.listener(|this, _, window, cx| {
                    this.act(
                        Action::Traffic("captureClearOnStart".into(), Value::Null),
                        window,
                        cx,
                    );
                })),
            )
            .child(
                self.btn_small(
                    "traffic-capture-apply",
                    label("connections.traffic.capture.apply"),
                    None,
                    widgets::Tone::Accent,
                )
                .on_click(cx.listener(|this, _, window, cx| {
                    this.act(
                        Action::Traffic("captureApply".into(), Value::Null),
                        window,
                        cx,
                    );
                })),
            )
            .child(
                self.btn_small(
                    "traffic-capture-close",
                    label("connections.traffic.capture.close"),
                    None,
                    widgets::Tone::Ghost,
                )
                .on_click(cx.listener(|this, _, window, cx| {
                    this.act(
                        Action::Traffic("captureClose".into(), Value::Null),
                        window,
                        cx,
                    );
                })),
            );
        panel = panel.child(row);
        if boolean(status, "paused") {
            panel = panel.child(
                div()
                    .text_color(p.io)
                    .child(label("connections.traffic.capture.pausedHint")),
            );
        }
        if let Some(error) = &self.traffic_error {
            panel = panel.child(
                div()
                    .text_color(p.danger)
                    .child(label(super::error_key(error))),
            );
        }
        panel.into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::{
        MAX_CAPTURE_LIMIT, MIN_CAPTURE_LIMIT, capture_limit_from_settings,
        clear_on_start_from_settings, parse_capture_limit,
    };
    use serde_json::json;

    #[::core::prelude::v1::test]
    fn capture_limit_accepts_only_the_offered_range() {
        assert_eq!(MIN_CAPTURE_LIMIT, 100);
        assert_eq!(MAX_CAPTURE_LIMIT, 10_000);
        assert_eq!(parse_capture_limit("100"), Some(100));
        assert_eq!(parse_capture_limit(" 400 "), Some(400));
        assert_eq!(parse_capture_limit("10000"), Some(10_000));
        assert_eq!(parse_capture_limit("99"), None);
        assert_eq!(parse_capture_limit("10001"), None);
        assert_eq!(parse_capture_limit(""), None);
        assert_eq!(parse_capture_limit("abc"), None);
        assert_eq!(parse_capture_limit("-400"), None);
    }

    #[::core::prelude::v1::test]
    fn capture_settings_fall_back_to_current_defaults() {
        let settings = json!({"trafficCaptureLimit": 1200, "trafficClearOnStart": true});
        assert_eq!(capture_limit_from_settings(&settings), 1200);
        assert!(clear_on_start_from_settings(&settings));
        let missing = json!({});
        assert_eq!(
            capture_limit_from_settings(&missing),
            goodgood_app::traffic::CAPTURE_DEFAULT as u64
        );
        assert!(!clear_on_start_from_settings(&missing));
        let bad = json!({"trafficCaptureLimit": 5, "trafficClearOnStart": "yes"});
        assert_eq!(
            capture_limit_from_settings(&bad),
            goodgood_app::traffic::CAPTURE_DEFAULT as u64
        );
        assert!(!clear_on_start_from_settings(&bad));
    }
}
