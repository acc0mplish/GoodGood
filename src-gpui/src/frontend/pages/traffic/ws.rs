//! WebSocket frame list: direction filter, paged loading, truncation notice
//! and binary frame preview.
use super::*;

/// Frames shown per page; "load earlier" reveals another page.
pub(in crate::frontend) const PAGE_SIZE: usize = 200;

pub(in crate::frontend) fn normalize_direction(value: &str) -> &'static str {
    match value.trim().to_ascii_lowercase().as_str() {
        "sent" | "send" => "sent",
        "received" | "recv" => "received",
        _ => "",
    }
}

pub(in crate::frontend) fn matches_direction(frame: &Value, direction: &str) -> bool {
    match normalize_direction(direction) {
        "sent" => text(frame, "direction") == "sent",
        "received" => text(frame, "direction") == "received",
        _ => true,
    }
}

fn ordinal(dropped: u64, index: usize) -> u64 {
    dropped.saturating_add(index as u64)
}

fn matching(frames: &[Value], dropped: u64, direction: &str) -> Vec<(usize, u64)> {
    frames
        .iter()
        .enumerate()
        .filter(|(_, frame)| matches_direction(frame, direction))
        .map(|(index, _)| (index, ordinal(dropped, index)))
        .collect()
}

/// The ordinal anchor of the newest `page` matching frames; 0 when the
/// exchange has no frames.
pub(in crate::frontend) fn latest_anchor(
    frames: &[Value],
    dropped: u64,
    direction: &str,
    page: usize,
) -> u64 {
    let matching = matching(frames, dropped, direction);
    let page = page.max(1);
    if matching.is_empty() {
        return 0;
    }
    if matching.len() <= page {
        return matching[0].1;
    }
    matching[matching.len() - page].1
}

/// The anchor that reveals up to `page` matching frames before `anchor`, or
/// `None` when no earlier frames remain.
pub(in crate::frontend) fn earlier_anchor(
    frames: &[Value],
    dropped: u64,
    direction: &str,
    anchor: u64,
    page: usize,
) -> Option<u64> {
    let earlier: Vec<u64> = matching(frames, dropped, direction)
        .into_iter()
        .map(|(_, ordinal)| ordinal)
        .filter(|ordinal| *ordinal < anchor)
        .collect();
    if earlier.is_empty() {
        return None;
    }
    let page = page.max(1);
    Some(earlier[earlier.len().saturating_sub(page)])
}

/// Indices of the matching frames from `anchor` onward; the anchor keeps the
/// already visible frames in place while new frames append after them.
pub(in crate::frontend) fn visible_indices(
    frames: &[Value],
    dropped: u64,
    direction: &str,
    anchor: u64,
) -> Vec<usize> {
    frames
        .iter()
        .enumerate()
        .filter(|(index, frame)| {
            matches_direction(frame, direction) && ordinal(dropped, *index) >= anchor
        })
        .map(|(index, _)| index)
        .collect()
}

/// The hexadecimal preview stored for a binary frame.
pub(in crate::frontend) fn frame_hex(frame: &Value) -> String {
    let hex = text(frame, "hex");
    if !hex.is_empty() {
        return hex.to_owned();
    }
    text(frame, "text").to_owned()
}

pub(in crate::frontend) fn frame_is_binary(frame: &Value) -> bool {
    boolean(frame, "binary") || text(frame, "kind") == "BINARY"
}

/// Sent/received counts and byte totals for a direction from the core stats,
/// falling back to the kept frames for older fixtures.
pub(in crate::frontend) fn direction_totals(
    frames: &[Value],
    stats: &Value,
    direction: &str,
) -> (u64, u64) {
    let direction = normalize_direction(direction);
    if stats.is_object() {
        return match direction {
            "sent" => (
                stats["sent"].as_u64().unwrap_or(0),
                stats["sentBytes"].as_u64().unwrap_or(0),
            ),
            "received" => (
                stats["received"].as_u64().unwrap_or(0),
                stats["receivedBytes"].as_u64().unwrap_or(0),
            ),
            _ => (
                stats["total"].as_u64().unwrap_or(0),
                stats["sentBytes"]
                    .as_u64()
                    .unwrap_or(0)
                    .saturating_add(stats["receivedBytes"].as_u64().unwrap_or(0)),
            ),
        };
    }
    let mut count = 0u64;
    let mut bytes = 0u64;
    for frame in frames {
        if matches_direction(frame, direction) {
            count = count.saturating_add(1);
            bytes = bytes.saturating_add(frame["size"].as_u64().unwrap_or(0));
        }
    }
    (count, bytes)
}

