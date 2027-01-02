//! Server-sent event stream view for a `text/event-stream` exchange.
use super::*;

pub(in crate::frontend::pages::traffic) fn sse_end_key(reason: &str) -> &'static str {
    match reason {
        "completed" => "connections.traffic.sse.end.completed",
        "upstreamError" => "connections.traffic.sse.end.upstreamError",
        "clientClosed" => "connections.traffic.sse.end.clientClosed",
        "timeout" => "connections.traffic.sse.end.timeout",
        _ => "connections.traffic.sse.end.error",
    }
}

/// The event body shown in the SSE view: JSON formatted when requested and
/// when it parses, the raw text otherwise.
pub(in crate::frontend::pages::traffic) fn sse_body(item: &Value, pretty: bool) -> String {
    let data = text(item, "data");
    if pretty {
        pretty_json(data).unwrap_or_else(|| data.to_owned())
    } else {
        data.to_owned()
    }
}

pub(in crate::frontend::pages::traffic) fn sse_copy_text(item: &Value) -> String {
    text(item, "data").to_owned()
}

pub(in crate::frontend::pages::traffic) fn sse_clock(unix_ms: u64) -> String {
    let Ok(value) = time::OffsetDateTime::from_unix_timestamp((unix_ms / 1000) as i64) else {
        return String::new();
    };
    let offset = time::UtcOffset::local_offset_at(value).unwrap_or(time::UtcOffset::UTC);
    let value = value.to_offset(offset);
    format!(
        "{:02}:{:02}:{:02}.{:03}",
        value.hour(),
        value.minute(),
        value.second(),
        unix_ms % 1000
    )
}

/// Whether the exchange has a parsed SSE stream to show.
pub(in crate::frontend::pages::traffic) fn has_sse(detail: &Value) -> bool {
    detail.get("sse").is_some_and(Value::is_object)
}

fn sse_status_key(sse: &Value) -> &'static str {
    if boolean(sse, "streaming") {
        "connections.traffic.sse.streaming"
    } else {
        "connections.traffic.sse.ended"
    }
}

