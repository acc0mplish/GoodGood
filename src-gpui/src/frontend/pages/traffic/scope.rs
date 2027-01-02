//! Capture scope and TLS bypass editor shown above the traffic diagnosis.
use super::*;

impl Desktop {
    /// The capture scope and TLS bypass editor, shown while the page strip's
    /// scope button is open. The proxy keeps running when the settings are
    /// applied; new connections use the saved lists.
    pub(super) fn traffic_scope_editor(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !self.traffic_scope_open {
            return None;
        }
        let p = self.palette;
        let target_text = self
            .forms
            .get("trafficTargetHosts")
            .map(|input| input.read(cx).value().to_owned())
            .unwrap_or_default();
        let bypass_text = self
            .forms
            .get("trafficBypassHosts")
            .map(|input| input.read(cx).value().to_owned())
            .unwrap_or_default();
        let draft = super::super::super::traffic_scope::draft_scope(
            &self.traffic_scope_mode,
            &target_text,
            &bypass_text,
        );
        let overlaps = super::super::super::traffic_scope::overlap(&draft);
        let targeted = self.traffic_scope_mode == "targeted";
        let mode_button =
            |id: &'static str, key: &'static str, mode: &'static str, active: bool| {
                self.btn_small(
                    id,
                    label(key),
                    None,
                    if active {
                        widgets::Tone::Accent
                    } else {
                        widgets::Tone::Plain
                    },
                )
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.act(Action::Traffic("scopeMode".into(), json!(mode)), window, cx);
                }))
            };
        let mut body = div()
            .flex_shrink_0()
            .flex()
            .flex_col()
            .gap_2()
            .px_3()
            .py_2()
            .border_b_1()
            .border_color(p.stroke)
            .bg(p.control_face)
            .text_size(theme::font(12.));
        body = body.child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(
                    div()
                        .font_weight(theme::LABEL_WEIGHT)
                        .text_color(p.ink)
                        .child(label("connections.traffic.scope.title")),
                )
                .child(mode_button(
                    "traffic-scope-mode-all",
                    "connections.traffic.scope.modeAll",
                    "all",
                    !targeted,
                ))
                .child(mode_button(
                    "traffic-scope-mode-targeted",
                    "connections.traffic.scope.modeTargeted",
                    "targeted",
                    targeted,
                )),
        );
        body = body.child(
            div()
                .text_color(p.muted)
                .child(label("connections.traffic.scope.hint")),
        );
        if targeted {
            body = body.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .child(
                        div()
                            .text_color(p.ink)
                            .child(label("connections.traffic.scope.targetHosts")),
                    )
                    .child(
                        div().w_full().max_w(px(520.)).child(
                            self.forms
                                .get("trafficTargetHosts")
                                .map(|input| {
                                    self.text_field(
                                        input,
                                        widgets::input(input),
                                        widgets::Field::Boxed,
                                        label("connections.traffic.scope.targetHosts").into(),
                                        false,
                                        window,
                                        cx,
                                    )
                                })
                                .unwrap_or_else(|| div()),
                        ),
                    ),
            );
        }
        body = body.child(
            div()
                .flex()
                .flex_col()
                .gap(px(2.))
                .child(
                    div()
                        .text_color(p.ink)
                        .child(label("connections.traffic.scope.bypassHosts")),
                )
                .child(
                    div().w_full().max_w(px(520.)).child(
                        self.forms
                            .get("trafficBypassHosts")
                            .map(|input| {
                                self.text_field(
                                    input,
                                    widgets::input(input),
                                    widgets::Field::Boxed,
                                    label("connections.traffic.scope.bypassHosts").into(),
                                    false,
                                    window,
                                    cx,
                                )
                            })
                            .unwrap_or_else(|| div()),
                    ),
                ),
        );
        if !overlaps.is_empty() {
            body = body.child(
                div()
                    .flex()
                    .items_start()
                    .gap(px(5.))
                    .text_color(p.caution)
                    .child(theme::icon("WarningIcon", p.caution).size(px(13.)))
                    .child(tr!(
                        "connections.traffic.scope.overlapWarning",
                        hosts = overlaps.join(", ")
                    )),
            );
        }
        let apply = self
            .btn_small(
                "traffic-scope-apply",
                label("connections.traffic.scope.apply"),
                None,
                widgets::Tone::Accent,
            )
            .on_click(cx.listener(|this, _, window, cx| {
                this.act(
                    Action::Traffic("scopeApply".into(), Value::Null),
                    window,
                    cx,
                );
            }));
        let close = self
            .btn_small(
                "traffic-scope-close",
                label("connections.traffic.scope.close"),
                None,
                widgets::Tone::Ghost,
            )
            .on_click(cx.listener(|this, _, window, cx| {
                this.act(
                    Action::Traffic("scopeClose".into(), Value::Null),
                    window,
                    cx,
                );
            }));
        body = body.child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(apply)
                .child(close),
        );
        Some(body.into_any_element())
    }
}
