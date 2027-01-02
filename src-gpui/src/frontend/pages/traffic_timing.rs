//! Timing stages and end reasons shown in the traffic list, details and
//! diagnosis cards. Only observed stages are shown, in time order, with a
//! note that stages can overlap.
use super::*;

const END_REASONS: [&str; 8] = [
    "normal",
    "upstreamError",
    "upstreamReadFailed",
    "downstreamWriteFailed",
    "timeout",
    "clientCancelled",
    "aborted",
    "localError",
];

/// The stage list in time order: JSON timing field and catalog key suffix.
const STAGES: [(&str, &str); 16] = [
    ("connectTunnelMs", "connectTunnel"),
    ("dnsMs", "dns"),
    ("tcpMs", "connect"),
    ("tlsMs", "tls"),
    ("localMs", "local"),
    ("ruleMs", "rule"),
    ("sendMs", "send"),
    ("requestBodyDoneMs", "requestBodyDone"),
    ("breakpointMs", "breakpoint"),
    ("waitMs", "wait"),
    ("firstWriteMs", "firstWrite"),
    ("flushMs", "flush"),
    ("firstBodyMs", "firstBody"),
    ("receiveMs", "receive"),
    ("sseFirstEventMs", "sseFirstEvent"),
    ("sseLastCommentMs", "sseLastComment"),
];

/// The observed timing stages of one flow in time order with their catalog
/// labels; unmeasured stages are omitted rather than shown as zero.
pub(in crate::frontend) fn timing_entries(row: &Value) -> Vec<(&'static str, u64)> {
    let timings = &row["timings"];
    let mut entries = Vec::new();
    for (field, key) in STAGES {
        if let Some(ms) = timings[field].as_u64() {
            entries.push((key, ms));
        }
    }
    entries
}

/// The Unix milliseconds when a WebSocket flow closed, when recorded.
pub(in crate::frontend) fn websocket_closed_at(row: &Value) -> Option<u64> {
    row["timings"]["websocketClosedAt"].as_u64()
}

/// Whether the flow reused an upstream connection, or opened a new one when
/// connection stages were observed.
pub(in crate::frontend) fn connection_reuse(row: &Value) -> Option<&'static str> {
    let timings = &row["timings"];
    if timings["reusedConnection"].as_bool() == Some(true) {
        return Some("reused");
    }
    if timings["dnsMs"].as_u64().is_some()
        || timings["tcpMs"].as_u64().is_some()
        || timings["tlsMs"].as_u64().is_some()
    {
        return Some("newConnection");
    }
    None
}

/// The end reason key of a flow, from the host field or derived from the
/// observed error, finish state and status for older rows.
pub(in crate::frontend) fn end_reason_key(row: &Value) -> Option<String> {
    if let Some(key) = row["endReason"].as_str()
        && END_REASONS.contains(&key)
    {
        return Some(key.to_owned());
    }
    let error = row["error"].as_str().filter(|error| !error.is_empty());
    let status = row["status"]
        .as_u64()
        .and_then(|code| u16::try_from(code).ok());
    goodgood_app::traffic::end_reason(error, boolean(row, "finished"), status)
        .map(|reason| reason.key().to_owned())
}

/// The localized end reason for a flow.
#[cfg(test)]
pub(in crate::frontend) fn end_reason_label(row: &Value) -> Option<String> {
    end_reason_key(row).map(|key| label(&format!("connections.traffic.endReason.{key}")))
}

