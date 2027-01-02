//! Flow kind classification, kind filters and badges for the traffic list.
//!
//! Classification uses only observable request and response fields, so live
//! captures and imported HAR entries are treated the same way. Quick filter
//! chips, `kind:` search conditions and the kind filter state all call these
//! functions, keeping screen filters and search conditions consistent.
use super::traffic;
use super::traffic::TrafficItem;
use super::*;
use goodgood_app::traffic::{FlowKind, KindInput, classify};
use std::collections::HashSet;

/// Normalizes a kind filter value; unknown values clear the filter.
pub(in crate::frontend) fn normalize_kind_filter(value: &str) -> String {
    match value.trim().to_ascii_lowercase().as_str() {
        "api" => "api".into(),
        "sse" => "sse".into(),
        "ws" | "websocket" => "ws".into(),
        "static" => "static".into(),
        "document" => "document".into(),
        "other" => "other".into(),
        "error" | "errors" => "error".into(),
        "matched" => "matched".into(),
        _ => String::new(),
    }
}

/// The kind of one traffic row, from its observable fields.
pub(in crate::frontend) fn row_flow_kind(row: &Value) -> FlowKind {
    let method = text(row, "method");
    let url = text(row, "url");
    let path = text(row, "path");
    classify(&KindInput {
        method,
        url,
        path,
        content_type: text(row, "contentType"),
        status: row["status"]
            .as_u64()
            .and_then(|code| u16::try_from(code).ok()),
        websocket: boolean(row, "websocket"),
    })
}

/// Whether a row failed: a proxy error or an HTTP error status.
pub(in crate::frontend) fn row_is_error(row: &Value) -> bool {
    row["error"].as_str().is_some_and(|error| !error.is_empty())
        || row["status"]
            .as_u64()
            .is_some_and(|status| (400..=599).contains(&status))
}

/// Whether a diagnostics rule matched the flow, or a rewrite or breakpoint
/// marked it.
pub(in crate::frontend) fn row_is_matched(row: &Value, matched_ids: &HashSet<u64>) -> bool {
    let flagged = [
        "matched",
        "ruleMatched",
        "rewritten",
        "replaced",
        "breakpoint",
    ]
    .iter()
    .any(|key| row[*key].as_bool() == Some(true));
    flagged
        || row["id"]
            .as_u64()
            .is_some_and(|id| matched_ids.contains(&id))
}

/// Row IDs matched by user diagnosis rules in the current diagnosis document.
pub(in crate::frontend) fn diagnosis_matched_ids(diagnosis: &Value) -> HashSet<u64> {
    let mut ids = HashSet::new();
    let Some(findings) = diagnosis["findings"].as_array() else {
        return ids;
    };
    for finding in findings {
        if text(finding, "kind") != "userRule" {
            continue;
        }
        if let Some(evidence) = finding["evidenceIds"].as_array() {
            for id in evidence.iter().filter_map(Value::as_u64) {
                ids.insert(id);
            }
        }
    }
    ids
}

fn kind_matches(row: &Value, key: &str, matched_ids: &HashSet<u64>) -> bool {
    let kind = row_flow_kind(row);
    match key {
        "api" => !matches!(kind, FlowKind::Static | FlowKind::Document),
        "sse" => kind == FlowKind::Sse,
        "ws" | "websocket" => kind == FlowKind::WebSocket,
        "static" => kind == FlowKind::Static,
        "document" => kind == FlowKind::Document,
        "other" => kind == FlowKind::Other,
        "error" | "errors" => row_is_error(row),
        "matched" => row_is_matched(row, matched_ids),
        _ => false,
    }
}

/// Evaluates the `kind:` search condition value against a row.
pub(in crate::frontend) fn kind_matches_value(
    row: &Value,
    value: &str,
    matched_ids: &HashSet<u64>,
) -> bool {
    let value = value.trim().to_ascii_lowercase();
    if matches!(value.as_str(), "" | "all") {
        return true;
    }
    kind_matches(row, value.as_str(), matched_ids)
}

/// Whether a row passes the selected quick kind filter.
pub(in crate::frontend) fn kind_filter_matches(
    row: &Value,
    filter: &str,
    matched_ids: &HashSet<u64>,
) -> bool {
    let filter = normalize_kind_filter(filter);
    filter.is_empty() || kind_matches(row, &filter, matched_ids)
}

/// Filters rows by search query, method, status class and flow kind, applying
/// diagnosis rule matches for `kind:matched`.
pub(in crate::frontend) fn traffic_filter_indices_with(
    rows: &[Value],
    query: &str,
    method: &str,
    status: &str,
    kind: &str,
    matched_ids: &HashSet<u64>,
) -> Vec<usize> {
    rows.iter()
        .enumerate()
        .filter(|(_, row)| {
            traffic::traffic_matches_with(row, query, matched_ids)
                && traffic::traffic_matches_method(row, method)
                && traffic::traffic_matches_status(row, status)
                && kind_filter_matches(row, kind, matched_ids)
        })
        .map(|(index, _)| index)
        .collect()
}