/// Copies all frames as text lines, used by the frame list's copy button.
pub(in crate::frontend) fn frames_copy_text(frames: &[Value]) -> String {
    frames
        .iter()
        .map(|frame| {
            let sent = text(frame, "direction") == "sent";
            let kind = text(frame, "kind");
            let preview = if frame_is_binary(frame) {
                frame_hex(frame)
            } else {
                text(frame, "text").to_owned()
            };
            let size = frame["size"].as_u64().unwrap_or(0);
            let mut line = format!(
                "{} {} {} {}",
                if sent { "→" } else { "←" },
                kind,
                theme::bytes(size as f64, false),
                preview,
            );
            if boolean(frame, "truncated") {
                line.push('…');
            }
            line
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// The text shown for a text frame, JSON formatted when requested.
pub(in crate::frontend) fn frame_text(frame: &Value, pretty: bool) -> String {
    let raw = text(frame, "text");
    if pretty {
        pretty_json(raw).unwrap_or_else(|| raw.to_owned())
    } else {
        raw.to_owned()
    }
}

impl Desktop {
    /// The WebSocket frame list with direction filter, page loading and
    /// binary frame previews.
    pub(in crate::frontend) fn traffic_ws_frames_view(
        &self,
        frames: &[Value],
        stats: &Value,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let p = self.palette;
        let mono = theme::mono_font(cx);
        let direction = normalize_direction(&self.traffic_ws_direction).to_owned();
        let dropped = stats["dropped"].as_u64().unwrap_or(0);
        let anchor = self
            .traffic_ws_anchor
            .unwrap_or_else(|| latest_anchor(frames, dropped, &direction, PAGE_SIZE));
        let visible = visible_indices(frames, dropped, &direction, anchor);
        let earlier = earlier_anchor(frames, dropped, &direction, anchor, PAGE_SIZE);
        let (all_count, _) = direction_totals(frames, stats, "");
        let (sent, sent_bytes) = direction_totals(frames, stats, "sent");
        let (received, received_bytes) = direction_totals(frames, stats, "received");
        let choices = vec![
            (
                label("connections.traffic.ws.all"),
                None,
                Action::Traffic("wsDirection".into(), json!("")),
                direction.is_empty(),
            ),
            (
                label("connections.traffic.ws.sent"),
                Some("ArrowUpRightIcon"),
                Action::Traffic("wsDirection".into(), json!("sent")),
                direction == "sent",
            ),
            (
                label("connections.traffic.ws.received"),
                Some("ArrowDownLeftIcon"),
                Action::Traffic("wsDirection".into(), json!("received")),
                direction == "received",
            ),
        ];
        let has_json = visible.iter().any(|index| {
            frames.get(*index).is_some_and(|frame| {
                !frame_is_binary(frame) && pretty_json(text(frame, "text")).is_some()
            })
        });
        let copied = frames_copy_text(frames);
        let mut header = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_2()
            .child(
                div()
                    .font_weight(theme::LABEL_WEIGHT)
                    .text_color(p.muted)
                    .child(tr!("connections.traffic.frames", count = all_count)),
            )
            .child(div().text_color(p.muted).child(tr!(
                "connections.traffic.ws.summary",
                sent = sent,
                sentBytes = theme::bytes(sent_bytes as f64, false),
                received = received,
                receivedBytes = theme::bytes(received_bytes as f64, false)
            )));
        if has_json {
            header = header.child(
                self.btn_small(
                    "traffic-ws-pretty",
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
        header = header.child(
            div().ml_auto().child(
                self.btn_small(
                    "traffic-copy-frames",
                    label("common.edit.copy"),
                    Some("CopyIcon"),
                    widgets::Tone::Ghost,
                )
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.act(
                        Action::Copy(copied.clone(), "connections.copied.frames"),
                        window,
                        cx,
                    );
                })),
            ),
        );
        let mut section = div()
            .flex()
            .flex_col()
            .gap(px(6.))
            .child(header)
            .child(self.segments("traffic-ws-direction", choices, cx));
        if dropped > 0 {
            section = section.child(
                div()
                    .text_size(theme::font(11.))
                    .text_color(p.io)
                    .child(tr!(
                        "connections.traffic.ws.truncated",
                        kept = frames.len(),
                        dropped = dropped
                    )),
            );
        }
        if let Some(earlier) = earlier {
            section = section.child(
                self.btn_small(
                    "traffic-ws-more",
                    label("connections.traffic.ws.loadMore"),
                    Some("ChevronUp"),
                    widgets::Tone::Ghost,
                )
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.act(Action::Traffic("wsMore".into(), json!(earlier)), window, cx);
                })),
            );
        }
        if visible.is_empty() {
            section = section.child(
                div()
                    .text_color(p.faint)
                    .child(label("connections.traffic.ws.noFramesInDirection")),
            );
        }
        for index in visible {
            let Some(frame) = frames.get(index) else {
                continue;
            };
            let sent = text(frame, "direction") == "sent";
            let kind = text(frame, "kind").to_owned();
            let binary = frame_is_binary(frame);
            let preview = text(frame, "text").to_owned();
            let hex = frame_hex(frame);
            let size = frame["size"].as_u64().unwrap_or(0);
            let time = clock(frame["time"].as_u64().unwrap_or(0));
            let truncated = boolean(frame, "truncated");
            let copy_hex = hex.clone();
            let copy_preview = preview.clone();
            let meta = div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_2()
                .font_family(mono.clone())
                .text_size(theme::font(11.))
                .child(
                    div()
                        .text_color(if sent { p.accent } else { p.network })
                        .child(if sent { "→" } else { "←" }),
                )
                .child(
                    div()
                        .font_weight(theme::LABEL_WEIGHT)
                        .text_color(if sent { p.io } else { p.ink })
                        .child(kind.clone()),
                )
                .child(div().text_color(p.faint).child(time))
                .child(
                    div()
                        .text_color(p.muted)
                        .child(theme::bytes(size as f64, false)),
                )
                .child(
                    div().ml_auto().flex().items_center().gap(px(4.)).child(
                        self.btn_small(
                            format!("traffic-frame-copy-{index}"),
                            label("common.edit.copy"),
                            Some("CopyIcon"),
                            widgets::Tone::Ghost,
                        )
                        .on_click(cx.listener(
                            move |this, _, window, cx| {
                                let copy = if binary && !copy_hex.is_empty() {
                                    copy_hex.clone()
                                } else {
                                    copy_preview.clone()
                                };
                                if !copy.is_empty() {
                                    this.act(
                                        Action::Copy(copy, "connections.copied.frames"),
                                        window,
                                        cx,
                                    );
                                }
                            },
                        )),
                    ),
                )
                .child(
                    self.btn_small(
                        format!("traffic-frame-save-{index}"),
                        label("connections.traffic.ws.save"),
                        Some("DownloadIcon"),
                        widgets::Tone::Ghost,
                    )
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.act(
                            Action::Traffic("saveFrame".into(), json!({"index": index})),
                            window,
                            cx,
                        );
                    })),
                );
            let mut block = div()
                .id(("traffic-frame", index))
                .flex()
                .flex_col()
                .gap(px(4.))
                .p_2()
                .rounded(px(4.))
                .bg(p.control_face)
                .child(meta);
            if binary {
                if !hex.is_empty() {
                    block = block.child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(2.))
                            .child(
                                div()
                                    .text_size(theme::font(10.))
                                    .text_color(p.muted)
                                    .child(label("connections.traffic.ws.binaryPreview")),
                            )
                            .child(
                                div()
                                    .px_2()
                                    .py_1p5()
                                    .rounded(px(4.))
                                    .bg(p.layer)
                                    .font_family(mono.clone())
                                    .min_w_0()
                                    .whitespace_normal()
                                    .text_color(p.ink)
                                    .child(hex),
                            ),
                    );
                } else {
                    block = block.child(
                        div()
                            .text_color(p.faint)
                            .child(label("connections.traffic.binary")),
                    );
                }
                if truncated {
                    block = block.child(
                        div()
                            .text_color(p.faint)
                            .child(label("connections.traffic.ws.previewTruncated")),
                    );
                }
            } else if !preview.is_empty() {
                let shown = frame_text(frame, self.traffic_pretty);
                let mut body = div()
                    .px_2()
                    .py_1p5()
                    .rounded(px(4.))
                    .bg(p.layer)
                    .font_family(mono.clone())
                    .min_w_0()
                    .whitespace_normal()
                    .text_color(if sent { p.muted } else { p.ink })
                    .child(shown);
                if truncated {
                    body = body.child(
                        div()
                            .mt_1()
                            .text_color(p.faint)
                            .child(label("connections.traffic.ws.previewTruncated")),
                    );
                }
                block = block.child(body);
            } else if !matches!(kind.as_str(), "PING" | "PONG" | "CLOSE") {
                block = block.child(
                    div()
                        .text_color(p.faint)
                        .child(label("connections.traffic.binary")),
                );
            }
            section = section.child(block);
        }
        section.into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::{
        PAGE_SIZE, direction_totals, earlier_anchor, frame_hex, frame_is_binary, frame_text,
        frames_copy_text, latest_anchor, matches_direction, normalize_direction, visible_indices,
    };
    use serde_json::json;

    fn sample_frames(count: usize) -> Vec<serde_json::Value> {
        (0..count)
            .map(|index| {
                json!({
                    "time": index as u64,
                    "direction": if index % 2 == 0 { "sent" } else { "received" },
                    "kind": "TEXT",
                    "text": format!("frame-{index}"),
                    "size": 8,
                    "truncated": false
                })
            })
            .collect()
    }

    #[::core::prelude::v1::test]
    fn direction_filter_and_page_boundaries_keep_the_latest_page() {
        let frames = sample_frames(450);
        assert_eq!(normalize_direction(" SEND "), "sent");
        assert_eq!(normalize_direction("recv"), "received");
        assert_eq!(normalize_direction("all"), "");
        assert!(matches_direction(&frames[0], "sent"));
        assert!(!matches_direction(&frames[0], "received"));
        let anchor = latest_anchor(&frames, 0, "", PAGE_SIZE);
        assert_eq!(anchor, 250);
        let visible = visible_indices(&frames, 0, "", anchor);
        assert_eq!(visible.len(), PAGE_SIZE);
        assert_eq!(visible[0], 250);
        assert_eq!(*visible.last().unwrap(), 449);
        let earlier = earlier_anchor(&frames, 0, "", anchor, PAGE_SIZE).unwrap();
        assert_eq!(earlier, 50);
        let expanded = visible_indices(&frames, 0, "", earlier);
        assert_eq!(expanded.len(), 400);
        assert_eq!(expanded[0], 50);
        let first = earlier_anchor(&frames, 0, "", earlier, PAGE_SIZE).unwrap();
        assert_eq!(first, 0);
        assert_eq!(earlier_anchor(&frames, 0, "", 0, PAGE_SIZE), None);

        let sent_only: Vec<serde_json::Value> = sample_frames(10);
        let anchor = latest_anchor(&sent_only, 0, "sent", 4);
        assert_eq!(anchor, 2);
        let visible = visible_indices(&sent_only, 0, "sent", anchor);
        assert_eq!(visible, vec![2, 4, 6, 8]);
        assert_eq!(earlier_anchor(&sent_only, 0, "sent", anchor, 4), Some(0));
    }

    #[::core::prelude::v1::test]
    fn new_frames_do_not_move_the_anchor_and_dropped_offsets_are_stable() {
        let mut frames = sample_frames(250);
        let anchor = latest_anchor(&frames, 10, "", PAGE_SIZE);
        assert_eq!(anchor, 60);
        let before = visible_indices(&frames, 10, "", anchor);
        assert_eq!(before.len(), PAGE_SIZE);
        assert_eq!(before[0], 50);
        let next_frame = json!({
            "time": 250,
            "direction": "received",
            "kind": "TEXT",
            "text": "new",
            "size": 3,
            "truncated": false
        });
        frames.push(next_frame);
        let after = visible_indices(&frames, 10, "", anchor);
        assert_eq!(&after[..before.len()], before.as_slice());
        assert_eq!(after.len(), before.len() + 1);
        // Dropping the oldest frame raises the dropped offset and the index
        // anchor together, so the same frames keep their ordinals.
        frames.remove(0);
        assert_eq!(latest_anchor(&frames, 11, "", PAGE_SIZE), 61);
        let after_drop = visible_indices(&frames, 11, "", anchor);
        assert_eq!(after_drop[0], 49);
    }

    #[::core::prelude::v1::test]
    fn binary_frames_show_hex_preview_not_lossy_text_and_totals_use_stats() {
        let binary = json!({
            "time": 5,
            "direction": "received",
            "kind": "BINARY",
            "text": "",
            "size": 300,
            "truncated": true,
            "binary": true,
            "hex": "000102ff"
        });
        assert!(frame_is_binary(&binary));
        assert_eq!(frame_hex(&binary), "000102ff");
        assert_eq!(frame_text(&binary, true), "");
        let frames = vec![binary, sample_frames(1)[0].clone()];
        let stats = json!({
            "total": 12,
            "sent": 7,
            "received": 5,
            "sentBytes": 700,
            "receivedBytes": 500,
            "dropped": 3,
            "kept": 2,
            "truncated": true
        });
        assert_eq!(direction_totals(&frames, &stats, "sent"), (7, 700));
        assert_eq!(direction_totals(&frames, &stats, "received"), (5, 500));
        assert_eq!(direction_totals(&frames, &stats, ""), (12, 1200));
        assert_eq!(direction_totals(&frames, &json!(null), "sent"), (1, 8));
        let copied = frames_copy_text(&frames);
        assert!(copied.contains("000102ff"));
        assert!(copied.contains('→'));
    }
}