/// One-line stage summary for a row tooltip, with its largest measured stage.
pub(in crate::frontend) fn timings_line(row: &Value) -> Option<String> {
    let entries = timing_entries(row);
    if entries.is_empty() && connection_reuse(row).is_none() {
        return None;
    }
    let mut parts: Vec<String> = entries
        .iter()
        .map(|(key, ms)| {
            format!(
                "{} {}",
                label(&format!("connections.traffic.timings.{key}")),
                crate::frontend::pages::traffic::duration_ms_text(*ms)
            )
        })
        .collect();
    if let Some(reuse) = connection_reuse(row) {
        parts.push(label(&format!("connections.traffic.timings.{reuse}")));
    }
    let mut line = parts.join(" · ");
    if let Some((key, ms)) = entries
        .iter()
        .max_by_key(|(_, ms)| *ms)
        .filter(|(_, ms)| *ms > 0)
    {
        line.push_str(" · ");
        line.push_str(&tr!(
            "connections.traffic.timings.bottleneck",
            phase = label(&format!("connections.traffic.timings.{key}")),
            value = crate::frontend::pages::traffic::duration_ms_text(*ms)
        ));
    }
    Some(line)
}

fn clock(unix_ms: u64) -> String {
    let Ok(value) = time::OffsetDateTime::from_unix_timestamp((unix_ms / 1000) as i64) else {
        return String::new();
    };
    let offset = time::UtcOffset::local_offset_at(value).unwrap_or(time::UtcOffset::UTC);
    let value = value.to_offset(offset);
    format!(
        "{:02}:{:02}:{:02}",
        value.hour(),
        value.minute(),
        value.second()
    )
}

/// The detailed timing block: observed stages with durations, connection
/// reuse, WebSocket close time and the overlap note.
pub(in crate::frontend) fn timing_detail_block(
    row: &Value,
    p: &Palette,
    cx: &App,
) -> Option<AnyElement> {
    let entries = timing_entries(row);
    let closed = websocket_closed_at(row);
    let reuse = connection_reuse(row);
    if entries.is_empty() && closed.is_none() && reuse.is_none() {
        return None;
    }
    let mono = theme::mono_font(cx);
    let block = div()
        .flex()
        .flex_col()
        .gap(px(4.))
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(6.))
                .text_size(theme::font(11.))
                .text_color(p.muted)
                .child(
                    div()
                        .font_weight(theme::LABEL_WEIGHT)
                        .child(label("connections.traffic.timings.title")),
                )
                .when_some(reuse, |d, reuse| {
                    d.child(
                        div()
                            .px(px(5.))
                            .rounded(px(3.))
                            .border_1()
                            .border_color(p.stroke)
                            .child(label(&format!("connections.traffic.timings.{reuse}"))),
                    )
                }),
        )
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(4.))
                .children(entries.iter().map(|(key, ms)| {
                    div()
                        .flex()
                        .items_center()
                        .gap(px(4.))
                        .px(px(5.))
                        .py(px(1.))
                        .rounded(px(3.))
                        .border_1()
                        .border_color(p.stroke)
                        .text_size(theme::font(11.))
                        .child(
                            div()
                                .text_color(p.muted)
                                .child(label(&format!("connections.traffic.timings.{key}"))),
                        )
                        .child(
                            div()
                                .font_family(mono.clone())
                                .text_color(p.ink)
                                .child(crate::frontend::pages::traffic::duration_ms_text(*ms)),
                        )
                        .into_any_element()
                })),
        )
        .when_some(closed, |d, closed| {
            d.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .text_size(theme::font(11.))
                    .text_color(p.muted)
                    .child(label("connections.traffic.timings.wsClosed"))
                    .child(
                        div()
                            .font_family(mono.clone())
                            .text_color(p.ink)
                            .child(clock(closed)),
                    ),
            )
        })
        .child(
            div()
                .text_size(theme::font(11.))
                .text_color(p.muted)
                .child(label("connections.traffic.timings.note")),
        );
    Some(block.into_any_element())
}

/// Whether an end reason is worth a danger-colored badge rather than the
/// normal completion wording.
pub(in crate::frontend) fn end_reason_is_failure(key: &str) -> bool {
    !matches!(key, "normal")
}

#[cfg(test)]
mod tests {
    use super::{
        connection_reuse, end_reason_is_failure, end_reason_key, end_reason_label, timing_entries,
        timings_line, websocket_closed_at,
    };
    use serde_json::json;