/// Builds the visible traffic list with the kind filter applied.
#[allow(clippy::too_many_arguments)]
pub(in crate::frontend) fn traffic_items_with(
    rows: &[Value],
    query: &str,
    method: &str,
    status: &str,
    kind: &str,
    matched_ids: &HashSet<u64>,
    grouped: bool,
    collapsed: &HashSet<String>,
) -> Vec<TrafficItem> {
    let shown = traffic_filter_indices_with(rows, query, method, status, kind, matched_ids);
    if !grouped {
        return shown
            .into_iter()
            .map(|index| TrafficItem::Row {
                index,
                nested: false,
            })
            .collect();
    }
    let mut order: Vec<String> = Vec::new();
    let mut groups: HashMap<String, Vec<usize>> = HashMap::new();
    for index in shown {
        let host = traffic::row_host(&rows[index]);
        if !groups.contains_key(&host) {
            order.push(host.clone());
        }
        groups.entry(host).or_default().push(index);
    }
    let mut items = Vec::new();
    for host in order {
        let Some(children) = groups.get(&host) else {
            continue;
        };
        let mut size = 0u64;
        let mut start = u64::MAX;
        let mut end = 0u64;
        for index in children {
            let row = &rows[*index];
            let row_start = row["time"].as_u64().unwrap_or(0);
            let row_end = row_start.saturating_add(row["elapsedMs"].as_u64().unwrap_or(0));
            start = start.min(row_start);
            end = end.max(row_end);
            size = size.saturating_add(row["responseSize"].as_u64().unwrap_or(0));
        }
        items.push(TrafficItem::Group {
            host: host.clone(),
            count: children.len(),
            size,
            start,
            end,
        });
        if !collapsed.contains(&host) {
            for index in children {
                items.push(TrafficItem::Row {
                    index: *index,
                    nested: true,
                });
            }
        }
    }
    items
}

fn badge(id_key: &'static str, row_id: u64, text: String, color: Hsla, tip: String) -> AnyElement {
    gpui_kit::base::Button::new((id_key, row_id as usize))
        .h(px(16.))
        .px(px(4.))
        .rounded(px(3.))
        .border_1()
        .border_color(color.opacity(0.35))
        .bg(color.opacity(0.12))
        .flex()
        .items_center()
        .text_size(theme::font(10.))
        .text_color(color)
        .tooltip(move |window, cx| widgets::tooltip(tip.clone(), window, cx))
        .child(text)
        .into_any_element()
}

/// Kind, error and rule-match badges shown on a list row and in its details.
pub(in crate::frontend) fn traffic_badges(
    row: &Value,
    matched_ids: &HashSet<u64>,
    row_id: u64,
    p: &Palette,
) -> AnyElement {
    let kind = row_flow_kind(row);
    let key = kind.key();
    let kind_color = match kind {
        FlowKind::Api => p.network,
        FlowKind::Sse | FlowKind::WebSocket => p.accent,
        FlowKind::Static | FlowKind::Document | FlowKind::Other => p.muted,
    };
    let mut badges = div()
        .flex()
        .items_center()
        .gap(px(3.))
        .flex_shrink_0()
        .child(badge(
            "traffic-kind-badge",
            row_id,
            label(&format!("connections.traffic.kindFilter.{key}")),
            kind_color,
            label(&format!("connections.traffic.kindTooltip.{key}")),
        ));
    if row_is_error(row) {
        badges = badges.child(badge(
            "traffic-error-badge",
            row_id,
            label("connections.traffic.kindFilter.error"),
            p.danger,
            label("connections.traffic.kindTooltip.error"),
        ));
    }
    if let Some(reason) = super::traffic_timing::end_reason_key(row)
        && super::traffic_timing::end_reason_is_failure(&reason)
    {
        let label_text = label(&format!("connections.traffic.endReason.{reason}"));
        badges = badges.child(badge(
            "traffic-end-badge",
            row_id,
            label_text.clone(),
            p.danger,
            tr!("connections.traffic.endReason.detail", reason = label_text),
        ));
    }
    if row_is_matched(row, matched_ids) {
        badges = badges.child(badge(
            "traffic-matched-badge",
            row_id,
            label("connections.traffic.kindFilter.matched"),
            p.io,
            label("connections.traffic.kindTooltip.matched"),
        ));
    }
    badges.into_any_element()
}

#[cfg(test)]
mod tests {
    use super::{
        diagnosis_matched_ids, normalize_kind_filter, row_flow_kind, row_is_error, row_is_matched,
        traffic_filter_indices_with,
    };
    use goodgood_app::traffic::FlowKind;
    use serde_json::json;
    use std::collections::HashSet;

