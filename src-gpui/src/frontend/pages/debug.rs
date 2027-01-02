//! API debug tab: capture environment, rules, breakpoints and request composer.
//!
//! The tab is split into four sections on the left so that one screen does not
//! hold every active tool at once. Later issues fill the rules, breakpoint and
//! compose sections in place; the shared capture status strip and the pending
//! breakpoint banner stay above the sections.
use super::traffic::{address_of, error_key};
use super::*;
use crate::frontend::widgets::ButtonExt;
use gpui_kit::component::scroll::ScrollableElement;

/// The sections of the API debug tab, in display order.
pub(in crate::frontend) const DEBUG_SECTIONS: [&str; 4] =
    ["environment", "rules", "breakpoints", "compose"];

/// Maps a saved or requested network view to one of the three tabs.
pub(in crate::frontend) fn normalize_network_view(value: &str) -> &'static str {
    match value.trim().to_ascii_lowercase().as_str() {
        "traffic" => "traffic",
        "debug" => "debug",
        _ => "connections",
    }
}

/// Maps a saved or requested API debug section to a known section.
pub(in crate::frontend) fn normalize_debug_section(value: &str) -> &'static str {
    match value.trim().to_ascii_lowercase().as_str() {
        "rules" => "rules",
        "breakpoints" => "breakpoints",
        "compose" => "compose",
        _ => "environment",
    }
}

/// Requests currently stalled at a breakpoint, when the host reports them.
pub(in crate::frontend) fn pending_breakpoints(status: &Value) -> u64 {
    status["pendingBreakpoints"]
        .as_u64()
        .or_else(|| status["breakpointsPending"].as_u64())
        .or_else(|| status["pausedRequests"].as_u64())
        .unwrap_or(0)
}

/// Whether the host currently reports a paused capture.
pub(in crate::frontend) fn capture_paused(status: &Value) -> bool {
    boolean(status, "paused")
}

/// Whether the host offers pausing; older hosts omit the field and the control.
pub(in crate::frontend) fn capture_pause_supported(status: &Value) -> bool {
    status.get("paused").is_some() || boolean(status, "pauseSupported")
}

/// The locale key naming the current CA trust state shown in the status strip.
pub(in crate::frontend) fn ca_state_key(status: &Value) -> &'static str {
    match text(status, "caTrust") {
        "trusted" => "connections.traffic.captureStatus.caTrusted",
        "untrusted" => "connections.traffic.captureStatus.caUntrusted",
        "unknown" => "connections.traffic.captureStatus.caUnknown",
        _ => {
            if boolean(status, "caTrusted") {
                "connections.traffic.captureStatus.caTrusted"
            } else if status.get("caTrusted").is_none() || !boolean(status, "caReady") {
                "connections.traffic.captureStatus.caUnknown"
            } else {
                "connections.traffic.captureStatus.caUntrusted"
            }
        }
    }
}