    #[test]
    fn timing_entries_keep_chronological_order_and_skip_unmeasured_stages() {
        let row = json!({
            "timings": {
                "dnsMs": 4,
                "tcpMs": 8,
                "tlsMs": 20,
                "sendMs": 2,
                "waitMs": 100,
                "receiveMs": 30,
                "firstBodyMs": 5,
                "connectTunnelMs": 1,
                "websocketClosedAt": 1_700_000_000_000u64
            }
        });
        let entries = timing_entries(&row);
        let keys: Vec<&str> = entries.iter().map(|(key, _)| *key).collect();
        assert_eq!(
            keys,
            vec![
                "connectTunnel",
                "dns",
                "connect",
                "tls",
                "send",
                "wait",
                "firstBody",
                "receive"
            ]
        );
        assert_eq!(entries[0].1, 1);
        let sparse = json!({"timings": {"waitMs": 0}});
        assert_eq!(timing_entries(&sparse), vec![("wait", 0)]);
        assert!(timing_entries(&json!({})).is_empty());
        assert_eq!(websocket_closed_at(&row), Some(1_700_000_000_000));
    }

    #[test]
    fn connection_reuse_and_summary_line_show_only_observed_stages() {
        let reused = json!({"timings": {"reusedConnection": true, "sendMs": 3, "waitMs": 40}});
        assert_eq!(connection_reuse(&reused), Some("reused"));
        let fresh = json!({"timings": {"tcpMs": 7, "waitMs": 15}});
        assert_eq!(connection_reuse(&fresh), Some("newConnection"));
        assert_eq!(connection_reuse(&json!({"timings": {"waitMs": 3}})), None);
        assert!(timings_line(&reused).is_some());
        assert!(timings_line(&fresh).is_some());
        assert!(timings_line(&json!({})).is_none());
    }

    #[test]
    fn end_reason_uses_host_value_or_derives_from_error_and_status() {
        let timeout = json!({"endReason": "timeout"});
        assert_eq!(end_reason_key(&timeout).as_deref(), Some("timeout"));
        assert!(end_reason_is_failure("timeout"));
        assert!(!end_reason_is_failure("normal"));
        let derived = json!({"error": "upstreamTls", "finished": true});
        assert_eq!(end_reason_key(&derived).as_deref(), Some("upstreamError"));
        let cancelled = json!({"error": "clientCancelled", "finished": true});
        assert_eq!(
            end_reason_key(&cancelled).as_deref(),
            Some("clientCancelled")
        );
        let server = json!({"finished": true, "status": 500});
        assert_eq!(end_reason_key(&server).as_deref(), Some("upstreamError"));
        let ok = json!({"finished": true, "status": 200});
        assert_eq!(end_reason_key(&ok).as_deref(), Some("normal"));
        let running = json!({"finished": false});
        assert_eq!(end_reason_key(&running), None);
        assert!(end_reason_label(&timeout).is_some());
    }

    #[test]
    fn timing_and_end_reason_search_conditions_cover_new_stages() {
        let row = json!({
            "id": 1,
            "method": "GET",
            "url": "https://example.test/a",
            "path": "/a",
            "status": 200,
            "finished": true,
            "endReason": "timeout",
            "timings": {
                "dnsMs": 5,
                "firstBodyMs": 40,
                "connectTunnelMs": 2
            }
        });
        let matches = |query: &str| super::super::traffic::traffic_matches(&row, query);
        assert!(matches("dnsMs:5"));
        assert!(matches("dnsMs:>=5"));
        assert!(!matches("dnsMs:<5"));
        assert!(matches("firstBodyMs:>=30"));
        assert!(!matches("firstBodyMs:<30"));
        assert!(matches("-connectTunnelMs:>=3"));
        assert!(matches("endReason:timeout"));
        assert!(!matches("endReason:normal"));
        assert!(!matches("dnsMs:not-a-number"));
    }
}