    fn rows() -> Vec<serde_json::Value> {
        vec![
            json!({"id": 1, "method": "GET", "url": "https://a.test", "path": "/", "contentType": "text/html", "status": 200}),
            json!({"id": 2, "method": "GET", "url": "https://a.test/app.js", "path": "/app.js", "contentType": "text/javascript", "status": 200}),
            json!({"id": 3, "method": "GET", "url": "https://a.test/api/users", "path": "/api/users", "contentType": "application/json", "status": 200}),
            json!({"id": 4, "method": "GET", "url": "https://a.test/events", "path": "/events", "contentType": "text/event-stream", "status": 200}),
            json!({"id": 5, "method": "GET", "url": "https://a.test/ws", "path": "/ws", "websocket": true, "status": 101}),
            json!({"id": 6, "method": "GET", "url": "https://a.test/api/fail", "path": "/api/fail", "contentType": "application/json", "status": 500}),
            json!({"id": 7, "method": "GET", "url": "https://a.test/plain", "path": "/plain", "contentType": "text/plain", "status": 200, "ruleMatched": true}),
        ]
    }

    #[test]
    fn kinds_classify_document_static_api_sse_and_ws() {
        let rows = rows();
        assert_eq!(row_flow_kind(&rows[0]), FlowKind::Document);
        assert_eq!(row_flow_kind(&rows[1]), FlowKind::Static);
        assert_eq!(row_flow_kind(&rows[2]), FlowKind::Api);
        assert_eq!(row_flow_kind(&rows[3]), FlowKind::Sse);
        assert_eq!(row_flow_kind(&rows[4]), FlowKind::WebSocket);
        assert_eq!(row_flow_kind(&rows[5]), FlowKind::Api);
        assert_eq!(row_flow_kind(&rows[6]), FlowKind::Other);
        assert!(row_is_error(&rows[5]));
        assert!(!row_is_error(&rows[2]));
    }

    #[test]
    fn kind_search_conditions_combine_with_negation_and_other_filters() {
        let rows = rows();
        let empty = HashSet::new();
        assert_eq!(
            traffic_filter_indices_with(&rows, "kind:api", "", "", "", &empty),
            vec![2, 3, 4, 5, 6]
        );
        assert_eq!(
            traffic_filter_indices_with(&rows, "kind:sse", "", "", "", &empty),
            vec![3]
        );
        assert_eq!(
            traffic_filter_indices_with(&rows, "kind:ws", "", "", "", &empty),
            vec![4]
        );
        assert_eq!(
            traffic_filter_indices_with(&rows, "kind:error", "", "", "", &empty),
            vec![5]
        );
        assert_eq!(
            traffic_filter_indices_with(&rows, "-kind:static kind:api", "", "", "", &empty),
            vec![2, 3, 4, 5, 6]
        );
        assert_eq!(
            traffic_filter_indices_with(&rows, "", "GET", "", "static", &empty),
            vec![1]
        );
        assert_eq!(
            traffic_filter_indices_with(&rows, "", "", "5xx", "api", &empty),
            vec![5]
        );
    }

    #[test]
    fn quick_kind_filter_and_matched_flags_agree_with_search() {
        let rows = rows();
        let mut matched = HashSet::new();
        matched.insert(3);
        assert_eq!(
            traffic_filter_indices_with(&rows, "", "", "", "matched", &matched),
            vec![2, 6]
        );
        assert_eq!(
            traffic_filter_indices_with(&rows, "kind:matched", "", "", "api", &matched),
            vec![2, 6]
        );
        assert_eq!(
            traffic_filter_indices_with(&rows, "kind:static -kind:static", "", "", "", &matched),
            Vec::<usize>::new()
        );
        assert!(row_is_matched(&rows[6], &HashSet::new()));
        assert!(!row_is_matched(&rows[2], &HashSet::new()));
    }

    #[test]
    fn diagnosis_rule_evidence_marks_flows_as_matched() {
        let diagnosis = json!({
            "findings": [
                {"kind": "userRule", "evidenceIds": [12, 13]},
                {"kind": "slowResponse", "evidenceIds": [99]}
            ]
        });
        let ids = diagnosis_matched_ids(&diagnosis);
        assert!(ids.contains(&12));
        assert!(ids.contains(&13));
        assert!(!ids.contains(&99));
    }

    #[test]
    fn kind_filter_normalization_accepts_aliases_and_clears_unknown_values() {
        assert_eq!(normalize_kind_filter("API"), "api");
        assert_eq!(normalize_kind_filter(" websocket "), "ws");
        assert_eq!(normalize_kind_filter("errors"), "error");
        assert_eq!(normalize_kind_filter("Matched"), "matched");
        assert_eq!(normalize_kind_filter("bogus"), "");
        assert_eq!(normalize_kind_filter(""), "");
    }
}