impl Desktop {
    /// The compact SSE summary shown under the exchange head.
    pub(in crate::frontend::pages::traffic) fn traffic_sse_summary_line(
        &self,
        sse: &Value,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let p = self.palette;
        let streaming = boolean(sse, "streaming");
        let status = if streaming {
            label(sse_status_key(sse))
        } else {
            label(sse_end_key(text(sse, "endReason")))
        };
        let status_color = if streaming {
            p.accent
        } else if text(sse, "endReason") == "completed" {
            p.network
        } else {
            p.danger
        };
        let events = sse["events"].as_u64().unwrap_or(0);
        let comments = sse["comments"].as_u64().unwrap_or(0);
        let first = sse["firstEventAt"].as_u64().map(sse_clock);
        let last = sse["lastActivityAt"].as_u64().map(sse_clock);
        let dropped = sse["dropped"].as_u64().unwrap_or(0);
        let remaining = sse["items"].as_array().map_or(0, Vec::len);
        let mut line = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(8.))
            .text_size(theme::font(11.))
            .font_family(theme::mono_font(cx))
            .text_color(p.muted)
            .child(div().text_color(status_color).child(status))
            .child(tr!("connections.traffic.sse.events", count = events))
            .child(tr!("connections.traffic.sse.comments", count = comments));
        line = line.child(match first {
            Some(time) => div().child(tr!("connections.traffic.sse.firstEvent", time = time)),
            None => div().child(label("connections.traffic.sse.noActivity")),
        });
        line = line.child(match last {
            Some(time) => div().child(tr!("connections.traffic.sse.lastActivity", time = time)),
            None => div().child(label("connections.traffic.sse.noActivity")),
        });
        if dropped > 0 {
            line = line.child(div().text_color(p.io).child(tr!(
                "connections.traffic.sse.truncated",
                remaining = remaining,
                dropped = dropped
            )));
        }
        line.into_any_element()
    }

    pub(in crate::frontend::pages::traffic) fn traffic_sse_tab(
        &self,
        detail: &Value,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(sse) = detail.get("sse").filter(|value| value.is_object()) else {
            return div()
                .text_color(self.palette.muted)
                .child(label("connections.traffic.sse.title"))
                .into_any_element();
        };
        self.traffic_sse_section(sse, cx)
    }

    /// The dedicated SSE view: events and comments in arrival order with
    /// timing, size, JSON formatting, copying and truncation notices.
    pub(in crate::frontend::pages::traffic) fn traffic_sse_section(
        &self,
        sse: &Value,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let p = self.palette;
        let mono = theme::mono_font(cx);
        let items: Vec<Value> = sse["items"].as_array().cloned().unwrap_or_default();
        let has_json = items
            .iter()
            .any(|item| pretty_json(text(item, "data")).is_some());
        let dropped = sse["dropped"].as_u64().unwrap_or(0);
        let remaining = items.len();
        let mut header = div().flex().flex_wrap().items_center().gap_2().child(
            div()
                .font_weight(theme::LABEL_WEIGHT)
                .text_color(p.muted)
                .child(label("connections.traffic.sse.title")),
        );
        if has_json {
            header = header.child(
                self.btn_small(
                    "traffic-sse-pretty",
                    label(if self.traffic_pretty {
                        "connections.traffic.bodyRaw"
                    } else {
                        "connections.traffic.bodyPretty"
                    }),
                    None,
                    widgets::Tone::Ghost,
                )
                .on_click(cx.listener(|this, _, window, cx| {
                    this.act(
                        Action::Traffic("pretty".into(), json!(!this.traffic_pretty)),
                        window,
                        cx,
                    );
                })),
            );
        }
        let mut section = div()
            .flex()
            .flex_col()
            .gap(px(6.))
            .child(header)
            .child(self.traffic_sse_summary_line(sse, cx));
        if dropped > 0 {
            section = section.child(
                div()
                    .text_size(theme::font(11.))
                    .text_color(p.io)
                    .child(tr!(
                        "connections.traffic.sse.truncated",
                        remaining = remaining,
                        dropped = dropped
                    )),
            );
        }
        if items.is_empty() {
            section = section.child(
                div()
                    .text_color(p.faint)
                    .child(label("connections.traffic.noBody")),
            );
        }
        for (index, item) in items.iter().enumerate() {
            let comment = text(&item, "kind") == "comment";
            let event = text(&item, "event");
            let data = text(&item, "data");
            let id = text(&item, "id");
            let retry = item["retry"].as_u64();
            let size = item["size"].as_u64().unwrap_or(0);
            let time = sse_clock(item["time"].as_u64().unwrap_or(0));
            let mut meta = div()
                .flex()
                .items_center()
                .gap_2()
                .font_family(mono.clone())
                .text_size(theme::font(11.))
                .child(
                    div()
                        .font_weight(theme::LABEL_WEIGHT)
                        .text_color(if comment { p.io } else { p.accent })
                        .child(if comment {
                            label("connections.traffic.sse.comment")
                        } else if event.is_empty() {
                            "event".to_owned()
                        } else {
                            event.to_owned()
                        }),
                )
                .child(div().text_color(p.faint).child(time))
                .child(
                    div()
                        .ml_auto()
                        .text_color(p.muted)
                        .child(theme::bytes(size as f64, false)),
                );
            if !id.is_empty() {
                meta = meta.child(div().text_color(p.muted).child(format!("id: {id}")));
            }
            if let Some(retry) = retry {
                meta = meta.child(div().text_color(p.muted).child(format!(
                    "{}: {retry}ms",
                    label("connections.traffic.sse.retry")
                )));
            }
            let copy_text = sse_copy_text(&item);
            let mut block = div()
                .id(("traffic-sse-item", index))
                .flex()
                .flex_col()
                .gap(px(4.))
                .p_2()
                .rounded(px(4.))
                .bg(p.control_face)
                .child(meta);
            if !copy_text.is_empty() {
                block = block.child(
                    div().flex().justify_end().child(
                        self.btn_small(
                            format!("traffic-sse-copy-{index}"),
                            label("common.edit.copy"),
                            Some("CopyIcon"),
                            widgets::Tone::Ghost,
                        )
                        .on_click(cx.listener(
                            move |this, _, window, cx| {
                                this.act(
                                    Action::Copy(copy_text.clone(), "connections.copied.sse"),
                                    window,
                                    cx,
                                );
                            },
                        )),
                    ),
                );
            }
            if data.is_empty() {
                block = block.child(
                    div()
                        .text_color(p.faint)
                        .child(label("connections.traffic.noBody")),
                );
            } else {
                let shown = sse_body(&item, self.traffic_pretty && !comment);
                let mut body = div()
                    .px_2()
                    .py_1p5()
                    .rounded(px(4.))
                    .bg(p.layer)
                    .font_family(mono.clone())
                    .min_w_0()
                    .whitespace_normal()
                    .text_color(if comment { p.muted } else { p.ink })
                    .child(shown);
                if boolean(&item, "truncated") {
                    body = body.child(
                        div()
                            .mt_1()
                            .text_color(p.faint)
                            .child(label("connections.traffic.sse.itemTruncated")),
                    );
                }
                block = block.child(body);
            }
            section = section.child(block);
        }
        section.into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::{sse_body, sse_clock, sse_copy_text, sse_end_key};
    use serde_json::json;

    #[::core::prelude::v1::test]
    fn event_body_formats_json_only_when_asked_and_copy_uses_data() {
        let item = json!({
            "kind": "event",
            "event": "token",
            "data": "{\"a\":1,\"b\":[2,3]}",
            "size": 30
        });
        assert_eq!(sse_body(&item, false), "{\"a\":1,\"b\":[2,3]}");
        assert!(sse_body(&item, true).contains("\n  \"a\": 1"));
        assert_eq!(sse_copy_text(&item), "{\"a\":1,\"b\":[2,3]}");

        let comment = json!({"kind": "comment", "data": "keep-alive"});
        assert_eq!(sse_body(&comment, true), "keep-alive");
        assert_eq!(sse_copy_text(&comment), "keep-alive");
    }

    #[::core::prelude::v1::test]
    fn end_reasons_map_to_visible_labels_and_clock_keeps_milliseconds() {
        assert_eq!(
            sse_end_key("completed"),
            "connections.traffic.sse.end.completed"
        );
        assert_eq!(
            sse_end_key("upstreamError"),
            "connections.traffic.sse.end.upstreamError"
        );
        assert_eq!(
            sse_end_key("clientClosed"),
            "connections.traffic.sse.end.clientClosed"
        );
        assert_eq!(
            sse_end_key("timeout"),
            "connections.traffic.sse.end.timeout"
        );
        assert_eq!(sse_end_key("other"), "connections.traffic.sse.end.error");
        let text = sse_clock(1_700_000_000_123);
        assert!(text.ends_with(".123"));
        assert_eq!(text.len(), 12);
        assert_eq!(sse_clock(0).len(), 12);
    }
}