impl Desktop {
    /// The thin capture strip above the traffic and API debug tabs: whether
    /// the proxy runs, where it listens, CA trust, the record count and a
    /// pause or pending breakpoint state. It wraps on narrow windows.
    pub(in crate::frontend) fn capture_status_strip(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let p = self.palette;
        let status = self.traffic_status.clone();
        let running = boolean(&status, "running");
        let address = if running {
            address_of(&status)
        } else {
            self.traffic_address(cx)
        };
        let count = status["count"].as_u64().unwrap_or(0);
        let paused = capture_paused(&status);
        let pending = pending_breakpoints(&status);
        let ca_key = ca_state_key(&status);
        let ca_trusted = ca_key == "connections.traffic.captureStatus.caTrusted";
        let ca_known = ca_key != "connections.traffic.captureStatus.caUnknown";
        let ca_color = if ca_trusted {
            p.network
        } else if ca_known {
            p.io
        } else {
            p.muted
        };
        let mut strip = div()
            .id("capture-status-strip")
            .flex_shrink_0()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_2()
            .px_3()
            .py_1p5()
            .border_b_1()
            .border_color(p.stroke)
            .role(Role::Group)
            .aria_label(label("connections.traffic.captureStatus.label"))
            .child(self.state_pill(
                label(if running {
                    "connections.traffic.captureStatus.running"
                } else {
                    "connections.traffic.captureStatus.stopped"
                }),
                if running { "ok" } else { "off" },
            ));
        if running {
            strip = strip.child(
                div()
                    .font_family(theme::mono_font(cx))
                    .text_size(theme::font(12.))
                    .text_color(p.ink)
                    .child(address.clone()),
            );
        } else if let Some(input) = self.forms.get("trafficPort").cloned() {
            strip = strip.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(5.))
                    .text_size(theme::font(12.))
                    .text_color(p.muted)
                    .child(div().child("127.0.0.1:"))
                    .child(div().w(px(72.)).child(self.text_field(
                        &input,
                        widgets::input(&input),
                        widgets::Field::Boxed,
                        label("connections.traffic.port").into(),
                        true,
                        window,
                        cx,
                    ))),
            );
        } else {
            strip = strip.child(
                div()
                    .font_family(theme::mono_font(cx))
                    .text_size(theme::font(12.))
                    .text_color(p.ink)
                    .child(address.clone()),
            );
        }
        strip = strip
            .child(
                self.btn_small(
                    "traffic-copy-address",
                    label("connections.traffic.copyAddress"),
                    Some("CopyIcon"),
                    widgets::Tone::Ghost,
                )
                .on_click(cx.listener(|this, _, window, cx| {
                    let address = this.traffic_address(cx);
                    this.act(
                        Action::Copy(address, "connections.copied.address"),
                        window,
                        cx,
                    );
                })),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(5.))
                    .text_size(theme::font(12.))
                    .text_color(ca_color)
                    .child(
                        theme::icon(
                            if ca_trusted {
                                "ShieldIcon"
                            } else {
                                "WarningIcon"
                            },
                            ca_color,
                        )
                        .size(px(13.))
                        .flex_shrink_0(),
                    )
                    .child(label(ca_key)),
            )
            .child(
                div()
                    .text_size(theme::font(12.))
                    .text_color(p.muted)
                    .child(tr!(
                        "connections.traffic.captureStatus.records",
                        count = count
                    )),
            );
        if paused {
            strip = strip.child(
                div()
                    .text_size(theme::font(12.))
                    .text_color(p.io)
                    .child(label("connections.traffic.captureStatus.paused")),
            );
        }
        if pending > 0 {
            strip = strip.child(
                div()
                    .text_size(theme::font(12.))
                    .text_color(p.io)
                    .child(tr!(
                        "connections.traffic.captureStatus.pending",
                        count = pending
                    )),
            );
        }
        if status["dropped"].as_u64().unwrap_or(0) > 0 {
            strip = strip.child(
                div()
                    .text_size(theme::font(12.))
                    .text_color(p.io)
                    .child(tr!(
                        "connections.traffic.diagnosis.coverageLimit",
                        limit = status["max_rows"].as_u64().unwrap_or(400),
                        dropped = status["dropped"].as_u64().unwrap_or(0)
                    )),
            );
        }
        if running && let Some(requested) = status["fallbackFrom"].as_u64() {
            strip = strip.child(
                div()
                    .w_full()
                    .text_size(theme::font(12.))
                    .text_color(p.io)
                    .child(tr!(
                        "connections.traffic.portFallback",
                        requested = requested,
                        port = status["port"].as_u64().unwrap_or(0)
                    )),
            );
        }
        if let Some(error) = &self.traffic_error {
            strip = strip.child(
                div()
                    .w_full()
                    .text_size(theme::font(12.))
                    .text_color(p.danger)
                    .child(label(error_key(error))),
            );
        }
        strip.into_any_element()
    }

    /// The top banner while breakpoints hold requests, shown on every tab.
    pub(in crate::frontend) fn debug_pending_banner(&self) -> Option<AnyElement> {
        let pending = pending_breakpoints(&self.traffic_status);
        if pending == 0 {
            return None;
        }
        let p = self.palette;
        Some(
            div()
                .id("api-debug-pending-banner")
                .flex_shrink_0()
                .flex()
                .items_center()
                .gap_2()
                .px_3()
                .py_1p5()
                .border_b_1()
                .border_color(p.io.opacity(0.5))
                .bg(p.io.opacity(0.1))
                .text_size(theme::font(12.))
                .text_color(p.io)
                .role(Role::Group)
                .aria_label(label("connections.traffic.debug.breakpoints.title"))
                .child(theme::icon("WarningIcon", p.io).size(px(14.)))
                .child(div().min_w_0().flex_1().truncate().child(tr!(
                    "connections.traffic.debug.breakpoints.banner",
                    count = pending
                )))
                .into_any_element(),
        )
    }

    fn debug_section_placeholder(&self, title: &'static str, body: &'static str) -> AnyElement {
        let p = self.palette;
        div()
            .flex_1()
            .min_h_0()
            .overflow_y_scrollbar()
            .p_3()
            .flex()
            .flex_col()
            .gap_3()
            .child(
                div()
                    .font_weight(theme::LABEL_WEIGHT)
                    .text_size(theme::font(14.))
                    .text_color(p.ink)
                    .child(label(title)),
            )
            .child(
                div()
                    .max_w(px(640.))
                    .text_size(theme::font(12.))
                    .text_color(p.muted)
                    .child(label(body)),
            )
            .into_any_element()
    }

    fn debug_card(&self, title: String) -> Div {
        let p = self.palette;
        div()
            .flex()
            .flex_col()
            .gap_2()
            .p_3()
            .rounded(px(6.))
            .border_1()
            .border_color(p.stroke)
            .bg(p.layer)
            .child(
                div()
                    .font_weight(theme::LABEL_WEIGHT)
                    .text_size(theme::font(12.))
                    .text_color(p.ink)
                    .child(title),
            )
    }

    fn debug_environment_section(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let p = self.palette;
        let status = self.traffic_status.clone();
        let running = boolean(&status, "running");
        let address = if running {
            address_of(&status)
        } else {
            self.traffic_address(cx)
        };
        let paused = capture_paused(&status);
        let mut proxy = self.debug_card(label("connections.traffic.debug.environment.title"));
        let mut controls = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_2()
            .text_size(theme::font(12.))
            .text_color(p.muted);
        controls = controls
            .child(self.state_pill(
                label(if running {
                    "connections.traffic.running"
                } else {
                    "connections.traffic.stopped"
                }),
                if running { "ok" } else { "off" },
            ))
            .child(
                div()
                    .font_family(theme::mono_font(cx))
                    .text_color(p.ink)
                    .child(address.clone()),
            )
            .child(
                self.btn_small(
                    "debug-copy-address",
                    label("connections.traffic.copyAddress"),
                    Some("CopyIcon"),
                    widgets::Tone::Ghost,
                )
                .on_click(cx.listener(|this, _, window, cx| {
                    let address = this.traffic_address(cx);
                    this.act(
                        Action::Copy(address, "connections.copied.address"),
                        window,
                        cx,
                    );
                })),
            )
            .child(
                self.btn_small(
                    "debug-proxy-toggle",
                    label(if running {
                        "connections.traffic.stop"
                    } else {
                        "connections.traffic.start"
                    }),
                    Some(if running { "StopIcon" } else { "PlayIcon" }),
                    if running {
                        widgets::Tone::Plain
                    } else {
                        widgets::Tone::Accent
                    },
                )
                .inert(self.traffic_busy)
                .on_click(cx.listener(|this, _, window, cx| {
                    this.act(Action::Traffic("toggle".into(), Value::Null), window, cx);
                })),
            );
        if capture_pause_supported(&status) {
            controls = controls.child(
                self.btn_small(
                    "debug-proxy-pause",
                    label(if paused {
                        "connections.traffic.debug.environment.resume"
                    } else {
                        "connections.traffic.debug.environment.pause"
                    }),
                    Some(if paused { "PlayIcon" } else { "PauseIcon" }),
                    widgets::Tone::Plain,
                )
                .inert(self.traffic_busy)
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.act(
                        Action::Traffic(
                            if paused { "resume" } else { "pause" }.into(),
                            Value::Null,
                        ),
                        window,
                        cx,
                    );
                })),
            );
        }
        if !running && let Some(input) = self.forms.get("trafficPort").cloned() {
            controls = controls.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(5.))
                    .child(div().child(label("connections.traffic.debug.environment.port")))
                    .child(div().w(px(84.)).child(self.text_field(
                        &input,
                        widgets::input(&input),
                        widgets::Field::Boxed,
                        label("connections.traffic.port").into(),
                        true,
                        window,
                        cx,
                    ))),
            );
        }
        proxy = proxy.child(controls);
        proxy = proxy.child(
            div().flex().flex_wrap().items_center().gap_2().child(
                self.btn_small(
                    "debug-guide",
                    label("connections.traffic.debug.environment.guide"),
                    Some("InfoIcon"),
                    widgets::Tone::Ghost,
                )
                .on_click(cx.listener(|this, _, window, cx| {
                    this.act(Action::Traffic("guide".into(), Value::Null), window, cx);
                })),
            ),
        );
        let scope = self
            .debug_card(label("connections.traffic.debug.environment.scopeTitle"))
            .child(
                div()
                    .text_size(theme::font(12.))
                    .text_color(p.muted)
                    .child(label(
                        "connections.traffic.debug.environment.scopePlaceholder",
                    )),
            );
        let limits = self
            .debug_card(label("connections.traffic.debug.environment.limitsTitle"))
            .child(
                div()
                    .text_size(theme::font(12.))
                    .text_color(p.muted)
                    .child(label(
                        "connections.traffic.debug.environment.limitsPlaceholder",
                    )),
            );
        let guide = self.traffic_guide.then(|| {
            self.traffic_guide_panel(&address, running, boolean(&status, "caTrusted"), cx)
        });
        div()
            .id("api-debug-environment")
            .flex_1()
            .min_h_0()
            .overflow_y_scrollbar()
            .p_3()
            .flex()
            .flex_col()
            .gap_3()
            .child(
                div()
                    .font_weight(theme::LABEL_WEIGHT)
                    .text_size(theme::font(14.))
                    .text_color(p.ink)
                    .child(label("connections.traffic.debug.environment.title")),
            )
            .child(proxy)
            .child(scope)
            .child(limits)
            .when_some(guide, |d, guide| d.child(guide))
            .into_any_element()
    }

    fn debug_navigation(&self, active: &str, cx: &mut Context<Self>) -> AnyElement {
        let p = self.palette;
        let mut nav = div()
            .id("api-debug-navigation")
            .flex_shrink_0()
            .w(px(168.))
            .flex()
            .flex_col()
            .gap(px(2.))
            .p_2()
            .border_r_1()
            .border_color(p.stroke)
            .role(Role::Group)
            .aria_label(label("connections.traffic.debug.sectionsLabel"));
        for (index, section) in DEBUG_SECTIONS.iter().enumerate() {
            let selected = *section == active;
            let key = format!("connections.traffic.debug.section.{section}");
            let action = Action::Traffic("debugSection".into(), json!(section));
            nav = nav.child(
                gpui_kit::base::Button::new(("api-debug-section", index))
                    .h(px(30.))
                    .px(px(10.))
                    .rounded(px(4.))
                    .flex()
                    .items_center()
                    .text_size(theme::font(12.))
                    .when(selected, |b| {
                        b.bg(p.accent.opacity(0.14)).text_color(p.accent)
                    })
                    .when(!selected, |b| {
                        b.text_color(p.muted).hover(move |s| s.bg(p.hover))
                    })
                    .role(Role::Tab)
                    .aria_selected(selected)
                    .aria_label(label(&key))
                    .child(label(&key))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.act(action.clone(), window, cx);
                    })),
            );
        }
        nav.into_any_element()
    }

    /// The API debug tab: capture environment, rules, breakpoints and compose.
    pub(in crate::frontend) fn debug_view(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let p = self.palette;
        let section = normalize_debug_section(&self.debug_section).to_owned();
        let strip = self.capture_status_strip(window, cx);
        let banner = self.debug_pending_banner();
        let navigation = self.debug_navigation(&section, cx);
        let content = match section.as_str() {
            "rules" => self.debug_section_placeholder(
                "connections.traffic.debug.rules.title",
                "connections.traffic.debug.rules.placeholder",
            ),
            "breakpoints" => {
                let pending = pending_breakpoints(&self.traffic_status);
                let mut placeholder = self.debug_section_placeholder(
                    "connections.traffic.debug.breakpoints.title",
                    "connections.traffic.debug.breakpoints.placeholder",
                );
                if pending > 0 {
                    placeholder = div()
                        .flex_1()
                        .min_h_0()
                        .flex()
                        .flex_col()
                        .child(
                            div()
                                .px_3()
                                .py_2()
                                .text_size(theme::font(12.))
                                .text_color(p.io)
                                .child(tr!(
                                    "connections.traffic.debug.breakpoints.pending",
                                    count = pending
                                )),
                        )
                        .child(placeholder)
                        .into_any_element();
                }
                placeholder
            }
            "compose" => self.debug_section_placeholder(
                "connections.traffic.debug.compose.title",
                "connections.traffic.debug.compose.placeholder",
            ),
            _ => self.debug_environment_section(window, cx),
        };
        div()
            .flex_1()
            .min_h_0()
            .mx(px(12.))
            .flex()
            .flex_col()
            .border_1()
            .border_color(p.stroke)
            .rounded(px(8.))
            .overflow_hidden()
            .bg(p.layer)
            .child(strip)
            .when_some(banner, |d, banner| d.child(banner))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .child(navigation)
                    .child(div().flex_1().min_w_0().min_h_0().flex().child(content)),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::{
        ca_state_key, capture_pause_supported, capture_paused, normalize_debug_section,
        normalize_network_view, pending_breakpoints,
    };
    use serde_json::json;

    #[test]
    fn network_views_accept_three_tabs_and_fall_back_to_connections() {
        assert_eq!(normalize_network_view("connections"), "connections");
        assert_eq!(normalize_network_view("traffic"), "traffic");
        assert_eq!(normalize_network_view("debug"), "debug");
        assert_eq!(normalize_network_view(" DEBUG "), "debug");
        assert_eq!(normalize_network_view("bogus"), "connections");
        assert_eq!(normalize_network_view(""), "connections");
    }

    #[test]
    fn debug_sections_fall_back_to_capture_environment() {
        for section in ["environment", "rules", "breakpoints", "compose"] {
            assert_eq!(normalize_debug_section(section), section);
        }
        assert_eq!(normalize_debug_section(" Rules "), "rules");
        assert_eq!(normalize_debug_section("unknown"), "environment");
        assert_eq!(normalize_debug_section(""), "environment");
    }

    #[test]
    fn pending_breakpoints_and_pause_read_host_status() {
        assert_eq!(pending_breakpoints(&json!({})), 0);
        assert_eq!(pending_breakpoints(&json!({"pendingBreakpoints": 3})), 3);
        assert_eq!(pending_breakpoints(&json!({"breakpointsPending": 2})), 2);
        assert_eq!(pending_breakpoints(&json!({"pausedRequests": 1})), 1);
        assert!(capture_paused(&json!({"paused": true})));
        assert!(!capture_paused(&json!({"paused": false})));
        assert!(!capture_pause_supported(&json!({})));
        assert!(capture_pause_supported(&json!({"paused": false})));
        assert!(capture_pause_supported(&json!({"pauseSupported": true})));
    }

    #[test]
    fn ca_trust_state_reads_explicit_state_and_legacy_booleans() {
        assert_eq!(
            ca_state_key(&json!({"caTrust": "trusted", "caTrusted": true})),
            "connections.traffic.captureStatus.caTrusted"
        );
        assert_eq!(
            ca_state_key(&json!({"caTrust": "untrusted", "caTrusted": false})),
            "connections.traffic.captureStatus.caUntrusted"
        );
        assert_eq!(
            ca_state_key(&json!({"caTrust": "unknown", "caReady": true})),
            "connections.traffic.captureStatus.caUnknown"
        );
        assert_eq!(
            ca_state_key(&json!({"caTrusted": true, "caReady": true})),
            "connections.traffic.captureStatus.caTrusted"
        );
        assert_eq!(
            ca_state_key(&json!({"caTrusted": false, "caReady": true})),
            "connections.traffic.captureStatus.caUntrusted"
        );
        assert_eq!(
            ca_state_key(&json!({"caTrusted": false, "caReady": false})),
            "connections.traffic.captureStatus.caUnknown"
        );
    }
}
