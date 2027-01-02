//! Captured HTTP, HTTPS and WebSocket traffic on the connections page: the
//! local capture proxy, its request list and the selected exchange.
use super::*;
use crate::frontend::widgets::ButtonExt;
use gpui_kit::component::scroll::ScrollableElement;
use std::ops::Range;
mod scope;

mod compose;
mod debug;
mod rewrite;
pub(in crate::frontend) use debug::TrafficDebugUi;

const ROW_HEIGHT: f32 = 30.;
const HEADER_HEIGHT: f32 = 26.;
const METHOD_WIDTH: f32 = 42.;
const STATUS_WIDTH: f32 = 32.;
const SIZE_WIDTH: f32 = 48.;
const TYPE_WIDTH: f32 = 48.;
const DURATION_WIDTH: f32 = 50.;
const WATERFALL_WIDTH: f32 = 92.;
const BRANCH_WIDTH: f32 = 14.;
const CELL_GAP: f32 = 5.;
const DETAIL_DEFAULT_WIDTH: f32 = 400.;
const DETAIL_MIN_WIDTH: f32 = 300.;
const DETAIL_MAX_WIDTH: f32 = 680.;
const LIST_MIN_WIDTH: f32 = 420.;
const KEY_STEP: f32 = 16.;
/// Both the request and the response are shown beside the list once the
/// traffic area is at least this wide. Narrower windows keep the detail tabs.
const THREE_PANE_MIN_WIDTH: f32 = 1040.;
const THREE_PANE_DIVIDER: f32 = 1.;
const PAGE_INSET: f32 = 24.;
const COMMON_METHODS: [&str; 7] = ["GET", "POST", "PUT", "PATCH", "DELETE", "HEAD", "OPTIONS"];

fn traffic_wide_at(available: f32) -> bool {
    available >= THREE_PANE_MIN_WIDTH
}

fn traffic_detail_upper(available: f32) -> f32 {
    if traffic_wide_at(available) {
        ((available - LIST_MIN_WIDTH - THREE_PANE_DIVIDER - 2.) / 2.)
            .clamp(DETAIL_MIN_WIDTH, DETAIL_MAX_WIDTH)
    } else {
        (available - LIST_MIN_WIDTH).clamp(DETAIL_MIN_WIDTH, DETAIL_MAX_WIDTH)
    }
}

/// One line of the traffic list in either flat or domain-grouped form.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::frontend) enum TrafficItem {
    Group {
        host: String,
        count: usize,
        size: u64,
        start: u64,
        end: u64,
    },
    Row {
        index: usize,
        nested: bool,
    },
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

fn status_text(row: &Value) -> String {
    if boolean(row, "websocket") && row["status"].as_u64() == Some(101) {
        return "WS".into();
    }
    match row["status"].as_u64() {
        Some(status) => status.to_string(),
        None if row["error"].as_str().is_some_and(|error| !error.is_empty()) => "ERR".into(),
        None => "…".into(),
    }
}

fn status_color(row: &Value, p: &Palette) -> Hsla {
    if row["error"].as_str().is_some_and(|error| !error.is_empty()) {
        return p.danger;
    }
    match row["status"].as_u64() {
        Some(200..=299) => p.network,
        Some(300..=399) => p.io,
        Some(400..=599) => p.danger,
        Some(101) => p.accent,
        _ => p.muted,
    }
}

fn contains(value: &str, needle: &str) -> bool {
    value
        .to_ascii_lowercase()
        .contains(&needle.to_ascii_lowercase())
}

fn compare_status(actual: Option<u64>, condition: &str) -> bool {
    let condition = condition.trim();
    if condition.is_empty() {
        return true;
    }
    let (op, value) = if let Some(rest) = condition.strip_prefix("!=") {
        ("!=", rest)
    } else if let Some(rest) = condition.strip_prefix(">=") {
        (">=", rest)
    } else if let Some(rest) = condition.strip_prefix("<=") {
        ("<=", rest)
    } else if let Some(rest) = condition.strip_prefix('>') {
        (">", rest)
    } else if let Some(rest) = condition.strip_prefix('<') {
        ("<", rest)
    } else if let Some(rest) = condition.strip_prefix('=') {
        ("=", rest)
    } else {
        ("=", condition)
    };
    if value.len() == 3
        && value.ends_with("xx")
        && let Some(class) = value.chars().next().and_then(|c| c.to_digit(10))
    {
        return match actual {
            Some(actual) => {
                let matched = actual / 100 == u64::from(class);
                if op == "!=" { !matched } else { matched }
            }
            None => op == "!=",
        };
    }
    let Ok(expected) = value.parse::<u64>() else {
        return false;
    };
    match actual {
        Some(actual) => match op {
            "=" => actual == expected,
            "!=" => actual != expected,
            ">=" => actual >= expected,
            "<=" => actual <= expected,
            ">" => actual > expected,
            "<" => actual < expected,
            _ => false,
        },
        None => op == "!=",
    }
}

#[cfg(test)]
pub(in crate::frontend) fn traffic_matches(row: &Value, query: &str) -> bool {
    traffic_matches_with(row, query, &std::collections::HashSet::new())
}

pub(in crate::frontend) fn traffic_matches_with(
    row: &Value,
    query: &str,
    matched_ids: &std::collections::HashSet<u64>,
) -> bool {
    let query = query.trim();
    if query.is_empty() {
        return true;
    }
    for token in query.split_whitespace() {
        let (negated, token) = match token.strip_prefix('-') {
            Some(rest) if !rest.is_empty() => (true, rest),
            _ => (false, token),
        };
        let matched = if let Some((field, value)) = token.split_once(':') {
            match field.to_ascii_lowercase().as_str() {
                "method" => text(row, "method").eq_ignore_ascii_case(value),
                "status" => compare_status(row["status"].as_u64(), value),
                "host" => contains(text(row, "host"), value),
                "path" => contains(text(row, "path"), value),
                "url" => contains(text(row, "url"), value),
                "type" => contains(text(row, "contentType"), value),
                "kind" => super::traffic_kind::kind_matches_value(row, value, matched_ids),
                "dnsms" => compare_number(row["timings"]["dnsMs"].as_u64(), value),
                "tcpms" => compare_number(row["timings"]["tcpMs"].as_u64(), value),
                "tlsms" => compare_number(row["timings"]["tlsMs"].as_u64(), value),
                "sendms" => compare_number(row["timings"]["sendMs"].as_u64(), value),
                "waitms" => compare_number(row["timings"]["waitMs"].as_u64(), value),
                "receivems" => compare_number(row["timings"]["receiveMs"].as_u64(), value),
                "connecttunnelms" => {
                    compare_number(row["timings"]["connectTunnelMs"].as_u64(), value)
                }
                "firstbodyms" => compare_number(row["timings"]["firstBodyMs"].as_u64(), value),
                "firstwritems" => compare_number(row["timings"]["firstWriteMs"].as_u64(), value),
                "flushms" => compare_number(row["timings"]["flushMs"].as_u64(), value),
                "localms" => compare_number(row["timings"]["localMs"].as_u64(), value),
                "rulems" => compare_number(row["timings"]["ruleMs"].as_u64(), value),
                "breakpointms" => compare_number(row["timings"]["breakpointMs"].as_u64(), value),
                "requestbodydonems" => {
                    compare_number(row["timings"]["requestBodyDoneMs"].as_u64(), value)
                }
                "ssefirsteventms" => {
                    compare_number(row["timings"]["sseFirstEventMs"].as_u64(), value)
                }
                "sselastcommentms" => {
                    compare_number(row["timings"]["sseLastCommentMs"].as_u64(), value)
                }
                "websocketclosedat" => {
                    compare_number(row["timings"]["websocketClosedAt"].as_u64(), value)
                }
                "endreason" => super::traffic_timing::end_reason_key(row)
                    .is_some_and(|reason| reason.eq_ignore_ascii_case(value.trim())),
                "id" => row["id"]
                    .as_u64()
                    .is_some_and(|id| value.parse::<u64>().is_ok_and(|expected| id == expected)),
                "ids" => row["id"].as_u64().is_some_and(|id| {
                    value
                        .split(',')
                        .any(|part| part.parse::<u64>().is_ok_and(|expected| id == expected))
                }),
                _ => contains(text(row, "url"), token),
            }
        } else {
            let haystack = format!(
                "{} {} {} {} {} {}",
                row["id"].as_u64().unwrap_or(0),
                text(row, "method"),
                text(row, "url"),
                row["status"]
                    .as_u64()
                    .map(|status| status.to_string())
                    .unwrap_or_default(),
                text(row, "contentType"),
                text(row, "error"),
            );
            contains(&haystack, token)
        };
        if matched == negated {
            return false;
        }
    }
    true
}

pub(in crate::frontend) fn traffic_matches_method(row: &Value, method: &str) -> bool {
    method.is_empty() || text(row, "method").eq_ignore_ascii_case(method)
}

/// Normalizes a status filter to `2xx`..`5xx`, `err`, or empty for every
/// response; `200x` and `error` are accepted as aliases.
pub(in crate::frontend) fn normalize_status_filter(value: &str) -> String {
    let value = value.trim().to_ascii_lowercase();
    match value.as_str() {
        "" | "all" => String::new(),
        "err" | "error" => "err".into(),
        _ => match value.chars().next() {
            Some(class @ ('1'..='5')) => format!("{class}xx"),
            _ => String::new(),
        },
    }
}

pub(in crate::frontend) fn traffic_matches_status(row: &Value, status: &str) -> bool {
    let status = normalize_status_filter(status);
    if status.is_empty() {
        return true;
    }
    if status == "err" {
        return row["error"].as_str().is_some_and(|error| !error.is_empty());
    }
    let Some(class) = status.chars().next().and_then(|c| c.to_digit(10)) else {
        return true;
    };
    row["status"]
        .as_u64()
        .is_some_and(|code| code / 100 == u64::from(class))
}

#[cfg(test)]
pub(in crate::frontend) fn traffic_filter_indices(
    rows: &[Value],
    query: &str,
    method: &str,
    status: &str,
) -> Vec<usize> {
    rows.iter()
        .enumerate()
        .filter(|(_, row)| {
            traffic_matches(row, query)
                && traffic_matches_method(row, method)
                && traffic_matches_status(row, status)
        })
        .map(|(index, _)| index)
        .collect()
}

/// Methods offered by the filter bar: the usual ones in a fixed order and
/// any other method seen in the capture or selected already.
pub(in crate::frontend) fn traffic_methods(rows: &[Value], selected: &str) -> Vec<String> {
    let mut methods: Vec<String> = COMMON_METHODS.iter().map(|m| (*m).to_owned()).collect();
    for row in rows {
        let method = text(row, "method").trim().to_ascii_uppercase();
        if !method.is_empty() && !methods.contains(&method) {
            methods.push(method);
        }
    }
    let selected = selected.trim().to_ascii_uppercase();
    if !selected.is_empty() && !methods.contains(&selected) {
        methods.push(selected);
    }
    methods
}

pub(in crate::frontend) fn row_host(row: &Value) -> String {
    let host = text(row, "host").to_owned();
    if host.is_empty() {
        "—".to_owned()
    } else {
        host
    }
}

fn row_span(row: &Value) -> (u64, u64) {
    let start = row["time"].as_u64().unwrap_or(0);
    let end = start.saturating_add(row["elapsedMs"].as_u64().unwrap_or(0));
    (start, end)
}

/// Places one request (or a domain group's range) on the shared capture
/// timeline as a small horizontal bar.
fn waterfall_track(
    p: &Palette,
    start: u64,
    end: u64,
    window: (u64, u64),
    color: Hsla,
) -> AnyElement {
    let span = window.1.saturating_sub(window.0).max(1) as f32;
    let offset = ((start.saturating_sub(window.0)) as f32 / span).clamp(0., 1.);
    let duration = (end.saturating_sub(start).max(1) as f32 / span).clamp(0.015, 1.);
    let left = (offset * WATERFALL_WIDTH).min(WATERFALL_WIDTH - 2.);
    let width = (duration * WATERFALL_WIDTH)
        .max(2.)
        .min(WATERFALL_WIDTH - left);
    div()
        .w(px(WATERFALL_WIDTH))
        .flex_shrink_0()
        .h(px(8.))
        .rounded(px(2.))
        .relative()
        .bg(p.control_face)
        .child(
            div()
                .absolute()
                .top_0()
                .h_full()
                .left(px(left))
                .w(px(width))
                .rounded(px(2.))
                .bg(color),
        )
        .into_any_element()
}

/// The capture time range covered by the filtered requests, in epoch
/// milliseconds, used to place every waterfall bar on one scale.
#[cfg(test)]
pub(in crate::frontend) fn traffic_window(
    rows: &[Value],
    query: &str,
    method: &str,
    status: &str,
) -> Option<(u64, u64)> {
    traffic_window_with(
        rows,
        query,
        method,
        status,
        "",
        &std::collections::HashSet::new(),
    )
}

pub(in crate::frontend) fn traffic_window_with(
    rows: &[Value],
    query: &str,
    method: &str,
    status: &str,
    kind: &str,
    matched_ids: &std::collections::HashSet<u64>,
) -> Option<(u64, u64)> {
    let mut range: Option<(u64, u64)> = None;
    for index in super::traffic_kind::traffic_filter_indices_with(
        rows,
        query,
        method,
        status,
        kind,
        matched_ids,
    ) {
        let (start, end) = row_span(&rows[index]);
        range = Some(match range {
            Some((low, high)) => (low.min(start), high.max(end)),
            None => (start, end),
        });
    }
    range
}

/// The visible request row `key` moves to from `selected`, skipping domain
/// group lines, together with its index in the visible list for scrolling.
pub(in crate::frontend) fn traffic_move_target(
    items: &[TrafficItem],
    rows: &[Value],
    selected: Option<u64>,
    key: &str,
    page: usize,
) -> Option<(usize, u64)> {
    let visible: Vec<(usize, u64)> = items
        .iter()
        .enumerate()
        .filter_map(|(position, item)| match item {
            TrafficItem::Row { index, .. } => {
                let id = rows.get(*index)?["id"].as_u64()?;
                Some((position, id))
            }
            TrafficItem::Group { .. } => None,
        })
        .collect();
    if visible.is_empty() {
        return None;
    }
    let current = visible.iter().position(|(_, id)| selected == Some(*id));
    let last = visible.len().saturating_sub(1);
    let page = page.max(1);
    let target = match (key, current) {
        ("up", Some(index)) => index.saturating_sub(1),
        ("down", Some(index)) => (index + 1).min(last),
        ("pageup", Some(index)) => index.saturating_sub(page),
        ("pagedown", Some(index)) => (index + page).min(last),
        ("home", _) | ("down", None) => 0,
        ("end", _) | ("up", None) => last,
        _ => return None,
    };
    visible.get(target).copied()
}

/// Builds the visible list: flat requests, or a domain tree whose collapsed
/// groups keep only their summary line.
#[cfg(test)]
pub(in crate::frontend) fn traffic_items(
    rows: &[Value],
    query: &str,
    method: &str,
    status: &str,
    grouped: bool,
    collapsed: &std::collections::HashSet<String>,
) -> Vec<TrafficItem> {
    traffic_items_with(
        rows,
        query,
        method,
        status,
        "",
        &std::collections::HashSet::new(),
        grouped,
        collapsed,
    )
}

#[cfg(test)]
#[allow(clippy::too_many_arguments)]
pub(in crate::frontend) fn traffic_items_with(
    rows: &[Value],
    query: &str,
    method: &str,
    status: &str,
    kind: &str,
    matched_ids: &std::collections::HashSet<u64>,
    grouped: bool,
    collapsed: &std::collections::HashSet<String>,
) -> Vec<TrafficItem> {
    let shown = super::traffic_kind::traffic_filter_indices_with(
        rows,
        query,
        method,
        status,
        kind,
        matched_ids,
    );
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
    let mut groups: std::collections::HashMap<String, Vec<usize>> =
        std::collections::HashMap::new();
    for index in shown {
        let host = row_host(&rows[index]);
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
            let (row_start, row_end) = row_span(row);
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

fn row_error_key(code: &str) -> Option<&'static str> {
    match code {
        "tlsUnavailable" => Some("connections.traffic.error.tlsUnavailable"),
        "tlsTimeout" => Some("connections.traffic.error.tlsTimeout"),
        "tlsHandshakeFailed" => Some("connections.traffic.error.tlsHandshakeFailed"),
        "upstreamTimeout" => Some("connections.traffic.error.upstreamTimeout"),
        "upstreamUnavailable" => Some("connections.traffic.error.upstreamUnavailable"),
        "upstreamClosed" => Some("connections.traffic.error.upstreamClosed"),
        "upstreamProtocol" => Some("connections.traffic.error.upstreamProtocol"),
        "upstreamWriteFailed" => Some("connections.traffic.error.upstreamWriteFailed"),
        "upstreamTls" => Some("connections.traffic.error.upstreamTls"),
        "upstreamName" => Some("connections.traffic.error.upstreamName"),
        "rootsUnavailable" => Some("connections.traffic.error.rootsUnavailable"),
        "bodyRelayFailed" => Some("connections.traffic.error.bodyRelayFailed"),
        "responseRelayFailed" => Some("connections.traffic.error.responseRelayFailed"),
        "clientWriteFailed" => Some("connections.traffic.error.clientWriteFailed"),
        "replayUnsupported" => Some("connections.traffic.error.replayUnsupported"),
        "replayBodyTooLarge" => Some("connections.traffic.error.replayBodyTooLarge"),
        "replayTimeout" => Some("connections.traffic.error.replayTimeout"),
        "replayConnectFailed" => Some("connections.traffic.error.replayConnectFailed"),
        "replayTlsFailed" => Some("connections.traffic.error.replayTlsFailed"),
        "replayResponseFailed" => Some("connections.traffic.error.replayResponseFailed"),
        "breakpointStopped" => Some("connections.traffic.error.breakpointStopped"),
        "bodyNotEditable" => Some("connections.traffic.error.bodyNotEditable"),
        "invalidAction" => Some("connections.traffic.error.invalidAction"),
        "invalidStatus" => Some("connections.traffic.error.invalidStatus"),
        "invalidReason" => Some("connections.traffic.error.invalidReason"),
        "tooManyHeaders" => Some("connections.traffic.error.tooManyHeaders"),
        "invalidHeader" => Some("connections.traffic.error.invalidHeader"),
        "headerTooLarge" => Some("connections.traffic.error.headerTooLarge"),
        "invalidUrl" => Some("connections.traffic.error.invalidUrl"),
        "invalidMethod" => Some("connections.traffic.error.invalidMethod"),
        "requestBodyTooLarge" => Some("connections.traffic.error.requestBodyTooLarge"),
        _ => None,
    }
}

pub(in crate::frontend) fn error_key(code: &str) -> &'static str {
    match code {
        "portUnavailable" => "connections.traffic.error.portUnavailable",
        "caUnavailable" => "connections.traffic.error.caUnavailable",
        "rootsUnavailable" => "connections.traffic.error.rootsUnavailable",
        "storeUnavailable" => "connections.traffic.error.storeUnavailable",
        "installFailed" => "connections.traffic.error.installFailed",
        "runtimeUnavailable" => "connections.traffic.error.runtimeUnavailable",
        "invalidPort" => "connections.traffic.error.invalidPort",
        "proxyStopped" => "connections.traffic.error.proxyStopped",
        "browserUnavailable" => "connections.traffic.error.browserUnavailable",
        "notProgram" => "connections.traffic.error.notProgram",
        "launchFailed" => "connections.traffic.error.launchFailed",
        "bodyTooLarge" => "connections.traffic.error.bodyTooLarge",
        "bodyIncomplete" => "connections.traffic.error.bodyIncomplete",
        "bodyDecodeFailed" => "connections.traffic.error.bodyDecodeFailed",
        "bodyWriteFailed" => "connections.traffic.error.bodyWriteFailed",
        "emptyBody" => "connections.traffic.noBody",
        "harTooLarge" => "connections.traffic.error.harTooLarge",
        "harReadFailed" => "connections.traffic.error.harReadFailed",
        "harInvalid" => "connections.traffic.error.harInvalid",
        "harTooManyEntries" => "connections.traffic.error.harTooManyEntries",
        "harEmpty" => "connections.traffic.error.harEmpty",
        "diagnosisWriteFailed" => "connections.traffic.error.diagnosisWriteFailed",
        "baselineWriteFailed" => "connections.traffic.error.baselineWriteFailed",
        "baselineReadFailed" => "connections.traffic.error.baselineReadFailed",
        "baselineInvalid" => "connections.traffic.error.baselineInvalid",
        "baselineVersion" => "connections.traffic.error.baselineVersion",
        "notBaseline" => "connections.traffic.error.baselineInvalid",
        "baselineTooLarge" => "connections.traffic.error.baselineTooLarge",
        "noTraffic" => "connections.traffic.error.noTraffic",
        "invalidRules" => "connections.traffic.error.invalidRules",
        "invalidLimit" => "connections.traffic.error.invalidLimit",
        "exportFailed" => "connections.traffic.error.exportFailed",
        "folderFailed" => "connections.traffic.error.folderFailed",
        "checkFailed" => "connections.traffic.error.checkFailed",
        "replay" | "replayFailed" => "connections.traffic.error.failed",
        "replayUnsupported" => "connections.traffic.error.replayUnsupported",
        "replayBodyTooLarge" => "connections.traffic.error.replayBodyTooLarge",
        "replayTimeout" => "connections.traffic.error.replayTimeout",
        "replayConnectFailed" => "connections.traffic.error.replayConnectFailed",
        "replayTlsFailed" => "connections.traffic.error.replayTlsFailed",
        "replayResponseFailed" => "connections.traffic.error.replayResponseFailed",
        "breakpointStopped" => "connections.traffic.error.breakpointStopped",
        "bodyNotEditable" => "connections.traffic.error.bodyNotEditable",
        "invalidAction" => "connections.traffic.error.invalidAction",
        "invalidStatus" => "connections.traffic.error.invalidStatus",
        "invalidReason" => "connections.traffic.error.invalidReason",
        "tooManyHeaders" => "connections.traffic.error.tooManyHeaders",
        "invalidHeader" => "connections.traffic.error.invalidHeader",
        "headerTooLarge" => "connections.traffic.error.headerTooLarge",
        "invalidUrl" => "connections.traffic.error.invalidUrl",
        "invalidMethod" => "connections.traffic.error.invalidMethod",
        "requestBodyTooLarge" => "connections.traffic.error.requestBodyTooLarge",
        _ => "connections.traffic.error.failed",
    }
}

/// One-line stage summary for a request row, with its largest measured stage.
fn timings_line(row: &Value) -> Option<String> {
    super::traffic_timing::timings_line(row)
}

fn compare_number(actual: Option<u64>, condition: &str) -> bool {
    let condition = condition.trim();
    if condition.is_empty() {
        return true;
    }
    let (op, value) = if let Some(rest) = condition.strip_prefix("!=") {
        ("!=", rest)
    } else if let Some(rest) = condition.strip_prefix(">=") {
        (">=", rest)
    } else if let Some(rest) = condition.strip_prefix("<=") {
        ("<=", rest)
    } else if let Some(rest) = condition.strip_prefix('>') {
        (">", rest)
    } else if let Some(rest) = condition.strip_prefix('<') {
        ("<", rest)
    } else if let Some(rest) = condition.strip_prefix('=') {
        ("=", rest)
    } else {
        ("=", condition)
    };
    let Ok(expected) = value.trim().parse::<u64>() else {
        return false;
    };
    match actual {
        Some(actual) => match op {
            "=" => actual == expected,
            "!=" => actual != expected,
            ">=" => actual >= expected,
            "<=" => actual <= expected,
            ">" => actual > expected,
            "<" => actual < expected,
            _ => false,
        },
        None => op == "!=",
    }
}

fn finding_detail(finding: &Value) -> String {
    let kind = text(finding, "kind");
    let count = finding["count"].as_u64().unwrap_or(0);
    let params = &finding["params"];
    match kind {
        "connectionFailed" | "tlsFailed" => {
            let message = finding["error"]
                .as_str()
                .map(|code| {
                    row_error_key(code)
                        .map(label)
                        .unwrap_or_else(|| code.to_owned())
                })
                .unwrap_or_else(|| label("connections.traffic.error.failed"));
            match finding["params"]["endReason"]
                .as_str()
                .filter(|reason| !reason.is_empty())
            {
                Some(reason) => format!(
                    "{message} · {}",
                    tr!(
                        "connections.traffic.endReason.detail",
                        reason = label(&format!("connections.traffic.endReason.{reason}"))
                    )
                ),
                None => message,
            }
        }
        "serverError" => tr!(
            "connections.traffic.diagnosis.detail.serverError",
            count = count
        ),
        "slowResponse" => {
            let samples = params["samples"].as_u64().unwrap_or(0);
            if finding["certainty"].as_str() == Some("insufficientSample") {
                tr!(
                    "connections.traffic.diagnosis.detail.slowLow",
                    samples = samples,
                    count = count
                )
            } else {
                tr!(
                    "connections.traffic.diagnosis.detail.slow",
                    p95 = params["p95Ms"].as_u64().unwrap_or(0),
                    samples = samples,
                    count = count
                )
            }
        }
        "certificateExpiring" => tr!(
            "connections.traffic.diagnosis.detail.certificateExpiring",
            days = params["daysLeft"].as_u64().unwrap_or(0)
        ),
        "userRule" => {
            let name = finding["ruleName"].as_str().unwrap_or("");
            let category = finding["ruleCategory"].as_str().unwrap_or("");
            if category.is_empty() {
                tr!("connections.traffic.diagnosis.detail.rule", name = name)
            } else {
                tr!(
                    "connections.traffic.diagnosis.detail.ruleCategory",
                    name = name,
                    category = category
                )
            }
        }
        _ => String::new(),
    }
}

fn finding_action(finding: &Value) -> String {
    if let Some(action) = finding["nextAction"]
        .as_str()
        .filter(|action| !action.is_empty())
    {
        return action.to_owned();
    }
    let kind = text(finding, "kind");
    label(&format!("connections.traffic.diagnosis.action.{kind}"))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum UrlPart {
    Scheme,
    Host,
    Path,
    Query,
    Fragment,
}

/// Splits a URL or host-and-path into the parts the list and detail header
/// colour: scheme, host, path, query and fragment.
fn url_parts(url: &str) -> Vec<(Range<usize>, UrlPart)> {
    let mut parts = Vec::new();
    let mut pos = 0;
    if let Some(index) = url.find("://") {
        let end = index + 3;
        parts.push((0..end, UrlPart::Scheme));
        pos = end;
    }
    let authority_end = if pos > 0 || !url.starts_with(['/', '?', '#']) {
        url[pos..]
            .find(['/', '?', '#'])
            .map_or(url.len(), |offset| pos + offset)
    } else {
        pos
    };
    if authority_end > pos {
        parts.push((pos..authority_end, UrlPart::Host));
        pos = authority_end;
    }
    let tail = &url[pos..];
    let path_end = tail
        .find(['?', '#'])
        .map_or(url.len(), |offset| pos + offset);
    if path_end > pos {
        parts.push((pos..path_end, UrlPart::Path));
    }
    let mut rest = path_end;
    if url.as_bytes().get(rest) == Some(&b'?') {
        let end = url[rest..]
            .find('#')
            .map_or(url.len(), |offset| rest + offset);
        if end > rest {
            parts.push((rest..end, UrlPart::Query));
        }
        rest = end;
    }
    if url.as_bytes().get(rest) == Some(&b'#') && url.len() > rest {
        parts.push((rest..url.len(), UrlPart::Fragment));
    }
    parts
}

fn url_highlights(url: &str, p: &Palette) -> Vec<(Range<usize>, HighlightStyle)> {
    url_parts(url)
        .into_iter()
        .map(|(range, part)| {
            let color = match part {
                UrlPart::Scheme => p.muted,
                UrlPart::Host => p.accent,
                UrlPart::Path => p.ink,
                UrlPart::Query => p.io,
                UrlPart::Fragment => p.muted,
            };
            (
                range,
                HighlightStyle {
                    color: Some(color),
                    ..Default::default()
                },
            )
        })
        .collect()
}

pub(in crate::frontend) fn address_of(status: &Value) -> String {
    let address = text(status, "address");
    if address.is_empty() {
        format!("127.0.0.1:{}", goodgood_app::traffic::DEFAULT_PORT)
    } else {
        address.to_string()
    }
}

fn address_port(typed: Option<&str>) -> u16 {
    typed
        .and_then(goodgood_app::traffic::parse_port)
        .unwrap_or(goodgood_app::traffic::DEFAULT_PORT)
}

fn status_label(row: &Value) -> String {
    match (row["status"].as_u64(), text(row, "reason")) {
        (Some(_), reason) if !reason.is_empty() => {
            format!("{} {reason}", status_text(row))
        }
        _ => status_text(row),
    }
}

pub(in crate::frontend) fn duration_ms_text(milliseconds: u64) -> String {
    if milliseconds < 1000 {
        format!("{milliseconds} ms")
    } else if milliseconds < 60_000 {
        format!("{:.1}s", milliseconds as f64 / 1000.)
    } else {
        format!(
            "{}m{}s",
            milliseconds / 60_000,
            (milliseconds % 60_000) / 1000
        )
    }
}

fn duration_text(row: &Value) -> String {
    match row["elapsedMs"].as_u64() {
        Some(milliseconds) => duration_ms_text(milliseconds),
        None if !boolean(row, "finished") => "…".into(),
        None => "—".into(),
    }
}

fn type_text(row: &Value) -> String {
    if boolean(row, "websocket") {
        return "WS".into();
    }
    let content_type = text(row, "contentType");
    if content_type.is_empty() {
        return "—".into();
    }
    let subtype = content_type.split('/').nth(1).unwrap_or(content_type);
    let subtype = subtype.split(';').next().unwrap_or(subtype).trim();
    match subtype.to_ascii_lowercase().as_str() {
        "javascript" | "x-javascript" | "ecmascript" => "JS".into(),
        "x-www-form-urlencoded" => "FORM".into(),
        "plain" => "TEXT".into(),
        "html" | "xhtml+xml" => "HTML".into(),
        "css" => "CSS".into(),
        "json" | "problem+json" | "ld+json" => "JSON".into(),
        "xml" | "xhtml" => "XML".into(),
        "svg+xml" | "png" | "jpeg" | "gif" | "webp" | "avif" => "IMG".into(),
        "octet-stream" | "pdf" | "zip" | "wasm" => "BIN".into(),
        _ => subtype.to_ascii_uppercase(),
    }
}

fn header_pairs(payload: &Value) -> Vec<(String, String)> {
    payload["headers"]
        .as_array()
        .map(|headers| {
            headers
                .iter()
                .filter_map(|line| {
                    let pair = line.as_array()?;
                    Some((
                        pair.first().and_then(Value::as_str)?.to_owned(),
                        pair.get(1)
                            .and_then(Value::as_str)
                            .unwrap_or_default()
                            .to_owned(),
                    ))
                })
                .collect()
        })
        .unwrap_or_default()
}

fn headers_text(headers: &[(String, String)]) -> String {
    headers
        .iter()
        .map(|(name, value)| format!("{name}: {value}"))
        .collect::<Vec<_>>()
        .join("\n")
}

fn cookies_of(headers: &[(String, String)], response: bool) -> Vec<(String, String)> {
    let mut cookies = Vec::new();
    for (name, value) in headers {
        if response && name.eq_ignore_ascii_case("set-cookie") {
            if let Some(first) = value.split(';').next()
                && let Some((cookie_name, cookie_value)) = first.split_once('=')
            {
                cookies.push((
                    cookie_name.trim().to_owned(),
                    cookie_value.trim().to_owned(),
                ));
            }
        } else if !response && name.eq_ignore_ascii_case("cookie") {
            for pair in value.split(';') {
                if let Some((cookie_name, cookie_value)) = pair.split_once('=') {
                    cookies.push((
                        cookie_name.trim().to_owned(),
                        cookie_value.trim().to_owned(),
                    ));
                }
            }
        }
    }
    cookies
}

fn query_pairs(url: &str) -> Vec<(String, String)> {
    url::Url::parse(url)
        .map(|url| {
            url.query_pairs()
                .map(|(name, value)| (name.into_owned(), value.into_owned()))
                .collect()
        })
        .unwrap_or_default()
}

fn pretty_json(text: &str) -> Option<String> {
    let value = serde_json::from_str::<Value>(text).ok()?;
    serde_json::to_string_pretty(&value).ok()
}

/// Escapes a value for Windows PowerShell's native argument passing: embedded
/// double quotes are escaped and backslashes before quotes or the closing quote
/// are doubled when PowerShell wraps an argument containing whitespace.
fn powershell_argument(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    let mut backslashes = 0usize;
    for ch in value.chars() {
        match ch {
            '\\' => {
                backslashes += 1;
                out.push('\\');
            }
            '"' => {
                for _ in 0..=backslashes {
                    out.push('\\');
                }
                out.push('"');
                backslashes = 0;
            }
            _ => {
                backslashes = 0;
                out.push(ch);
            }
        }
    }
    if value.chars().any(char::is_whitespace) {
        for _ in 0..backslashes {
            out.push('\\');
        }
    }
    out
}

/// PowerShell 5.1's native binder decides to wrap an argument in double quotes
/// only when it sees whitespace while it is not naively between quotes. When
/// the first quotes are escaped, its state can differ from the command-line
/// parser and the argument would be split; such commands use `Start-Process`
/// with a raw command line instead.
fn powershell_binder_safe(escaped: &str) -> bool {
    let mut quotes = 0usize;
    let mut whitespace = false;
    let mut wraps = false;
    for ch in escaped.chars() {
        if ch == '"' {
            quotes += 1;
        } else if ch.is_whitespace() {
            whitespace = true;
            if quotes.is_multiple_of(2) {
                wraps = true;
            }
        }
    }
    !whitespace || wraps
}

fn powershell_literal(value: &str) -> String {
    let mut quoted = String::with_capacity(value.len() + 2);
    quoted.push('\'');
    for ch in value.chars() {
        if matches!(ch, '\'' | '\u{2018}' | '\u{2019}' | '\u{201A}' | '\u{201B}') {
            quoted.push(ch);
        }
        quoted.push(ch);
    }
    quoted.push('\'');
    quoted
}

fn shell_quote(value: &str) -> String {
    powershell_literal(&powershell_argument(value))
}

/// One argument in the Windows command-line syntax parsed by curl.exe.
fn command_line_argument(value: &str) -> String {
    let mut out = String::with_capacity(value.len() + 2);
    out.push('"');
    let mut backslashes = 0usize;
    for ch in value.chars() {
        match ch {
            '\\' => {
                backslashes += 1;
                out.push('\\');
            }
            '"' => {
                for _ in 0..=backslashes {
                    out.push('\\');
                }
                out.push('"');
                backslashes = 0;
            }
            _ => {
                backslashes = 0;
                out.push(ch);
            }
        }
    }
    for _ in 0..backslashes {
        out.push('\\');
    }
    out.push('"');
    out
}

/// The selected exchange as a `curl.exe` command for PowerShell.
pub(in crate::frontend) fn traffic_curl(detail: &Value) -> String {
    let summary = &detail["summary"];
    let url = text(summary, "url");
    if url.is_empty() {
        return String::new();
    }
    let method = text(summary, "method").to_owned();
    let mut headers = Vec::new();
    for (name, value) in header_pairs(&detail["request"]) {
        let lower = name.to_ascii_lowercase();
        if matches!(
            lower.as_str(),
            "host"
                | "content-length"
                | "connection"
                | "keep-alive"
                | "proxy-connection"
                | "transfer-encoding"
                | "expect"
                | "accept-encoding"
                | "upgrade"
                | "sec-websocket-key"
                | "sec-websocket-version"
                | "sec-websocket-extensions"
        ) {
            continue;
        }
        headers.push((name, value));
    }
    let body = text(&detail["request"], "text").to_owned();
    let has_body = !body.is_empty() && !boolean(&detail["request"], "binary");
    let mut arguments: Vec<(Option<&'static str>, String)> = vec![(None, url.to_owned())];
    if !method.is_empty() && (method != "GET" || has_body) {
        arguments.push((Some("-X"), method));
    }
    for (name, value) in headers {
        arguments.push((Some("-H"), format!("{name}: {value}")));
    }
    if has_body {
        arguments.push((Some("--data-raw"), body));
    }
    let tokens: Vec<String> = arguments
        .iter()
        .flat_map(|(flag, value)| {
            flag.map(str::to_owned)
                .into_iter()
                .chain(std::iter::once(value.clone()))
        })
        .collect();
    if tokens
        .iter()
        .any(|argument| !powershell_binder_safe(&powershell_argument(argument)))
    {
        let line = arguments
            .iter()
            .map(|(flag, value)| match flag {
                Some(flag) => format!("{flag} {}", command_line_argument(value)),
                None => command_line_argument(value),
            })
            .collect::<Vec<_>>()
            .join(" ");
        return format!(
            "Start-Process -FilePath curl.exe -ArgumentList {} -NoNewWindow -Wait",
            powershell_literal(&line)
        );
    }
    let mut parts = vec!["curl.exe".to_owned()];
    for (flag, value) in &arguments {
        if let Some(flag) = flag {
            parts.push((*flag).to_owned());
        }
        parts.push(shell_quote(value));
    }
    parts.join(" ")
}

/// Whether replaying a request with `method` is safe without asking again.
pub(in crate::frontend) fn traffic_replay_safe(method: &str) -> bool {
    matches!(
        method.trim().to_ascii_uppercase().as_str(),
        "GET" | "HEAD" | "OPTIONS" | "TRACE"
    )
}

/// The request headers and body shown when asking before replaying an unsafe
/// request, shortened to keep the confirmation dialog readable.
pub(in crate::frontend) fn traffic_replay_preview(detail: &Value) -> String {
    let mut out = String::new();
    let headers = header_pairs(&detail["request"]);
    if !headers.is_empty() {
        out.push_str(&headers_text(&headers));
        out.push('\n');
    }
    let body = text(&detail["request"], "text");
    if !body.is_empty() && !boolean(&detail["request"], "binary") {
        out.push('\n');
        out.push_str(body);
    }
    let count = out.chars().count();
    let trimmed: String = out.chars().take(1200).collect();
    if trimmed.chars().count() < count {
        format!("{trimmed}…")
    } else {
        trimmed
    }
}

/// Adds `-host:<host>` to the search text unless that condition is present.
pub(in crate::frontend) fn traffic_hide_host_query(query: &str, host: &str) -> String {
    let host = host.trim();
    let mut tokens: Vec<String> = query.split_whitespace().map(str::to_owned).collect();
    if host.is_empty() {
        return tokens.join(" ");
    }
    let clause = format!("-host:{host}");
    if !tokens
        .iter()
        .any(|token| token.eq_ignore_ascii_case(&clause))
    {
        tokens.push(clause);
    }
    tokens.join(" ")
}

impl Desktop {
    /// Room for the list and details inside the traffic panel.
    fn traffic_available_width(&self, window: &Window) -> f32 {
        (f32::from(window.viewport_size().width) - self.side_nav_width() - PAGE_INSET).max(0.)
    }

    /// Whether the window is wide enough to show the request and response
    /// panes side by side instead of as tabs. Wide layouts give each pane
    /// `traffic_detail_width`, so the splitter resizes both right panes.
    pub(in crate::frontend) fn traffic_wide(&self, window: &Window) -> bool {
        traffic_wide_at(self.traffic_available_width(window))
    }

    /// A saved or dragged traffic details width within its limits, leaving
    /// room for the request list. In the wide layout the value is the width
    /// of each of the two detail panes.
    pub(in crate::frontend) fn clamp_traffic_detail_width(
        &self,
        width: f32,
        window: &Window,
    ) -> f32 {
        let width = if width.is_finite() {
            width.round()
        } else {
            DETAIL_DEFAULT_WIDTH
        };
        width.clamp(
            DETAIL_MIN_WIDTH,
            traffic_detail_upper(self.traffic_available_width(window)),
        )
    }

    pub(in crate::frontend) fn traffic_address(&self, cx: &App) -> String {
        if boolean(&self.traffic_status, "running") {
            return address_of(&self.traffic_status);
        }
        let typed = self
            .forms
            .get("trafficPort")
            .map(|input| input.read(cx).value().trim().to_owned());
        let port = address_port(typed.as_deref());
        format!("127.0.0.1:{port}")
    }

    /// Keeps a snapshot of the capture history: rows only when the revision
    /// changed, and the selected exchange's details when they changed.
    pub(in crate::frontend) fn traffic_arrived(
        &mut self,
        mut value: Value,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let rows = value["rows"].take();
        let diagnosis = value["diagnosis"].take();
        self.traffic_status = value["status"].clone();
        self.traffic_revision = self.traffic_status["revision"]
            .as_u64()
            .unwrap_or(self.traffic_revision);
        if diagnosis.is_object() {
            self.traffic_diagnosis = diagnosis;
        }
        if let Some(rows) = rows.as_array() {
            self.traffic_rows = Arc::new(rows.clone());
            if let Some(id) = self.traffic_selected
                && !self
                    .traffic_rows
                    .iter()
                    .any(|row| row["id"].as_u64() == Some(id))
            {
                self.traffic_selected = None;
                self.traffic_detail = None;
                self.traffic_detail_id = None;
                self.traffic_request_scroll = ScrollHandle::new();
                self.traffic_response_scroll = ScrollHandle::new();
            }
        }
        if let Some(id) = self.traffic_selected
            && let Some(row) = self
                .traffic_rows
                .iter()
                .find(|row| row["id"].as_u64() == Some(id))
        {
            let changed = self
                .traffic_detail
                .as_ref()
                .is_none_or(|detail| detail["summary"] != *row);
            if changed && !self.traffic_detail_loading {
                self.traffic_detail_loading = true;
                self.request(
                    "traffic_detail",
                    json!({"id": id}),
                    Some(&format!("trafficDetail.{id}")),
                    window,
                    cx,
                );
            }
        }
        self.traffic_debug_arrived(&value, window, cx);
        cx.notify();
    }

    #[allow(clippy::too_many_arguments)]
    fn traffic_toolbar(
        &self,
        methods: &[String],
        method: &str,
        status: &str,
        kind: &str,
        grouped: bool,
        all_collapsed: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let p = self.palette;
        let mono = theme::mono_font(cx);
        let owner = cx.entity().downgrade();
        let chip = |id: String,
                    text: String,
                    active: bool,
                    key: &'static str,
                    value: Value,
                    icon: Option<&'static str>|
         -> AnyElement {
            let view = owner.clone();
            let mono = mono.clone();
            let mut chip = div()
                .id(id)
                .h(px(22.))
                .px(px(7.))
                .rounded(px(4.))
                .flex()
                .items_center()
                .gap(px(4.))
                .border_1()
                .border_color(if active {
                    p.accent.opacity(0.55)
                } else {
                    p.stroke
                })
                .text_size(theme::font(11.))
                .font_family(mono)
                .cursor_pointer()
                .when(active, |d| {
                    d.bg(p.accent.opacity(0.15)).text_color(p.accent)
                })
                .when(!active, |d| {
                    d.text_color(p.muted)
                        .hover(move |s| s.bg(p.hover).text_color(p.ink))
                });
            if let Some(name) = icon {
                chip = chip.child(
                    theme::icon(name, if active { p.accent } else { p.muted }).size(px(12.)),
                );
            }
            chip.on_click(move |_, window, cx| {
                if let Some(view) = view.upgrade() {
                    view.update(cx, |this, cx| {
                        this.act(Action::Traffic(key.into(), value.clone()), window, cx);
                    });
                }
            })
            .child(text)
            .into_any_element()
        };
        let group_label = |text: String| {
            div()
                .w(px(42.))
                .flex_shrink_0()
                .text_size(theme::font(10.))
                .text_color(p.faint)
                .child(text)
                .into_any_element()
        };
        let mut methods_row = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(4.))
            .child(group_label(label("connections.traffic.column.method")));
        methods_row = methods_row.child(chip(
            "traffic-method-filter-all".into(),
            label("connections.traffic.allMethods"),
            method.is_empty(),
            "method",
            json!(""),
            None,
        ));
        for item in methods {
            methods_row = methods_row.child(chip(
                format!("traffic-method-filter-{item}"),
                item.clone(),
                method.eq_ignore_ascii_case(item),
                "method",
                json!(item),
                None,
            ));
        }
        let mut kind_row = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(4.))
            .child(group_label(label("connections.traffic.kindFilter.label")))
            .child(chip(
                "traffic-kind-filter-all".into(),
                label("connections.traffic.kindFilter.all"),
                kind.is_empty(),
                "kind",
                json!(""),
                None,
            ));
        for item in ["api", "sse", "ws", "error", "matched", "static", "document"] {
            kind_row = kind_row.child(chip(
                format!("traffic-kind-filter-{item}"),
                label(&format!("connections.traffic.kindFilter.{item}")),
                kind.eq_ignore_ascii_case(item),
                "kind",
                json!(item),
                None,
            ));
        }
        let mut status_row = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(4.))
            .child(group_label(label("connections.traffic.column.status")))
            .child(chip(
                "traffic-status-filter-all".into(),
                label("connections.traffic.allMethods"),
                status.is_empty(),
                "status",
                json!(""),
                None,
            ));
        for class in ["2xx", "3xx", "4xx", "5xx"] {
            status_row = status_row.child(chip(
                format!("traffic-status-filter-{class}"),
                class.to_owned(),
                status.eq_ignore_ascii_case(class),
                "status",
                json!(class),
                None,
            ));
        }
        status_row = status_row
            .child(chip(
                "traffic-status-filter-err".into(),
                label("connections.traffic.filterError"),
                status == "err",
                "status",
                json!("err"),
                None,
            ))
            .child(div().w(px(1.)).h(px(16.)).flex_shrink_0().bg(p.stroke))
            .child(chip(
                "traffic-view-list".into(),
                label("connections.traffic.viewList"),
                !grouped,
                "grouped",
                json!(false),
                Some("ListIcon"),
            ))
            .child(chip(
                "traffic-view-tree".into(),
                label("connections.traffic.viewTree"),
                grouped,
                "grouped",
                json!(true),
                Some("TreeIcon"),
            ));
        if grouped {
            let (key, icon) = if all_collapsed {
                ("expandAll", "ExpandAllIcon")
            } else {
                ("collapseAll", "CollapseAllIcon")
            };
            status_row = status_row.child(chip(
                format!("traffic-groups-{key}"),
                label(if all_collapsed {
                    "common.expand"
                } else {
                    "common.collapse"
                }),
                false,
                key,
                Value::Null,
                Some(icon),
            ));
        }
        div()
            .flex_shrink_0()
            .flex()
            .flex_col()
            .gap(px(4.))
            .px(px(8.))
            .py(px(5.))
            .border_b_1()
            .border_color(p.stroke)
            .child(methods_row)
            .child(kind_row)
            .child(status_row)
            .into_any_element()
    }

    fn traffic_diagnosis_panel(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let diagnosis = self.traffic_diagnosis.clone();
        if !diagnosis.is_object() {
            return None;
        }
        let p = self.palette;
        let owner = cx.entity().downgrade();
        let mono = theme::mono_font(cx);
        let chip = |id: String,
                    text: String,
                    action: &'static str,
                    value: Value,
                    active: bool|
         -> AnyElement {
            let view = owner.clone();
            let mut chip = div()
                .id(id)
                .h(px(22.))
                .px(px(7.))
                .rounded(px(4.))
                .flex()
                .items_center()
                .gap(px(4.))
                .border_1()
                .border_color(if active {
                    p.accent.opacity(0.55)
                } else {
                    p.stroke
                })
                .text_size(theme::font(11.))
                .font_family(mono.clone())
                .cursor_pointer()
                .when(active, |d| {
                    d.bg(p.accent.opacity(0.15)).text_color(p.accent)
                })
                .when(!active, |d| {
                    d.text_color(p.muted)
                        .hover(move |s| s.bg(p.hover).text_color(p.ink))
                });
            chip = chip.on_click(move |_, window, cx| {
                if let Some(view) = view.upgrade() {
                    view.update(cx, |this, cx| {
                        this.act(Action::Traffic(action.into(), value.clone()), window, cx);
                    });
                }
            });
            chip.child(text).into_any_element()
        };
        let findings = diagnosis["findings"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        let hosts = diagnosis["hosts"].as_array().cloned().unwrap_or_default();
        let active: Vec<Value> = findings
            .iter()
            .filter(|finding| !finding["knownService"].as_bool().unwrap_or(false))
            .cloned()
            .collect();
        let known: Vec<Value> = findings
            .iter()
            .filter(|finding| finding["knownService"].as_bool().unwrap_or(false))
            .cloned()
            .collect();
        let coverage = &diagnosis["coverage"];
        let rows = coverage["rows"].as_u64().unwrap_or(0);
        let limit = coverage["limit"].as_u64().unwrap_or(400);
        let dropped = coverage["dropped"].as_u64().unwrap_or(0);
        let running = coverage["running"].as_bool().unwrap_or(false);

        let mut panel = div()
            .flex_shrink_0()
            .flex()
            .flex_col()
            .gap(px(4.))
            .px(px(10.))
            .py(px(6.))
            .border_b_1()
            .border_color(p.stroke)
            .bg(p.control_face);
        let mut header = div().flex().flex_wrap().items_center().gap(px(5.));
        header = header
            .child(chip(
                "traffic-diagnosis-toggle".into(),
                format!(
                    "{} · {}",
                    label("connections.traffic.diagnosis.title"),
                    tr!(
                        "connections.traffic.diagnosis.summary",
                        findings = active.len(),
                        hosts = hosts.len()
                    )
                ),
                "diagnosisToggle",
                Value::Null,
                self.traffic_diagnosis_open,
            ))
            .child(chip(
                "traffic-diagnosis-export".into(),
                label("connections.traffic.diagnosis.exportJson"),
                "exportDiagnosis",
                Value::Null,
                false,
            ))
            .child(chip(
                "traffic-diagnosis-har".into(),
                label("connections.traffic.diagnosis.exportHarRedacted"),
                "exportHarRedacted",
                Value::Null,
                false,
            ))
            .child(chip(
                "traffic-baseline-save".into(),
                label("connections.traffic.diagnosis.saveBaseline"),
                "saveBaseline",
                Value::Null,
                false,
            ))
            .child(chip(
                "traffic-baseline-compare".into(),
                label("connections.traffic.diagnosis.compareBaseline"),
                "compareBaseline",
                Value::Null,
                false,
            ))
            .child(chip(
                "traffic-baseline-limits".into(),
                label("connections.traffic.diagnosis.limits"),
                "limitsToggle",
                Value::Null,
                self.traffic_limits_open,
            ))
            .child(chip(
                "traffic-rules-toggle".into(),
                label("connections.traffic.diagnosis.rules"),
                "rulesToggle",
                Value::Null,
                self.traffic_rules_open,
            ));
        panel = panel.child(header);
        if let Some(report) = &self.traffic_baseline {
            let mut block = div()
                .flex()
                .flex_col()
                .gap(px(3.))
                .px(px(8.))
                .py(px(5.))
                .rounded(px(4.))
                .border_1()
                .border_color(p.stroke)
                .bg(p.layer)
                .text_size(theme::font(11.));
            let mut counts_line = div().flex().flex_wrap().items_center().gap(px(8.)).child(
                div()
                    .font_weight(theme::LABEL_WEIGHT)
                    .text_color(p.ink)
                    .child(label("connections.traffic.diagnosis.baselineTitle")),
            );
            if let Some(counts) = report["counts"].as_object() {
                for key in [
                    "errorIncreased",
                    "slower",
                    "disappeared",
                    "new",
                    "insufficientSample",
                    "same",
                ] {
                    counts_line = counts_line.child(div().text_color(p.muted).child(format!(
                        "{} {}",
                        label(&format!("connections.traffic.diagnosis.verdict.{key}")),
                        counts.get(key).and_then(Value::as_u64).unwrap_or(0)
                    )));
                }
            }
            counts_line = counts_line.child(chip(
                "traffic-baseline-clear".into(),
                label("connections.traffic.diagnosis.clearBaseline"),
                "clearBaseline",
                Value::Null,
                false,
            ));
            block = block.child(counts_line);
            if let Some(routes) = report["routes"].as_array() {
                let mut list = div().flex().flex_col().gap(px(2.));
                for route in routes.iter().take(40) {
                    let verdict = text(route, "verdict");
                    let color = match verdict {
                        "errorIncreased" | "disappeared" => p.danger,
                        "slower" => p.io,
                        "new" => p.network,
                        _ => p.muted,
                    };
                    let mut extra = String::new();
                    if let Some(delta) = route["latencyDeltaMs"].as_i64()
                        && verdict == "slower"
                    {
                        extra = format!(
                            " · {}",
                            tr!(
                                "connections.traffic.diagnosis.verdict.slowDelta",
                                ms = delta,
                                percent = route["latencyDeltaPercent"]
                                    .as_f64()
                                    .unwrap_or(0.)
                                    .round()
                                    .max(0.) as i64
                            )
                        );
                    } else if let Some(delta) = route["errorRateDelta"].as_f64()
                        && verdict == "errorIncreased"
                    {
                        extra = format!(
                            " · {}",
                            tr!(
                                "connections.traffic.diagnosis.verdict.errorDelta",
                                percent = (delta * 100.).max(0.).round() as i64
                            )
                        );
                    }
                    list = list.child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .font_family(mono.clone())
                            .child(div().w(px(110.)).flex_shrink_0().text_color(color).child(
                                label(&format!("connections.traffic.diagnosis.verdict.{verdict}")),
                            ))
                            .child(
                                div()
                                    .min_w_0()
                                    .flex_1()
                                    .truncate()
                                    .text_color(p.muted)
                                    .child(format!(
                                        "{} {}{}",
                                        text(route, "method"),
                                        text(route, "host"),
                                        text(route, "path")
                                    )),
                            )
                            .child(div().flex_shrink_0().text_color(color).child(extra)),
                    );
                }
                block = block.child(div().max_h(px(140.)).overflow_y_scrollbar().child(list));
            }
            panel = panel.child(block);
        }
        if !self.traffic_diagnosis_open {
            return Some(panel.into_any_element());
        }
        let note = if rows == 0 {
            label(if running {
                "connections.traffic.diagnosis.coverageEmpty"
            } else {
                "connections.traffic.diagnosis.coverageStopped"
            })
        } else {
            label("connections.traffic.diagnosis.coverageProxyOnly")
        };
        let mut coverage_line = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_2()
            .text_size(theme::font(11.))
            .text_color(p.muted)
            .child(note);
        if dropped > 0 {
            coverage_line = coverage_line.child(tr!(
                "connections.traffic.diagnosis.coverageLimit",
                limit = limit,
                dropped = dropped
            ));
        }
        panel = panel.child(coverage_line);
        if self.traffic_limits_open {
            let mut editor = div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_2()
                .px(px(8.))
                .py(px(5.))
                .rounded(px(4.))
                .border_1()
                .border_color(p.stroke)
                .bg(p.layer)
                .text_size(theme::font(11.));
            for (key, label_key) in [
                ("trafficLimitLatencyMs", "limitLatencyMs"),
                ("trafficLimitLatencyPercent", "limitLatencyPercent"),
                ("trafficLimitErrorPercent", "limitErrorPercent"),
            ] {
                if let Some(input) = self.forms.get(key).cloned() {
                    editor = editor.child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(4.))
                            .child(div().text_color(p.muted).child(label(&format!(
                                "connections.traffic.diagnosis.{label_key}"
                            ))))
                            .child(div().w(px(64.)).child(self.text_field(
                                &input,
                                widgets::input(&input),
                                widgets::Field::Boxed,
                                label(&format!("connections.traffic.diagnosis.{label_key}")).into(),
                                false,
                                window,
                                cx,
                            ))),
                    );
                }
            }
            editor = editor
                .child(chip(
                    "traffic-limits-apply".into(),
                    label("connections.traffic.diagnosis.apply"),
                    "limitsApply",
                    Value::Null,
                    false,
                ))
                .child(chip(
                    "traffic-limits-close".into(),
                    label("connections.traffic.diagnosis.close"),
                    "limitsClose",
                    Value::Null,
                    false,
                ));
            panel = panel.child(editor);
        }
        if self.traffic_rules_open {
            let mut editor = div()
                .flex()
                .flex_col()
                .gap(px(4.))
                .px(px(8.))
                .py(px(5.))
                .rounded(px(4.))
                .border_1()
                .border_color(p.stroke)
                .bg(p.layer)
                .text_size(theme::font(11.));
            editor = editor
                .child(
                    div()
                        .text_color(p.ink)
                        .child(label("connections.traffic.diagnosis.rulesTitle")),
                )
                .child(
                    div()
                        .text_color(p.muted)
                        .child(label("connections.traffic.diagnosis.rulesHint")),
                );
            if let Some(input) = self.forms.get("trafficRules").cloned() {
                editor = editor.child(self.text_field(
                    &input,
                    widgets::input(&input),
                    widgets::Field::Boxed,
                    label("connections.traffic.diagnosis.rulesHint").into(),
                    false,
                    window,
                    cx,
                ));
            }
            let mut buttons = div().flex().items_center().gap(px(5.));
            buttons = buttons
                .child(chip(
                    "traffic-rules-apply".into(),
                    label("connections.traffic.diagnosis.apply"),
                    "rulesApply",
                    Value::Null,
                    false,
                ))
                .child(chip(
                    "traffic-rules-close".into(),
                    label("connections.traffic.diagnosis.close"),
                    "rulesClose",
                    Value::Null,
                    false,
                ));
            editor = editor.child(buttons);
            if let Some(error) = &self.traffic_rules_error {
                editor = editor.child(div().text_color(p.danger).child(label(
                    if error == "invalidJson" {
                        "connections.traffic.diagnosis.invalidJson"
                    } else {
                        "connections.traffic.error.invalidRules"
                    },
                )));
            }
            if let Some(errors) = diagnosis["ruleErrors"].as_array()
                && !errors.is_empty()
            {
                editor = editor.child(div().text_color(p.io).child(tr!(
                    "connections.traffic.diagnosis.ruleErrorCount",
                    count = errors.len()
                )));
                for error in errors.iter().take(8) {
                    let index = error["index"].as_u64().unwrap_or(0) + 1;
                    let reason = text(error, "reason");
                    let reason_text =
                        label(&format!("connections.traffic.diagnosis.ruleError.{reason}"));
                    editor = editor.child(div().text_color(p.io).child(tr!(
                        "connections.traffic.diagnosis.ruleErrorItem",
                        index = index,
                        reason = reason_text
                    )));
                }
            }
            panel = panel.child(editor);
        }
        let card = |finding: &Value| -> AnyElement {
            let id = text(finding, "id").to_owned();
            let host = text(finding, "host").to_owned();
            let kind = text(finding, "kind").to_owned();
            let severity = text(finding, "severity").to_owned();
            let certainty = text(finding, "certainty").to_owned();
            let known = finding["knownService"].as_bool().unwrap_or(false);
            let count = finding["count"].as_u64().unwrap_or(0);
            let color = match severity.as_str() {
                "actionNeeded" => p.danger,
                "attention" => p.io,
                _ => p.muted,
            };
            let evidence = finding["evidenceIds"]
                .as_array()
                .map(|ids| {
                    ids.iter()
                        .filter_map(Value::as_u64)
                        .map(|id| id.to_string())
                        .collect::<Vec<_>>()
                        .join(",")
                })
                .unwrap_or_default();
            let detail = finding_detail(finding);
            let action = finding_action(finding);
            let mut card = div()
                .id(format!("traffic-finding-{id}"))
                .flex()
                .flex_col()
                .gap(px(2.))
                .px(px(8.))
                .py(px(5.))
                .rounded(px(4.))
                .border_1()
                .border_color(p.stroke)
                .bg(p.layer)
                .text_size(theme::font(11.));
            let mut line = div().flex().flex_wrap().items_center().gap(px(6.));
            line = line
                .child(
                    div()
                        .font_family(mono.clone())
                        .font_weight(theme::LABEL_WEIGHT)
                        .text_color(color)
                        .child(label(&format!("connections.traffic.diagnosis.kind.{kind}"))),
                )
                .child(div().text_color(color).child(label(&format!(
                    "connections.traffic.diagnosis.severity.{severity}"
                ))))
                .child(div().text_color(p.muted).child(label(&format!(
                    "connections.traffic.diagnosis.certainty.{certainty}"
                ))));
            let filter_view = owner.clone();
            let host_filter = host.clone();
            line = line
                .child(
                    div()
                        .id(format!("traffic-finding-host-{id}"))
                        .cursor_pointer()
                        .font_family(mono.clone())
                        .text_color(p.ink)
                        .hover(move |s| s.text_color(p.accent))
                        .child(host.clone())
                        .on_click(move |_, window, cx| {
                            if let Some(view) = filter_view.upgrade() {
                                view.update(cx, |this, cx| {
                                    this.act(
                                        Action::Traffic("hostFilter".into(), json!(host_filter)),
                                        window,
                                        cx,
                                    );
                                });
                            }
                        }),
                )
                .child(div().text_color(p.muted).child(format!("×{count}")));
            if !evidence.is_empty() {
                let query = format!("ids:{evidence}");
                line = line.child(chip(
                    format!("traffic-finding-evidence-{id}"),
                    label("connections.traffic.diagnosis.evidence"),
                    "findingFilter",
                    json!({"query": query}),
                    false,
                ));
            }
            let known_target = host.to_ascii_lowercase();
            line = line.child(chip(
                format!("traffic-finding-known-{id}"),
                label(if known {
                    "connections.traffic.diagnosis.unmarkKnown"
                } else {
                    "connections.traffic.diagnosis.markKnown"
                }),
                "toggleKnown",
                json!(known_target),
                known,
            ));
            card = card.child(line);
            if !detail.is_empty() {
                card = card.child(div().text_color(p.ink).child(detail));
            }
            if !action.is_empty() {
                card = card.child(div().text_color(p.muted).child(action));
            }
            card.into_any_element()
        };
        if active.is_empty() {
            panel = panel.child(
                div()
                    .text_size(theme::font(11.))
                    .text_color(p.muted)
                    .child(label("connections.traffic.diagnosis.noFindings")),
            );
        } else {
            let mut list = div().flex().flex_col().gap(px(3.));
            for finding in &active {
                list = list.child(card(finding));
            }
            panel = panel.child(list);
        }
        if !known.is_empty() {
            let known_chip = chip(
                "traffic-known-toggle".into(),
                tr!(
                    "connections.traffic.diagnosis.knownSection",
                    count = known.len()
                ),
                "knownToggle",
                Value::Null,
                self.traffic_known_open,
            );
            panel = panel.child(known_chip);
            if self.traffic_known_open {
                let mut list = div().flex().flex_col().gap(px(3.));
                for finding in &known {
                    list = list.child(card(finding));
                }
                panel = panel.child(list);
            }
        }
        if !hosts.is_empty() {
            let selected_host = self
                .query
                .trim()
                .strip_prefix("host:")
                .filter(|host| !host.is_empty() && !host.chars().any(char::is_whitespace))
                .map(str::to_owned);
            let mut hosts_head = div()
                .flex()
                .items_center()
                .gap(px(6.))
                .text_size(theme::font(11.))
                .font_weight(theme::LABEL_WEIGHT)
                .text_color(p.muted)
                .child(label("connections.traffic.diagnosis.hostsTitle"))
                .child(chip(
                    "traffic-hosts-all".into(),
                    label("connections.traffic.diagnosis.hostAll"),
                    "hostAll",
                    Value::Null,
                    selected_host.is_none(),
                ));
            if let Some(host) = &selected_host {
                hosts_head = hosts_head.child(
                    div()
                        .min_w_0()
                        .truncate()
                        .font_family(mono.clone())
                        .text_color(p.accent)
                        .child(host.clone()),
                );
            }
            panel = panel.child(hosts_head);
            let head_cell = |key: &str, width: Option<Pixels>| {
                div()
                    .min_w_0()
                    .when_some(width, |d, width| d.w(width).flex_shrink_0().text_right())
                    .when(width.is_none(), |d| d.flex_1())
                    .text_size(theme::font(10.))
                    .text_color(p.muted)
                    .child(label(key))
            };
            let stat_head = |name: &'static str| {
                div()
                    .w(px(46.))
                    .flex_shrink_0()
                    .text_right()
                    .text_size(theme::font(10.))
                    .text_color(p.muted)
                    .child(name)
            };
            let mut table = div().flex().flex_col().min_w(px(580.));
            table = table.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .px(px(6.))
                    .h(px(20.))
                    .border_b_1()
                    .border_color(p.stroke)
                    .child(head_cell("connections.traffic.diagnosis.hostColumn", None))
                    .child(head_cell(
                        "connections.traffic.diagnosis.requestsColumn",
                        Some(px(54.)),
                    ))
                    .child(head_cell(
                        "connections.traffic.diagnosis.errorsColumn",
                        Some(px(84.)),
                    ))
                    .child(stat_head("P50"))
                    .child(stat_head("P95"))
                    .child(stat_head("P99"))
                    .child(head_cell(
                        "connections.traffic.diagnosis.statusColumn",
                        Some(px(116.)),
                    )),
            );
            for host in &hosts {
                let name = text(host, "host").to_owned();
                let requests = host["requests"].as_u64().unwrap_or(0);
                let errors = host["errors"].as_u64().unwrap_or(0);
                let completed = host["completed"].as_u64().unwrap_or(0);
                let sufficient = host["sampleSufficient"].as_bool().unwrap_or(false);
                let rate = host["errorRate"]
                    .as_f64()
                    .map(|rate| (rate * 100.).round() as u64)
                    .unwrap_or(0);
                let known_host = host["knownService"].as_bool().unwrap_or(false);
                let active = selected_host.as_deref() == Some(name.as_str());
                let p50 = host["p50Ms"]
                    .as_u64()
                    .map(duration_ms_text)
                    .unwrap_or_else(|| "-".into());
                let p95 = host["p95Ms"]
                    .as_u64()
                    .map(duration_ms_text)
                    .unwrap_or_else(|| "-".into());
                let p99 = host["p99Ms"]
                    .as_u64()
                    .map(duration_ms_text)
                    .unwrap_or_else(|| "-".into());
                let low = !sufficient && completed > 0;
                let (status_text, status_color) = match (low, known_host) {
                    (true, true) => (
                        format!(
                            "{} · {}",
                            tr!("connections.traffic.diagnosis.hostLow", samples = completed),
                            label("connections.traffic.diagnosis.knownBadge")
                        ),
                        p.io,
                    ),
                    (true, false) => (
                        tr!("connections.traffic.diagnosis.hostLow", samples = completed),
                        p.io,
                    ),
                    (false, true) => (label("connections.traffic.diagnosis.knownBadge"), p.muted),
                    (false, false) => (label("connections.traffic.diagnosis.hostOk"), p.muted),
                };
                let click_view = owner.clone();
                let target = name.clone();
                let mut row = div()
                    .id(format!("traffic-host-{name}"))
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .px(px(6.))
                    .h(px(24.))
                    .rounded(px(3.))
                    .text_size(theme::font(11.))
                    .cursor_pointer()
                    .when(active, |d| d.bg(p.accent.opacity(0.12)))
                    .hover(move |s| s.bg(p.hover))
                    .on_click(move |_, window, cx| {
                        if let Some(view) = click_view.upgrade() {
                            view.update(cx, |this, cx| {
                                this.act(
                                    Action::Traffic(
                                        if active {
                                            "hostAll".into()
                                        } else {
                                            "hostFilter".into()
                                        },
                                        if active { Value::Null } else { json!(target) },
                                    ),
                                    window,
                                    cx,
                                );
                            });
                        }
                    })
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .font_family(mono.clone())
                            .text_color(if active { p.accent } else { p.ink })
                            .child(name.clone()),
                    )
                    .child(
                        div()
                            .w(px(54.))
                            .flex_shrink_0()
                            .text_right()
                            .text_color(p.muted)
                            .child(requests.to_string()),
                    )
                    .child(
                        div()
                            .w(px(84.))
                            .flex_shrink_0()
                            .text_right()
                            .text_color(if errors > 0 { p.danger } else { p.muted })
                            .child(if errors > 0 {
                                format!("{errors} · {rate}%")
                            } else {
                                "0".to_owned()
                            }),
                    );
                for value in [p50, p95, p99] {
                    row = row.child(
                        div()
                            .w(px(46.))
                            .flex_shrink_0()
                            .text_right()
                            .font_family(mono.clone())
                            .text_color(p.muted)
                            .child(value),
                    );
                }
                row = row.child(
                    div()
                        .w(px(116.))
                        .flex_shrink_0()
                        .min_w_0()
                        .truncate()
                        .text_color(status_color)
                        .child(status_text),
                );
                table = table.child(row);
            }
            panel = panel.child(
                div()
                    .max_h(px(150.))
                    .overflow_y_scrollbar()
                    .child(div().overflow_x_scrollbar().child(table)),
            );
        }
        Some(panel.into_any_element())
    }

    pub(in crate::frontend) fn traffic_view(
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
        let ca_trusted = boolean(&status, "caTrusted");
        let ca_path = text(&status, "caPath");
        let method_filter = self.traffic_method.clone();
        let status_filter = self.traffic_status_class.clone();
        let kind_filter = self.traffic_kind.clone();
        let grouped = self.traffic_grouped;
        let collapsed = self.traffic_collapsed.clone();
        let matched_ids = super::traffic_kind::diagnosis_matched_ids(&self.traffic_diagnosis);
        let filtered = !self.query.trim().is_empty()
            || !method_filter.is_empty()
            || !status_filter.is_empty()
            || !kind_filter.is_empty();
        let shown = super::traffic_kind::traffic_items_with(
            &self.traffic_rows,
            &self.query,
            &method_filter,
            &status_filter,
            &kind_filter,
            &matched_ids,
            grouped,
            &collapsed,
        );
        let shown_count = super::traffic_kind::traffic_filter_indices_with(
            &self.traffic_rows,
            &self.query,
            &method_filter,
            &status_filter,
            &kind_filter,
            &matched_ids,
        )
        .len();
        let total_rows = self.traffic_rows.len();
        let hidden_count = total_rows.saturating_sub(shown_count);
        let window_range = traffic_window_with(
            &self.traffic_rows,
            &self.query,
            &method_filter,
            &status_filter,
            &kind_filter,
            &matched_ids,
        )
        .unwrap_or((0, 1));
        let methods = traffic_methods(&self.traffic_rows, &method_filter);
        let hosts: Vec<String> = shown
            .iter()
            .filter_map(|item| match item {
                TrafficItem::Group { host, .. } => Some(host.clone()),
                TrafficItem::Row { .. } => None,
            })
            .collect();
        let all_collapsed = !hosts.is_empty() && hosts.iter().all(|host| collapsed.contains(host));

        // Shared capture status strip: proxy, address, CA trust, count and
        // pause or pending state, with errors over them.
        let strip = self.capture_status_strip(window, cx);

        // The request list: flat or a domain tree with waterfall bars, newest
        // first and narrowed by the search box and method filter.
        let toolbar = self.traffic_toolbar(
            &methods,
            &method_filter,
            &status_filter,
            &kind_filter,
            grouped,
            all_collapsed,
            cx,
        );
        let list = if shown.is_empty() {
            let message = if !running {
                tr!("connections.traffic.startHint", address = address.clone())
            } else if filtered {
                label("connections.traffic.noMatch")
            } else {
                tr!("connections.traffic.empty", address = address.clone())
            };
            div()
                .flex_1()
                .flex()
                .items_center()
                .justify_center()
                .px_6()
                .text_center()
                .text_size(theme::font(13.))
                .text_color(p.muted)
                .child(message)
                .into_any_element()
        } else {
            let rows = self.traffic_rows.clone();
            let entries = Arc::new(shown.clone());
            let collapsed = collapsed.clone();
            let matched_ids = Arc::new(matched_ids.clone());
            let selected = self.traffic_selected;
            let focused = self.traffic_focus.as_ref().map(|(id, _)| *id);
            let compare = self.traffic_compare;
            let owner = cx.entity().downgrade();
            let base = self.traffic_scroll.0.borrow().base_handle.clone();
            let mut header = div()
                .w_full()
                .flex_shrink_0()
                .h(px(HEADER_HEIGHT))
                .flex()
                .items_center()
                .gap(px(CELL_GAP))
                .px(px(10.))
                .border_b_1()
                .border_color(p.stroke)
                .text_size(theme::font(11.))
                .text_color(p.muted);
            if grouped {
                header = header.child(div().w(px(BRANCH_WIDTH)).flex_shrink_0());
            }
            header = header
                .child(
                    div()
                        .w(px(METHOD_WIDTH))
                        .flex_shrink_0()
                        .truncate()
                        .child(label("connections.traffic.column.method")),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .child(label("connections.traffic.column.url")),
                )
                .child(
                    div()
                        .w(px(TYPE_WIDTH))
                        .flex_shrink_0()
                        .truncate()
                        .child(label("connections.traffic.column.type")),
                )
                .child(
                    div()
                        .w(px(STATUS_WIDTH))
                        .flex_shrink_0()
                        .text_right()
                        .truncate()
                        .child(label("connections.traffic.column.status")),
                )
                .child(
                    div()
                        .w(px(SIZE_WIDTH))
                        .flex_shrink_0()
                        .text_right()
                        .truncate()
                        .child(label("connections.traffic.column.size")),
                )
                .child(
                    div()
                        .w(px(DURATION_WIDTH))
                        .flex_shrink_0()
                        .text_right()
                        .truncate()
                        .child(label("connections.traffic.column.duration")),
                )
                .child(
                    div()
                        .w(px(WATERFALL_WIDTH))
                        .flex_shrink_0()
                        .truncate()
                        .child(label("connections.traffic.column.waterfall")),
                );
            let list = uniform_list("traffic-rows", entries.len(), {
                move |range: Range<usize>, _window, cx| {
                    let mono = theme::mono_font(cx);
                    range
                        .filter_map(|index| {
                            let item = entries.get(index)?;
                            match item {
                                TrafficItem::Group {
                                    host,
                                    count,
                                    size,
                                    start,
                                    end,
                                } => {
                                    let expanded = !collapsed.contains(host);
                                    let view = owner.clone();
                                    let toggle_host = host.clone();
                                    Some(
                                        div()
                                            .id(format!("traffic-group-{host}"))
                                            .w_full()
                                            .h(px(ROW_HEIGHT))
                                            .flex()
                                            .items_center()
                                            .gap(px(CELL_GAP))
                                            .px(px(10.))
                                            .overflow_hidden()
                                            .text_size(theme::font(12.))
                                            .text_color(p.ink)
                                            .bg(p.control_face)
                                            .border_b_1()
                                            .border_color(p.stroke)
                                            .hover(move |s| s.bg(p.hover))
                                            .cursor_pointer()
                                            .on_click(move |_, window, cx| {
                                                if let Some(view) = view.upgrade() {
                                                    view.update(cx, |this, cx| {
                                                        this.act(
                                                            Action::Traffic(
                                                                "group".into(),
                                                                json!(toggle_host),
                                                            ),
                                                            window,
                                                            cx,
                                                        );
                                                    });
                                                }
                                            })
                                            .child(
                                                theme::icon(
                                                    if expanded {
                                                        "ChevronDown"
                                                    } else {
                                                        "ChevronRight"
                                                    },
                                                    p.muted,
                                                )
                                                .size(px(13.))
                                                .flex_shrink_0(),
                                            )
                                            .child(
                                                div()
                                                    .flex_1()
                                                    .min_w_0()
                                                    .flex()
                                                    .items_center()
                                                    .gap(px(6.))
                                                    .child(
                                                        div()
                                                            .flex_1()
                                                            .min_w_0()
                                                            .font_weight(theme::LABEL_WEIGHT)
                                                            .text_color(p.ink)
                                                            .truncate()
                                                            .child(host.clone()),
                                                    )
                                                    .child(
                                                        div()
                                                            .flex_shrink_0()
                                                            .text_size(theme::font(11.))
                                                            .text_color(p.muted)
                                                            .truncate()
                                                            .child(tr!(
                                                                "connections.traffic.groupCount",
                                                                count = *count
                                                            )),
                                                    ),
                                            )
                                            .child(
                                                div()
                                                    .w(px(SIZE_WIDTH))
                                                    .flex_shrink_0()
                                                    .text_right()
                                                    .truncate()
                                                    .font_family(mono.clone())
                                                    .text_color(p.muted)
                                                    .child(theme::bytes(*size as f64, false)),
                                            )
                                            .child(
                                                div()
                                                    .w(px(DURATION_WIDTH))
                                                    .flex_shrink_0()
                                                    .text_right()
                                                    .truncate()
                                                    .font_family(mono.clone())
                                                    .text_color(p.muted)
                                                    .font_features(theme::tabular())
                                                    .child(duration_ms_text(
                                                        end.saturating_sub(*start),
                                                    )),
                                            )
                                            .child(waterfall_track(
                                                &p,
                                                *start,
                                                *end,
                                                window_range,
                                                p.accent.opacity(0.55),
                                            )),
                                    )
                                }
                                TrafficItem::Row { index: at, nested } => {
                                    let row = rows.get(*at)?;
                                    let id = row["id"].as_u64().unwrap_or(0);
                                    let selected = selected == Some(id);
                                    let highlighted = focused == Some(id);
                                    let color = status_color(row, &p);
                                    let method = text(row, "method").to_owned();
                                    let display = if grouped {
                                        let path = text(row, "path");
                                        if path.is_empty() {
                                            "/".into()
                                        } else {
                                            path.to_owned()
                                        }
                                    } else {
                                        format!("{}{}", text(row, "host"), text(row, "path"))
                                    };
                                    let failed = row["error"]
                                        .as_str()
                                        .is_some_and(|error| !error.is_empty());
                                    let (start, end) = row_span(row);
                                    let highlights = url_highlights(&display, &p);
                                    let copy_url = display.clone();
                                    let copy_view = owner.clone();
                                    let copy_tip = label("connections.traffic.copyUrl");
                                    let view = owner.clone();
                                    let menu_view = owner.clone();
                                    let menu_host = text(row, "host").to_owned();
                                    let menu_url = text(row, "url").to_owned();
                                    let compare_menu = match compare {
                                        Some(current) if current == id => {
                                            label("connections.traffic.compareClear")
                                        }
                                        Some(_) => label("connections.traffic.compare"),
                                        None => label("connections.traffic.comparePick"),
                                    };
                                    let mut line = div()
                                        .id(("traffic-row", index))
                                        .w_full()
                                        .h(px(ROW_HEIGHT))
                                        .flex()
                                        .items_center()
                                        .gap(px(CELL_GAP))
                                        .px(px(10.))
                                        .overflow_hidden()
                                        .text_size(theme::font(12.))
                                        .text_color(p.ink)
                                        .when(selected, |row| row.bg(p.hover_strong))
                                        .when(highlighted, |row| row.bg(p.accent.opacity(0.18)))
                                        .when(!selected && !highlighted, |row| {
                                            row.hover(move |s| s.bg(p.hover))
                                        })
                                        .cursor_pointer()
                                        .on_click(move |_, window, cx| {
                                            if let Some(view) = view.upgrade() {
                                                view.update(cx, |this, cx| {
                                                    this.act(
                                                        Action::Traffic(
                                                            "select".into(),
                                                            json!({"id": id}),
                                                        ),
                                                        window,
                                                        cx,
                                                    );
                                                });
                                            }
                                        })
                                        .on_mouse_down(
                                            MouseButton::Right,
                                            move |event: &MouseDownEvent, window, cx| {
                                                cx.stop_propagation();
                                                if let Some(view) = menu_view.upgrade() {
                                                    let items = vec![
                                                        MenuItem::new(
                                                            label("connections.traffic.replay"),
                                                            Action::Traffic(
                                                                "composeFrom".into(),
                                                                json!({"id": id}),
                                                            ),
                                                        )
                                                        .icon("RefreshIcon"),
                                                        MenuItem::new(
                                                            compare_menu.clone(),
                                                            Action::Traffic(
                                                                "compare".into(),
                                                                json!({"id": id}),
                                                            ),
                                                        )
                                                        .icon("TransferIcon"),
                                                        MenuItem::separator(),
                                                        MenuItem::new(
                                                            label("connections.traffic.hideHost"),
                                                            Action::Traffic(
                                                                "hideHost".into(),
                                                                json!(menu_host),
                                                            ),
                                                        )
                                                        .icon("EyeOffIcon"),
                                                        MenuItem::new(
                                                            label("connections.traffic.copyUrl"),
                                                            Action::Copy(
                                                                menu_url.clone(),
                                                                "connections.copied.url",
                                                            ),
                                                        )
                                                        .icon("CopyIcon"),
                                                    ];
                                                    view.update(cx, |this, cx| {
                                                        this.open_popup_at(
                                                            items,
                                                            event.position,
                                                            window,
                                                            cx,
                                                        );
                                                    });
                                                }
                                            },
                                        );
                                    if grouped {
                                        line = line.child(
                                            div()
                                                .w(px(BRANCH_WIDTH))
                                                .flex_shrink_0()
                                                .text_color(p.faint)
                                                .child(if *nested { "└" } else { "" }),
                                        );
                                    }
                                    Some(
                                        line.child(
                                            div()
                                                .w(px(3.))
                                                .h(px(14.))
                                                .rounded(px(2.))
                                                .flex_shrink_0()
                                                .mr(px(-3.))
                                                .bg(color),
                                        )
                                        .child(
                                            div()
                                                .w(px(METHOD_WIDTH))
                                                .flex_shrink_0()
                                                .font_weight(theme::LABEL_WEIGHT)
                                                .text_color(if failed { p.danger } else { p.ink })
                                                .truncate()
                                                .child(method),
                                        )
                                        .when_some(
                                            debug::traffic_debug_badge(row, &p),
                                            |line, badge| line.child(badge),
                                        )
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .flex()
                                                .items_center()
                                                .gap(px(3.))
                                                .child(
                                                    div().flex_1().min_w_0().truncate().child(
                                                        StyledText::new(display.clone())
                                                            .with_highlights(highlights),
                                                    ),
                                                )
                                                .child(super::traffic_kind::traffic_badges(
                                                    row,
                                                    &matched_ids,
                                                    id,
                                                    &p,
                                                ))
                                                .child(
                                                    gpui_kit::base::Button::new((
                                                        "traffic-row-copy",
                                                        index,
                                                    ))
                                                    .flex_shrink_0()
                                                    .h(px(20.))
                                                    .w(px(20.))
                                                    .rounded(px(4.))
                                                    .flex()
                                                    .items_center()
                                                    .justify_center()
                                                    .hover(move |style| style.bg(p.hover))
                                                    .tooltip(move |window, cx| {
                                                        widgets::tooltip(
                                                            copy_tip.clone(),
                                                            window,
                                                            cx,
                                                        )
                                                    })
                                                    .child(
                                                        theme::icon("CopyIcon", p.muted)
                                                            .size(px(11.)),
                                                    )
                                                    .on_click(move |_, window, cx| {
                                                        if let Some(view) = copy_view.upgrade() {
                                                            view.update(cx, |this, cx| {
                                                                this.act(
                                                                    Action::Copy(
                                                                        copy_url.clone(),
                                                                        "connections.copied.url",
                                                                    ),
                                                                    window,
                                                                    cx,
                                                                );
                                                            });
                                                        }
                                                    })
                                                    .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                                        cx.stop_propagation()
                                                    }),
                                                ),
                                        )
                                        .child(
                                            div()
                                                .w(px(TYPE_WIDTH))
                                                .flex_shrink_0()
                                                .truncate()
                                                .font_family(mono.clone())
                                                .text_color(p.muted)
                                                .child(type_text(row)),
                                        )
                                        .child(
                                            div()
                                                .w(px(STATUS_WIDTH))
                                                .flex_shrink_0()
                                                .text_right()
                                                .truncate()
                                                .font_family(mono.clone())
                                                .text_color(color)
                                                .child(status_text(row)),
                                        )
                                        .child(
                                            div()
                                                .w(px(SIZE_WIDTH))
                                                .flex_shrink_0()
                                                .text_right()
                                                .truncate()
                                                .font_family(mono.clone())
                                                .text_color(p.muted)
                                                .font_features(theme::tabular())
                                                .child(theme::bytes(
                                                    row["responseSize"].as_f64().unwrap_or(0.),
                                                    false,
                                                )),
                                        )
                                        .child({
                                            let mut cell = gpui_kit::base::Button::new((
                                                "traffic-row-duration",
                                                *at,
                                            ))
                                            .flex_shrink_0()
                                            .w(px(DURATION_WIDTH))
                                            .h(px(ROW_HEIGHT))
                                            .rounded(px(4.))
                                            .flex()
                                            .items_center()
                                            .justify_end()
                                            .child(
                                                div()
                                                    .truncate()
                                                    .font_family(mono.clone())
                                                    .text_size(theme::font(12.))
                                                    .text_color(p.muted)
                                                    .font_features(theme::tabular())
                                                    .child(duration_text(row)),
                                            );
                                            if let Some(tip) = timings_line(row) {
                                                cell = cell.tooltip(move |window, cx| {
                                                    widgets::tooltip(tip.clone(), window, cx)
                                                });
                                            }
                                            cell
                                        })
                                        .child(
                                            waterfall_track(&p, start, end, window_range, color),
                                        ),
                                    )
                                }
                            }
                        })
                        .collect::<Vec<_>>()
                }
            })
            .size_full()
            .with_sizing_behavior(ListSizingBehavior::Auto)
            .track_scroll(&self.traffic_scroll);
            let accent = p.accent;
            div()
                .flex_1()
                .min_w_0()
                .min_h_0()
                .flex()
                .flex_col()
                .when(filtered, |d| {
                    d.child(div().h(px(2.)).flex_shrink_0().bg(accent.opacity(0.55)))
                })
                .child(header)
                .child(
                    div()
                        .relative()
                        .flex_1()
                        .min_h_0()
                        .child(list)
                        .child(scrollbar::scrollbar("traffic-scrollbar", &base, p.dark)),
                )
                .into_any_element()
        };
        let count_notice = filtered.then(|| {
            div()
                .flex_shrink_0()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_2()
                .px_2()
                .py_1()
                .border_b_1()
                .border_color(p.stroke)
                .bg(p.accent.opacity(0.08))
                .text_size(theme::font(11.))
                .text_color(p.muted)
                .child(tr!(
                    "connections.traffic.filter.count",
                    total = total_rows,
                    shown = shown_count
                ))
                .when(hidden_count > 0, |d| {
                    d.child(tr!(
                        "connections.traffic.filter.hidden",
                        hidden = hidden_count
                    ))
                })
                .child(
                    self.btn_small(
                        "traffic-clear-filters",
                        label("connections.traffic.filter.clear"),
                        Some("CloseIcon"),
                        widgets::Tone::Ghost,
                    )
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.act(
                            Action::Traffic("clearFilters".into(), Value::Null),
                            window,
                            cx,
                        );
                    })),
                )
                .into_any_element()
        });
        let left = div()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .flex()
            .flex_col()
            .child(toolbar)
            .when_some(count_notice, |d, notice| d.child(notice))
            .child(list);

        let wide = self.traffic_wide(window);
        let detail_width = self.clamp_traffic_detail_width(self.traffic_detail_width, window);
        let detail = if wide {
            self.traffic_detail_wide(cx)
        } else {
            self.traffic_detail_pane(cx)
        };
        let detail_total = if wide {
            detail_width * 2. + THREE_PANE_DIVIDER
        } else {
            detail_width
        };
        let splitter = self.traffic_detail_splitter(window, cx);
        let guide = self
            .traffic_guide
            .then(|| self.traffic_guide_panel(&address, &status, running, ca_trusted, cx));
        let debug_bar = self.traffic_debug_bar(cx);
        let mut panel = div()
            .flex_1()
            .min_h_0()
            .mx(px(12.))
            .flex()
            .flex_col()
            .border_1()
            .border_color(if filtered {
                p.accent.opacity(0.7)
            } else {
                p.stroke
            })
            .rounded(px(8.))
            .overflow_hidden()
            .bg(p.layer)
            .child(strip)
            .child(debug_bar);
        if let Some(debug_view) = self.traffic_debug_view(window, cx) {
            panel = panel.child(debug_view);
        }
        if let Some(diagnosis_panel) = self.traffic_diagnosis_panel(window, cx) {
            panel = panel.child(diagnosis_panel);
        }
        if let Some(guide) = guide {
            panel = panel.child(guide);
        }
        panel
            .child(
                div().flex_1().min_h_0().flex().child(left).child(
                    div()
                        .relative()
                        .w(px(detail_total))
                        .flex_shrink_0()
                        .h_full()
                        .flex()
                        .flex_col()
                        .border_l_1()
                        .border_color(p.stroke)
                        .child(detail)
                        .child(splitter),
                ),
            )
            .when(!running, |d| {
                d.child(
                    div()
                        .flex_shrink_0()
                        .px_3()
                        .py_1p5()
                        .border_t_1()
                        .border_color(p.stroke)
                        .text_size(theme::font(12.))
                        .text_color(p.muted)
                        .truncate()
                        .child(tr!(
                            "connections.traffic.caPath",
                            path = if ca_path.is_empty() {
                                label("format.missing")
                            } else {
                                ca_path.to_string()
                            }
                        )),
                )
            })
            .into_any_element()
    }

    /// The page strip's capture scope summary, which opens the scope and TLS
    /// bypass editor. An overlap between the two lists is shown as a caution.
    pub(super) fn traffic_scope_summary(&self, cx: &mut Context<Self>) -> AnyElement {
        let scope = crate::frontend::traffic_scope::saved_scope(self.data.get("settings"));
        let mode = if scope.mode == goodgood_app::traffic::ScopeMode::Targeted {
            tr!(
                "connections.traffic.scope.summaryTargeted",
                count = scope.target_hosts.len()
            )
        } else {
            label("connections.traffic.scope.summaryAll")
        };
        let bypass = tr!(
            "connections.traffic.scope.summaryBypass",
            count = scope.bypass_hosts.len()
        );
        let overlaps = crate::frontend::traffic_scope::overlap(&scope);
        let tone = if !overlaps.is_empty() {
            widgets::Tone::Plain
        } else if self.traffic_scope_open {
            widgets::Tone::Accent
        } else {
            widgets::Tone::Ghost
        };
        let text = if overlaps.is_empty() {
            format!("{mode} · {bypass}")
        } else {
            format!("{mode} · {bypass} ⚠")
        };
        self.btn_small("traffic-scope-open", text, None, tone)
            .on_click(cx.listener(|this, _, window, cx| {
                this.act(
                    Action::Traffic("scopeToggle".into(), Value::Null),
                    window,
                    cx,
                );
            }))
            .into_any_element()
    }

    /// How a browser or app reaches the capture proxy, shown above the list
    /// until the user hides it from the page bar.
    pub(in crate::frontend) fn traffic_guide_panel(
        &self,
        address: &str,
        status: &Value,
        running: bool,
        ca_trusted: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let p = self.palette;
        let mono = theme::mono_font(cx);
        let step = |number: &'static str, title: String, body: String| {
            div()
                .flex_1()
                .min_w(px(230.))
                .flex()
                .flex_col()
                .gap(px(4.))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .child(
                            div()
                                .w(px(18.))
                                .h(px(18.))
                                .flex_shrink_0()
                                .rounded(px(9.))
                                .bg(p.accent.opacity(0.14))
                                .flex()
                                .items_center()
                                .justify_center()
                                .font_family(mono.clone())
                                .text_size(theme::font(11.))
                                .text_color(p.accent)
                                .child(number),
                        )
                        .child(
                            div()
                                .font_weight(theme::LABEL_WEIGHT)
                                .text_size(theme::font(12.))
                                .text_color(p.ink)
                                .child(title),
                        ),
                )
                .child(
                    div()
                        .text_size(theme::font(12.))
                        .text_color(p.muted)
                        .child(body),
                )
        };
        let browser = self
            .btn_small(
                "traffic-open-browser",
                label("connections.traffic.guide.openChrome"),
                Some("GlobeIcon"),
                widgets::Tone::Accent,
            )
            .inert_dimmed(!running || self.traffic_busy)
            .on_click(cx.listener(|this, _, window, cx| {
                this.act(Action::Traffic("browser".into(), Value::Null), window, cx);
            }));
        let other_app = self
            .btn_small(
                "traffic-open-app",
                label("connections.traffic.guide.openApp"),
                Some("PlayIcon"),
                widgets::Tone::Plain,
            )
            .inert_dimmed(!running || self.traffic_busy)
            .on_click(cx.listener(|this, _, window, cx| {
                this.act(Action::Traffic("app".into(), Value::Null), window, cx);
            }));
        let certificate: AnyElement = if ca_trusted {
            div()
                .flex()
                .items_center()
                .gap(px(5.))
                .text_size(theme::font(12.))
                .text_color(p.network)
                .child(theme::icon("ShieldIcon", p.network).size(px(13.)))
                .child(label("connections.traffic.guide.installed"))
                .into_any_element()
        } else {
            self.btn_small(
                "traffic-guide-ca",
                label("connections.traffic.installCa"),
                Some("ShieldIcon"),
                widgets::Tone::Plain,
            )
            .inert(self.traffic_busy)
            .on_click(cx.listener(|this, _, window, cx| {
                this.act(Action::Traffic("ca".into(), Value::Null), window, cx);
            }))
            .into_any_element()
        };
        let step_one = step(
            "1",
            label("connections.traffic.guide.step1Title"),
            tr!(
                "connections.traffic.guide.step1",
                address = address.to_owned()
            ),
        );
        let step_two = step(
            "2",
            label("connections.traffic.guide.step2Title"),
            tr!(
                "connections.traffic.guide.step2",
                address = address.to_owned()
            ),
        )
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(6.))
                .child(browser)
                .child(other_app),
        );
        let step_three = step(
            "3",
            label("connections.traffic.guide.step3Title"),
            label("connections.traffic.guide.step3"),
        )
        .child(certificate);
        let ca_path = text(status, "caPath");
        let no_proxy = text(status, "noProxy");
        let existing_no_proxy = (!no_proxy.is_empty()).then_some(no_proxy);
        let powershell =
            goodgood_app::proxy_app::powershell_environment(address, ca_path, existing_no_proxy);
        let cmd = goodgood_app::proxy_app::cmd_environment(address, ca_path, existing_no_proxy);
        let powershell_copy = powershell.clone();
        let cmd_copy = cmd.clone();
        let copy_powershell = self
            .btn_small(
                "traffic-copy-powershell",
                label("connections.traffic.guide.copyPowerShell"),
                Some("CopyIcon"),
                widgets::Tone::Plain,
            )
            .inert_dimmed(!running)
            .on_click(cx.listener(move |this, _, window, cx| {
                this.act(
                    Action::Copy(powershell_copy.clone(), "connections.copied.env"),
                    window,
                    cx,
                );
            }));
        let copy_cmd = self
            .btn_small(
                "traffic-copy-cmd",
                label("connections.traffic.guide.copyCmd"),
                Some("CopyIcon"),
                widgets::Tone::Plain,
            )
            .inert_dimmed(!running)
            .on_click(cx.listener(move |this, _, window, cx| {
                this.act(
                    Action::Copy(cmd_copy.clone(), "connections.copied.env"),
                    window,
                    cx,
                );
            }));
        let env_section = div()
            .flex()
            .flex_col()
            .gap(px(4.))
            .child(
                div()
                    .font_weight(theme::LABEL_WEIGHT)
                    .text_size(theme::font(12.))
                    .text_color(p.ink)
                    .child(label("connections.traffic.guide.envTitle")),
            )
            .child(
                div()
                    .text_size(theme::font(12.))
                    .text_color(p.muted)
                    .whitespace_normal()
                    .child(label("connections.traffic.guide.envHint")),
            )
            .child(
                div()
                    .font_family(mono.clone())
                    .text_size(theme::font(11.))
                    .text_color(p.ink)
                    .whitespace_normal()
                    .child(powershell),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(6.))
                    .child(copy_powershell)
                    .child(copy_cmd),
            );
        div()
            .flex_shrink_0()
            .flex()
            .flex_col()
            .gap(px(8.))
            .px_3()
            .py_3()
            .border_b_1()
            .border_color(p.stroke)
            .bg(p.layer)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .child(theme::icon("InfoIcon", p.accent).size(px(15.)))
                    .child(
                        div()
                            .font_weight(theme::LABEL_WEIGHT)
                            .text_size(theme::font(13.))
                            .text_color(p.ink)
                            .child(label("connections.traffic.guide.title")),
                    )
                    .child(
                        div().ml_auto().child(
                            self.btn_small(
                                "traffic-guide-close",
                                label("common.close"),
                                Some("CloseIcon"),
                                widgets::Tone::Ghost,
                            )
                            .on_click(cx.listener(
                                |this, _, window, cx| {
                                    this.act(
                                        Action::Traffic("guide".into(), Value::Null),
                                        window,
                                        cx,
                                    );
                                },
                            )),
                        ),
                    ),
            )
            .child(
                div()
                    .text_size(theme::font(12.))
                    .text_color(p.muted)
                    .child(label("connections.traffic.guide.intro")),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_x(px(24.))
                    .gap_y(px(12.))
                    .children([step_one, step_two, step_three]),
            )
            .child(
                div()
                    .flex()
                    .items_start()
                    .gap(px(6.))
                    .text_size(theme::font(11.))
                    .text_color(p.caution)
                    .child(theme::icon("WarningIcon", p.caution).size(px(13.)))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .whitespace_normal()
                            .child(label("connections.traffic.guide.appWarning")),
                    ),
            )
            .child(env_section)
            .into_any_element()
    }

    /// The handle on the details pane's left edge: drag it, use the arrow
    /// keys, Home or End, or double-click to go back to the default width.
    fn traffic_detail_splitter(&self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let p = self.palette;
        let focus = window
            .use_keyed_state("traffic-detail-splitter-focus", cx, |_, cx| {
                cx.focus_handle().tab_stop(true)
            })
            .read(cx)
            .clone();
        let dragging = self
            .drag
            .as_ref()
            .is_some_and(|(kind, _, _)| kind == "traffic-detail");
        let shown = dragging || focus.is_focused(window);
        let anchors = self.ui.anchors.clone();
        let grip = div()
            .absolute()
            .top(relative(0.5))
            .mt(px(-16.))
            .left_0()
            .w(px(2.))
            .h(px(32.))
            .rounded(px(1.))
            .bg(if dragging {
                p.accent
            } else {
                theme::token("stroke-strong", p.dark)
            })
            .when(!shown, |grip| {
                grip.opacity(0.)
                    .group_hover("traffic-detail-splitter", |style| style.opacity(1.))
            });
        div()
            .id("traffic-detail-splitter")
            .group("traffic-detail-splitter")
            .absolute()
            .top_0()
            .bottom_0()
            .left(px(-1.))
            .w(px(8.))
            .cursor_col_resize()
            .track_focus(&focus)
            .role(Role::Splitter)
            .aria_label(label("connections.traffic.resizeDetail"))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &MouseDownEvent, window, cx| {
                    if event.click_count >= 2 {
                        this.drag = None;
                        this.traffic_detail_width =
                            this.clamp_traffic_detail_width(DETAIL_DEFAULT_WIDTH, window);
                        this.prefs
                            .set("trafficDetailWidth", this.traffic_detail_width);
                    } else {
                        let current =
                            this.clamp_traffic_detail_width(this.traffic_detail_width, window);
                        this.drag = Some(("traffic-detail".into(), event.position, current));
                    }
                    cx.stop_propagation();
                    cx.notify();
                }),
            )
            .when(self.options.test, |d| {
                d.child(
                    canvas(
                        move |bounds, _, _| {
                            anchors
                                .borrow_mut()
                                .insert("traffic-detail-splitter".into(), bounds);
                        },
                        |_, _, _, _| {},
                    )
                    .absolute()
                    .inset_0(),
                )
            })
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                let step = if this.traffic_wide(window) {
                    KEY_STEP / 2.
                } else {
                    KEY_STEP
                };
                let width = match event.keystroke.key.as_str() {
                    "left" => this.traffic_detail_width + step,
                    "right" => this.traffic_detail_width - step,
                    "home" => DETAIL_MIN_WIDTH,
                    "end" => DETAIL_MAX_WIDTH,
                    _ => return,
                };
                this.traffic_detail_width = this.clamp_traffic_detail_width(width, window);
                this.prefs
                    .set("trafficDetailWidth", this.traffic_detail_width);
                cx.stop_propagation();
                cx.notify();
            }))
            .child(grip)
            .into_any_element()
    }

    /// Side-by-side comparison of two requests in the details area: the two
    /// summaries on top and request/response headers and bodies aligned by
    /// line, with JSON bodies formatted by the host.
    fn traffic_diff_pane(&self, diff: &Value, cx: &mut Context<Self>) -> AnyElement {
        let p = self.palette;
        let mono = theme::mono_font(cx);
        let request_line = |tag: &'static str, summary: &Value| {
            div()
                .flex()
                .items_center()
                .gap(px(6.))
                .min_w_0()
                .child(
                    div()
                        .w(px(78.))
                        .flex_shrink_0()
                        .text_size(theme::font(11.))
                        .text_color(p.faint)
                        .truncate()
                        .child(label(tag)),
                )
                .child(
                    div()
                        .flex_shrink_0()
                        .font_weight(theme::LABEL_WEIGHT)
                        .text_color(p.ink)
                        .child(text(summary, "method").to_owned()),
                )
                .child(
                    div()
                        .flex_shrink_0()
                        .font_family(mono.clone())
                        .text_color(status_color(summary, &p))
                        .child(status_text(summary)),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .font_family(mono.clone())
                        .text_color(p.muted)
                        .truncate()
                        .child(text(summary, "url").to_owned()),
                )
        };
        let header = div()
            .flex_shrink_0()
            .flex()
            .flex_col()
            .gap(px(5.))
            .px_3()
            .pt_3()
            .pb_2()
            .border_b_1()
            .border_color(p.stroke)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .font_weight(theme::LABEL_WEIGHT)
                            .text_size(theme::font(13.))
                            .text_color(p.ink)
                            .child(label("connections.traffic.compareTitle")),
                    )
                    .child(
                        div().ml_auto().child(
                            self.btn_small(
                                "traffic-diff-close",
                                label("common.close"),
                                Some("CloseIcon"),
                                widgets::Tone::Ghost,
                            )
                            .on_click(cx.listener(
                                |this, _, window, cx| {
                                    this.act(
                                        Action::Traffic("diffClose".into(), Value::Null),
                                        window,
                                        cx,
                                    );
                                },
                            )),
                        ),
                    ),
            )
            .child(request_line("connections.traffic.compareA", &diff["a"]))
            .child(request_line("connections.traffic.compareB", &diff["b"]));
        let delta = &diff["delta"];
        let mut delta_line = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_2()
            .text_size(theme::font(11.))
            .text_color(p.muted);
        if delta["statusChanged"].as_bool() == Some(true) {
            delta_line = delta_line.child(format!(
                "{} {} → {}",
                label("connections.traffic.compareStatusChanged"),
                delta["statusA"]
                    .as_u64()
                    .map(|status| status.to_string())
                    .unwrap_or_else(|| label("format.missing")),
                delta["statusB"]
                    .as_u64()
                    .map(|status| status.to_string())
                    .unwrap_or_else(|| label("format.missing")),
            ));
        }
        if let Some(change) = delta["elapsedDeltaMs"].as_i64()
            && change != 0
        {
            delta_line = delta_line.child(
                div()
                    .text_color(if delta["slower"].as_bool() == Some(true) {
                        p.danger
                    } else {
                        p.muted
                    })
                    .child(format!(
                        "{} {:+} ms",
                        label("connections.traffic.compareElapsedChanged"),
                        change
                    )),
            );
        }
        if delta["errorChanged"].as_bool() == Some(true) {
            let error_name = |value: &Value| {
                value
                    .as_str()
                    .filter(|code| !code.is_empty())
                    .map(|code| {
                        row_error_key(code)
                            .map(label)
                            .unwrap_or_else(|| code.to_owned())
                    })
                    .unwrap_or_else(|| label("connections.traffic.compareNoError"))
            };
            delta_line = delta_line.child(div().text_color(p.danger).child(format!(
                "{} {} → {}",
                label("connections.traffic.compareErrorChanged"),
                error_name(&delta["errorA"]),
                error_name(&delta["errorB"]),
            )));
        }
        if let Some(change) = delta["sizeDelta"].as_i64()
            && change != 0
        {
            delta_line = delta_line.child(format!(
                "{} {:+}",
                label("connections.traffic.compareSizeChanged"),
                change
            ));
        }
        let header = header.child(delta_line);
        let section = |title: &'static str, empty_key: &'static str, data: &Value| -> AnyElement {
            let changed = boolean(data, "changed");
            let rows = data["rows"].as_array().map(Vec::as_slice).unwrap_or(&[]);
            let mut block = div().flex().flex_col().gap(px(3.)).child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .font_weight(theme::LABEL_WEIGHT)
                            .text_color(p.muted)
                            .child(label(title)),
                    )
                    .child(
                        div()
                            .text_size(theme::font(11.))
                            .text_color(if changed { p.io } else { p.faint })
                            .child(label(if changed {
                                "connections.traffic.compareDifferent"
                            } else {
                                "connections.traffic.compareSame"
                            })),
                    ),
            );
            if rows.is_empty() {
                return block
                    .child(div().text_color(p.faint).child(label(empty_key)))
                    .into_any_element();
            }
            let mut grid = div().flex().flex_col().gap(px(1.));
            for row in rows {
                let kind = text(row, "kind");
                let (marker, marker_color, left_bg, right_bg) = match kind {
                    "removed" => ("−", p.danger, Some(p.danger.opacity(0.14)), None),
                    "added" => ("+", p.network, None, Some(p.network.opacity(0.14))),
                    "changed" => (
                        "~",
                        p.io,
                        Some(p.danger.opacity(0.14)),
                        Some(p.network.opacity(0.14)),
                    ),
                    _ => (" ", p.faint, None, None),
                };
                let cell = |value: Option<&str>, background: Option<Hsla>| {
                    let mut cell = div()
                        .flex_1()
                        .min_w_0()
                        .px(px(4.))
                        .py(px(1.))
                        .rounded(px(3.))
                        .font_family(mono.clone())
                        .text_color(p.ink)
                        .whitespace_normal()
                        .child(value.unwrap_or("").to_owned());
                    if let Some(color) = background {
                        cell = cell.bg(color);
                    }
                    cell
                };
                grid = grid.child(
                    div()
                        .flex()
                        .items_start()
                        .gap(px(6.))
                        .min_w_0()
                        .child(
                            div()
                                .w(px(10.))
                                .flex_shrink_0()
                                .text_color(marker_color)
                                .child(marker),
                        )
                        .child(cell(row["left"].as_str(), left_bg))
                        .child(div().w(px(1.)).flex_shrink_0().bg(p.stroke))
                        .child(cell(row["right"].as_str(), right_bg)),
                );
            }
            block = block.child(grid);
            block.into_any_element()
        };
        let body = div()
            .id("traffic-diff")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .track_scroll(&self.traffic_detail_scroll)
            .flex()
            .flex_col()
            .gap(px(12.))
            .p_3()
            .pr(px(scrollbar::SIZE + 10.))
            .text_size(theme::font(12.))
            .text_color(p.ink)
            .child(section(
                "connections.traffic.requestHeaders",
                "connections.traffic.noHeaders",
                &diff["requestHeaders"],
            ))
            .child(section(
                "connections.traffic.responseHeaders",
                "connections.traffic.noHeaders",
                &diff["responseHeaders"],
            ))
            .child(section(
                "connections.traffic.requestBody",
                "connections.traffic.noBody",
                &diff["requestBody"],
            ))
            .child(section(
                "connections.traffic.responseBody",
                "connections.traffic.noBody",
                &diff["responseBody"],
            ));
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(header)
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .child(body)
                    .child(scrollbar::scrollbar(
                        "traffic-diff-scrollbar",
                        &self.traffic_detail_scroll,
                        p.dark,
                    )),
            )
            .into_any_element()
    }

    /// The placeholder shown instead of exchange details when nothing is
    /// selected or the selected exchange has not arrived yet.
    fn traffic_detail_placeholder(&self) -> Option<AnyElement> {
        let p = self.palette;
        if self.traffic_selected.is_none() {
            return Some(
                div()
                    .flex_1()
                    .flex()
                    .items_center()
                    .justify_center()
                    .px_5()
                    .text_center()
                    .text_size(theme::font(13.))
                    .text_color(p.muted)
                    .child(label("connections.traffic.selectHint"))
                    .into_any_element(),
            );
        }
        let message = if self.traffic_detail_loading {
            label("connections.traffic.loading")
        } else {
            label("connections.traffic.selectHint")
        };
        self.traffic_detail.is_none().then(|| {
            div()
                .flex_1()
                .flex()
                .items_center()
                .justify_center()
                .px_5()
                .text_center()
                .text_size(theme::font(13.))
                .text_color(p.muted)
                .child(message)
                .into_any_element()
        })
    }

    /// The selected exchange's method, status, timing, URL and actions. It is
    /// shared by the narrow tabbed pane and both wide detail columns.
    fn traffic_detail_head(&self, summary: &Value, cx: &mut Context<Self>) -> AnyElement {
        let p = self.palette;
        let method = text(summary, "method").to_owned();
        let url = text(summary, "url").to_owned();
        let highlights = url_highlights(&url, &p);
        let color = status_color(summary, &p);
        let mut actions = div().flex().items_center().gap_1().ml_auto();
        let selected_id = summary["id"].as_u64();
        let comparing = self.traffic_compare;
        let compare_label = match (comparing, selected_id) {
            (None, _) => label("connections.traffic.comparePick"),
            (Some(current), Some(id)) if current == id => label("connections.traffic.compareClear"),
            (Some(_), _) => label("connections.traffic.compare"),
        };
        actions = actions
            .child(
                self.btn_small(
                    "traffic-copy-url",
                    label("connections.traffic.copyUrl"),
                    Some("CopyIcon"),
                    widgets::Tone::Ghost,
                )
                .on_click(cx.listener(|this, _, window, cx| {
                    this.act(Action::Traffic("copyUrl".into(), Value::Null), window, cx);
                })),
            )
            .child(
                self.btn_small(
                    "traffic-copy-curl",
                    label("connections.traffic.copyCurl"),
                    Some("CopyIcon"),
                    widgets::Tone::Ghost,
                )
                .on_click(cx.listener(|this, _, window, cx| {
                    this.act(Action::Traffic("copyCurl".into(), Value::Null), window, cx);
                })),
            )
            .child(
                self.btn_small(
                    "traffic-replay",
                    label("connections.traffic.replay"),
                    Some("RefreshIcon"),
                    widgets::Tone::Ghost,
                )
                .inert(self.traffic_replaying)
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.act(
                        Action::Traffic("composeFrom".into(), json!({"id": selected_id})),
                        window,
                        cx,
                    );
                })),
            )
            .child(
                self.btn_small(
                    "traffic-compare",
                    compare_label,
                    Some("TransferIcon"),
                    if comparing.is_some() {
                        widgets::Tone::Accent
                    } else {
                        widgets::Tone::Ghost
                    },
                )
                .on_click(cx.listener(|this, _, window, cx| {
                    this.act(Action::Traffic("compare".into(), Value::Null), window, cx);
                })),
            )
            .child(
                self.btn_small(
                    "traffic-download",
                    label("connections.traffic.download"),
                    Some("DownloadIcon"),
                    widgets::Tone::Ghost,
                )
                .on_click(cx.listener(|this, _, window, cx| {
                    this.act(
                        Action::Traffic("download".into(), json!("response")),
                        window,
                        cx,
                    );
                })),
            );
        let matched_ids = super::traffic_kind::diagnosis_matched_ids(&self.traffic_diagnosis);
        let row_id = summary["id"].as_u64().unwrap_or(0);
        let mut head =
            div()
                .flex_shrink_0()
                .flex()
                .flex_col()
                .gap(px(6.))
                .px_3()
                .pt_3()
                .pb_2()
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap_2()
                        .child(
                            div()
                                .font_weight(theme::LABEL_WEIGHT)
                                .text_size(theme::font(13.))
                                .text_color(p.ink)
                                .child(method),
                        )
                        .child(
                            div()
                                .text_size(theme::font(12.))
                                .font_family(theme::mono_font(cx))
                                .text_color(color)
                                .child(status_label(summary)),
                        )
                        .child(super::traffic_kind::traffic_badges(
                            summary,
                            &matched_ids,
                            row_id,
                            &p,
                        ))
                        .child(div().text_size(theme::font(12.)).text_color(p.muted).child(
                            format!(
                                "{} · {} · {}",
                                clock(summary["time"].as_u64().unwrap_or(0)),
                                duration_text(summary),
                                theme::bytes(summary["responseSize"].as_f64().unwrap_or(0.), false)
                            ),
                        ))
                        .child(actions),
                )
                .child(
                    div()
                        .text_size(theme::font(12.))
                        .text_color(p.ink)
                        .whitespace_normal()
                        .child(StyledText::new(url).with_highlights(highlights)),
                );
        if let Some(block) = super::traffic_timing::timing_detail_block(summary, &p, cx) {
            head = head.child(block);
        }
        if let Some(reason) = super::traffic_timing::end_reason_key(summary) {
            head = head.child(
                div()
                    .text_size(theme::font(11.))
                    .text_color(if super::traffic_timing::end_reason_is_failure(&reason) {
                        p.danger
                    } else {
                        p.muted
                    })
                    .child(tr!(
                        "connections.traffic.endReason.detail",
                        reason = label(&format!("connections.traffic.endReason.{reason}"))
                    )),
            );
        }
        if let Some(error) = summary["error"].as_str().filter(|e| !e.is_empty()) {
            let message = row_error_key(error)
                .map(label)
                .unwrap_or_else(|| error.to_owned());
            head = head.child(
                div()
                    .text_size(theme::font(12.))
                    .text_color(p.danger)
                    .child(message),
            );
        }
        if let Some(read) = summary.get("aiRead").filter(|read| !read.is_null()) {
            let scopes: Vec<String> = read["scopes"]
                .as_array()
                .map(|scopes| {
                    scopes
                        .iter()
                        .filter_map(Value::as_str)
                        .map(|scope| label(&format!("aiAccess.traffic.scope.{scope}")))
                        .collect()
                })
                .unwrap_or_default();
            let at = read["at"].as_u64().unwrap_or(0);
            head = head.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(5.))
                    .text_size(theme::font(11.))
                    .text_color(p.accent)
                    .child(theme::icon("InfoIcon", p.accent).size(px(12.)))
                    .child(tr!(
                        "aiAccess.traffic.aiRead",
                        scopes = scopes.join(", "),
                        time = clock(at)
                    )),
            );
        }
        if let Some(info) = self.traffic_debug_detail_info(summary, cx) {
            head = head.child(info);
        }
        head.into_any_element()
    }

    fn traffic_detail_pane(&self, cx: &mut Context<Self>) -> AnyElement {
        let p = self.palette;
        if let Some(diff) = self.traffic_diff.clone() {
            return self.traffic_diff_pane(&diff, cx);
        }
        if let Some(placeholder) = self.traffic_detail_placeholder() {
            return placeholder;
        }
        let Some(detail) = self.traffic_detail.as_ref() else {
            return div().into_any_element();
        };
        let summary = &detail["summary"];
        let frames = detail["frames"]
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or(&[]);
        let has_frames = !frames.is_empty();
        let active = if self.traffic_tab == "frames" && !has_frames {
            "request"
        } else {
            self.traffic_tab.as_str()
        };
        let head = self.traffic_detail_head(summary, cx);
        let mut choices = vec![
            (
                label("connections.traffic.tab.request"),
                Some("RequestIcon"),
                Action::Traffic("tab".into(), json!("request")),
                active == "request",
            ),
            (
                label("connections.traffic.tab.response"),
                Some("ResponseIcon"),
                Action::Traffic("tab".into(), json!("response")),
                active == "response",
            ),
        ];
        if has_frames {
            choices.push((
                tr!("connections.traffic.tab.frames", count = frames.len()),
                Some("ChatIcon"),
                Action::Traffic("tab".into(), json!("frames")),
                active == "frames",
            ));
        }
        let tabs = self.segments("traffic-detail-tabs", choices, cx);
        let content = match active {
            "response" => self.traffic_response_tab(detail, summary, cx),
            "frames" => self.traffic_frames_tab(frames, cx),
            _ => self.traffic_request_tab(detail, cx),
        };
        let body = div()
            .id("traffic-detail")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .track_scroll(&self.traffic_detail_scroll)
            .flex()
            .flex_col()
            .gap(px(12.))
            .p_3()
            .pr(px(scrollbar::SIZE + 10.))
            .text_size(theme::font(12.))
            .text_color(p.ink)
            .child(content);
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(head)
            .child(
                div()
                    .flex_shrink_0()
                    .px_3()
                    .pb_2()
                    .border_b_1()
                    .border_color(p.stroke)
                    .child(tabs),
            )
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .child(body)
                    .child(scrollbar::scrollbar(
                        "traffic-detail-scrollbar",
                        &self.traffic_detail_scroll,
                        p.dark,
                    )),
            )
            .into_any_element()
    }

    /// The wide exchange view: request and response side by side under the
    /// shared method, status and URL head. WebSocket frames join the response
    /// column because the wide layout has no separate tab.
    fn traffic_detail_wide(&self, cx: &mut Context<Self>) -> AnyElement {
        let p = self.palette;
        if let Some(diff) = self.traffic_diff.clone() {
            return self.traffic_diff_pane(&diff, cx);
        }
        if let Some(placeholder) = self.traffic_detail_placeholder() {
            return placeholder;
        }
        let Some(detail) = self.traffic_detail.as_ref() else {
            return div().into_any_element();
        };
        let summary = &detail["summary"];
        let frames = detail["frames"]
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or(&[]);
        let head = self.traffic_detail_head(summary, cx);
        let request = self.traffic_request_tab(detail, cx);
        let response = self.traffic_response_sections(detail, summary, frames, cx);
        let request_pane = self.traffic_detail_column(
            "traffic-request-pane",
            "traffic-request-body",
            "traffic-request-scrollbar",
            "RequestIcon",
            p.accent,
            label("connections.traffic.request"),
            request,
            &self.traffic_request_scroll,
        );
        let response_pane = self.traffic_detail_column(
            "traffic-response-pane",
            "traffic-response-body",
            "traffic-response-scrollbar",
            "ResponseIcon",
            p.network,
            label("connections.traffic.response"),
            response,
            &self.traffic_response_scroll,
        );
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(head)
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .child(request_pane)
                    .child(
                        div()
                            .w(px(THREE_PANE_DIVIDER))
                            .h_full()
                            .flex_shrink_0()
                            .bg(p.stroke),
                    )
                    .child(response_pane),
            )
            .into_any_element()
    }

    /// One column of the wide detail view: a title bar over its own scrolling
    /// body and scrollbar.
    #[allow(clippy::too_many_arguments)]
    fn traffic_detail_column(
        &self,
        id: &'static str,
        body_id: &'static str,
        scrollbar_id: &'static str,
        icon: &'static str,
        icon_color: Hsla,
        title: String,
        content: AnyElement,
        scroll: &ScrollHandle,
    ) -> AnyElement {
        let p = self.palette;
        let anchors = self.ui.anchors.clone();
        div()
            .id(id)
            .relative()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .flex()
            .flex_col()
            .when(self.options.test, |d| {
                d.child(
                    canvas(
                        move |bounds, _, _| {
                            anchors.borrow_mut().insert(SharedString::from(id), bounds);
                        },
                        |_, _, _, _| {},
                    )
                    .absolute()
                    .inset_0(),
                )
            })
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .flex_shrink_0()
                    .px_3()
                    .py_2()
                    .border_b_1()
                    .border_color(p.stroke)
                    .text_size(theme::font(11.))
                    .font_weight(theme::LABEL_WEIGHT)
                    .text_color(p.muted)
                    .child(theme::icon(icon, icon_color).size(px(13.)))
                    .child(title),
            )
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .child(
                        div()
                            .id(body_id)
                            .size_full()
                            .overflow_y_scroll()
                            .track_scroll(scroll)
                            .flex()
                            .flex_col()
                            .gap(px(12.))
                            .p_3()
                            .pr(px(scrollbar::SIZE + 10.))
                            .text_size(theme::font(12.))
                            .text_color(p.ink)
                            .child(content),
                    )
                    .child(scrollbar::scrollbar(scrollbar_id, scroll, p.dark)),
            )
            .into_any_element()
    }

    fn traffic_request_tab(&self, detail: &Value, cx: &mut Context<Self>) -> AnyElement {
        let request = &detail["request"];
        let query = query_pairs(text(&detail["summary"], "url"));
        let headers = header_pairs(request);
        let cookies = cookies_of(&headers, false);
        let mut body = div().flex().flex_col().gap(px(12.));
        if !query.is_empty() {
            body = body.child(self.traffic_kv_section(
                label("connections.traffic.query"),
                query,
                None,
                Some("connections.copied.query"),
                "traffic-copy-query",
                cx,
            ));
        }
        body = body
            .child(self.traffic_body_section(label("connections.traffic.requestBody"), request, cx))
            .child(self.traffic_kv_section(
                label("connections.traffic.requestHeaders"),
                headers.clone(),
                Some("connections.traffic.noHeaders"),
                Some("connections.copied.headers"),
                "traffic-copy-request-headers",
                cx,
            ))
            .child(self.traffic_kv_section(
                label("connections.traffic.cookies"),
                cookies,
                None,
                Some("connections.copied.cookies"),
                "traffic-copy-request-cookies",
                cx,
            ));
        body.into_any_element()
    }

    fn traffic_response_tab(
        &self,
        detail: &Value,
        summary: &Value,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        self.traffic_response_sections(detail, summary, &[], cx)
    }

    fn traffic_response_sections(
        &self,
        detail: &Value,
        summary: &Value,
        frames: &[Value],
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let p = self.palette;
        let response = &detail["response"];
        let headers = header_pairs(response);
        let cookies = cookies_of(&headers, true);
        let protocol = {
            let version = text(summary, "responseVersion");
            if version.is_empty() {
                "HTTP/1.1".to_owned()
            } else {
                version.to_owned()
            }
        };
        let content_type = {
            let value = text(summary, "contentType");
            if value.is_empty() {
                "—".to_owned()
            } else {
                value.to_owned()
            }
        };
        let meta = vec![
            (
                label("connections.traffic.column.status"),
                status_label(summary),
            ),
            (label("connections.traffic.protocol"), protocol),
            (label("connections.traffic.contentType"), content_type),
            (label("connections.traffic.elapsed"), duration_text(summary)),
            (
                label("connections.traffic.column.size"),
                theme::bytes(summary["responseSize"].as_f64().unwrap_or(0.), false),
            ),
        ];
        let mut body = div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(self.traffic_kv_section(
                label("connections.traffic.responseInfo"),
                meta,
                None,
                None,
                "traffic-response-meta",
                cx,
            ));
        if summary["status"].is_null() && !boolean(summary, "finished") {
            body = body.child(
                div()
                    .text_color(p.muted)
                    .child(label("connections.traffic.waiting")),
            );
        }
        if !frames.is_empty() {
            body = body.child(self.traffic_frames_tab(frames, cx));
        }
        let show_body = frames.is_empty()
            || !text(response, "text").is_empty()
            || boolean(response, "binary")
            || boolean(response, "decodeError");
        if show_body {
            body = body.child(self.traffic_body_section(
                label("connections.traffic.responseBody"),
                response,
                cx,
            ));
        }
        body = body
            .child(self.traffic_kv_section(
                label("connections.traffic.responseHeaders"),
                headers.clone(),
                Some("connections.traffic.noHeaders"),
                Some("connections.copied.headers"),
                "traffic-copy-response-headers",
                cx,
            ))
            .child(self.traffic_kv_section(
                label("connections.traffic.cookies"),
                cookies,
                None,
                Some("connections.copied.cookies"),
                "traffic-copy-response-cookies",
                cx,
            ));
        body.into_any_element()
    }

    fn traffic_kv_section(
        &self,
        title: String,
        rows: Vec<(String, String)>,
        empty_key: Option<&'static str>,
        copied_what: Option<&'static str>,
        id: &str,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let p = self.palette;
        let mono = theme::mono_font(cx);
        let copied = headers_text(&rows);
        let mut header = div().flex().items_center().gap_2().child(
            div()
                .font_weight(theme::LABEL_WEIGHT)
                .text_color(p.muted)
                .child(title),
        );
        if let Some(what) = copied_what {
            header = header.child(
                div().ml_auto().child(
                    self.btn_small(
                        id.to_owned(),
                        label("common.edit.copy"),
                        Some("CopyIcon"),
                        widgets::Tone::Ghost,
                    )
                    .inert(copied.is_empty())
                    .on_click(cx.listener(move |this, _, window, cx| {
                        if !copied.is_empty() {
                            this.act(Action::Copy(copied.clone(), what), window, cx);
                        }
                    })),
                ),
            );
        }
        let mut section = div().flex().flex_col().gap(px(4.)).child(header);
        if rows.is_empty() {
            if let Some(key) = empty_key {
                section = section.child(div().text_color(p.faint).child(label(key)));
            }
            return section.into_any_element();
        }
        let mut block = div().flex().flex_col().gap(px(3.));
        for (name, value) in rows {
            block = block.child(
                div()
                    .flex()
                    .items_start()
                    .gap_2()
                    .min_w_0()
                    .child(
                        div()
                            .w(px(128.))
                            .flex_shrink_0()
                            .truncate()
                            .font_family(mono.clone())
                            .text_color(p.muted)
                            .child(name),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .font_family(mono.clone())
                            .text_color(p.ink)
                            .whitespace_normal()
                            .child(value),
                    ),
            );
        }
        section.child(block).into_any_element()
    }

    fn traffic_body_section(
        &self,
        title: String,
        payload: &Value,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let p = self.palette;
        let mono = theme::mono_font(cx);
        let raw = text(payload, "text").to_owned();
        let binary = boolean(payload, "binary");
        let decoded = boolean(payload, "decoded");
        let decode_error = boolean(payload, "decodeError");
        let encoding = text(payload, "encoding").to_owned();
        let pretty = pretty_json(&raw);
        let shown = if self.traffic_pretty {
            pretty.clone().unwrap_or_else(|| raw.clone())
        } else {
            raw.clone()
        };
        let mut header = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_2()
            .child(
                div()
                    .font_weight(theme::LABEL_WEIGHT)
                    .text_color(p.muted)
                    .child(title),
            )
            .child(
                div()
                    .text_color(p.faint)
                    .child(theme::bytes(payload["size"].as_f64().unwrap_or(0.), false)),
            );
        if decoded && !encoding.is_empty() {
            header = header.child(
                div()
                    .text_color(p.io)
                    .child(tr!("connections.traffic.decoded", encoding = encoding)),
            );
        }
        if pretty.is_some() {
            header = header.child(
                self.btn_small(
                    "traffic-toggle-pretty",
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
        if !raw.is_empty() && !binary {
            let copy_value = raw.clone();
            header = header.child(
                div().ml_auto().child(
                    self.btn_small(
                        "traffic-copy-body",
                        label("common.edit.copy"),
                        Some("CopyIcon"),
                        widgets::Tone::Ghost,
                    )
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.act(
                            Action::Copy(copy_value.clone(), "connections.copied.body"),
                            window,
                            cx,
                        );
                    })),
                ),
            );
        }
        let mut section = div().flex().flex_col().gap(px(4.)).child(header);
        if decode_error {
            section = section.child(
                div()
                    .text_color(p.io)
                    .child(label("connections.traffic.decodeFailed")),
            );
        } else if binary {
            section = section.child(
                div()
                    .text_color(p.muted)
                    .child(label("connections.traffic.binary")),
            );
        } else if raw.is_empty() {
            section = section.child(
                div()
                    .text_color(p.faint)
                    .child(label("connections.traffic.noBody")),
            );
        } else {
            let mut body = div()
                .px_2()
                .py_1p5()
                .rounded(px(4.))
                .bg(p.control_face)
                .font_family(mono)
                .min_w_0()
                .whitespace_normal()
                .child(shown);
            if boolean(payload, "truncated") {
                body = body.child(
                    div()
                        .mt_1()
                        .text_color(p.faint)
                        .child(label("connections.traffic.truncated")),
                );
            }
            section = section.child(body);
        }
        section.into_any_element()
    }

    fn traffic_frames_tab(&self, frames: &[Value], cx: &mut Context<Self>) -> AnyElement {
        let p = self.palette;
        let mono = theme::mono_font(cx);
        let copied = frames
            .iter()
            .map(|frame| {
                let sent = text(frame, "direction") == "sent";
                let kind = text(frame, "kind");
                let preview = text(frame, "text");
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
            .join("\n");
        let header = div()
            .flex()
            .items_center()
            .gap_2()
            .child(
                div()
                    .font_weight(theme::LABEL_WEIGHT)
                    .text_color(p.muted)
                    .child(tr!("connections.traffic.frames", count = frames.len())),
            )
            .child(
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
        let mut section = div().flex().flex_col().gap(px(6.)).child(header);
        for (index, frame) in frames.iter().enumerate() {
            let sent = text(frame, "direction") == "sent";
            let kind = text(frame, "kind").to_owned();
            let preview = text(frame, "text").to_owned();
            let size = frame["size"].as_u64().unwrap_or(0);
            let time = clock(frame["time"].as_u64().unwrap_or(0));
            let mut block = div()
                .id(("traffic-frame", index))
                .flex()
                .flex_col()
                .gap(px(4.))
                .p_2()
                .rounded(px(4.))
                .bg(p.control_face)
                .child(
                    div()
                        .flex()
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
                                .ml_auto()
                                .text_color(p.muted)
                                .child(theme::bytes(size as f64, false)),
                        ),
                );
            if !preview.is_empty() {
                let mut shown = preview;
                if boolean(frame, "truncated") {
                    shown.push('…');
                }
                block = block.child(
                    div()
                        .font_family(mono.clone())
                        .min_w_0()
                        .whitespace_normal()
                        .text_color(if sent { p.muted } else { p.ink })
                        .child(shown),
                );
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
        DETAIL_MIN_WIDTH, TrafficItem, UrlPart, address_port, cookies_of, duration_ms_text,
        normalize_status_filter, pretty_json, query_pairs, shell_quote, traffic_curl,
        traffic_detail_upper, traffic_filter_indices, traffic_hide_host_query, traffic_items,
        traffic_methods, traffic_move_target, traffic_replay_preview, traffic_replay_safe,
        traffic_wide_at, traffic_window, type_text, url_parts,
    };
    use serde_json::json;
    use std::collections::HashSet;

    #[::core::prelude::v1::test]
    fn the_traffic_address_uses_a_valid_typed_port_or_the_default() {
        let default = goodgood_app::traffic::DEFAULT_PORT;
        assert_eq!(default, 4663);
        assert_eq!(address_port(Some("8080")), 8080);
        assert_eq!(address_port(Some(" 4663 ")), 4663);
        assert_eq!(address_port(Some("127.0.0.1:9001")), 9001);
        assert_eq!(address_port(Some("[::1]:65535")), 65535);
        for bad in [
            None,
            Some(""),
            Some("0"),
            Some("65536"),
            Some("-1"),
            Some("bogus"),
        ] {
            assert_eq!(address_port(bad), default, "{bad:?}");
        }
    }

    fn tree_rows() -> Vec<serde_json::Value> {
        vec![
            json!({"id": 3, "method": "GET", "host": "api.test", "path": "/a", "time": 1000, "elapsedMs": 50, "responseSize": 10, "status": 200}),
            json!({"id": 2, "method": "POST", "host": "static.test", "path": "/b", "time": 900, "elapsedMs": 100, "responseSize": 20, "status": 200}),
            json!({"id": 1, "method": "GET", "host": "api.test", "path": "/c", "time": 800, "elapsedMs": 20, "responseSize": 30, "status": 200}),
        ]
    }

    #[::core::prelude::v1::test]
    fn wide_layout_needs_room_for_both_detail_panes_and_list_leaves_list_space() {
        assert!(!traffic_wide_at(1039.));
        assert!(traffic_wide_at(1040.));
        // At the breakpoint both panes are at their minimum and the list is
        // still at least its minimum width.
        let available = 1040.;
        let pane = traffic_detail_upper(available);
        assert!(pane >= DETAIL_MIN_WIDTH);
        assert!(available - pane * 2. - 1. >= 420.);
        // A narrow window gives the tabbed pane all remaining room.
        let narrow = traffic_detail_upper(900.);
        assert!(900. - narrow >= 420.);
    }

    #[::core::prelude::v1::test]
    fn method_filter_combines_with_search_and_is_case_insensitive() {
        let rows = tree_rows();
        assert_eq!(traffic_filter_indices(&rows, "", "post", ""), vec![1]);
        assert_eq!(traffic_filter_indices(&rows, "path:/a", "GET", ""), vec![0]);
        assert_eq!(
            traffic_filter_indices(&rows, "host:static", "", ""),
            vec![1]
        );
        assert!(traffic_filter_indices(&rows, "status:404", "", "").is_empty());
    }

    #[::core::prelude::v1::test]
    fn status_filter_separates_classes_and_errors_and_combines_with_method() {
        let rows = vec![
            json!({"method": "GET", "host": "a.test", "path": "/ok", "status": 204, "time": 1}),
            json!({"method": "GET", "host": "a.test", "path": "/moved", "status": 302, "time": 2}),
            json!({"method": "POST", "host": "b.test", "path": "/missing", "status": 404, "time": 3}),
            json!({"method": "GET", "host": "b.test", "path": "/failed", "status": 503, "time": 4}),
            json!({"method": "GET", "host": "c.test", "path": "/timeout", "time": 5, "error": "timeout"}),
        ];
        assert_eq!(traffic_filter_indices(&rows, "", "", "2xx"), vec![0]);
        assert_eq!(traffic_filter_indices(&rows, "", "", "3xx"), vec![1]);
        assert_eq!(traffic_filter_indices(&rows, "", "", "4xx"), vec![2]);
        assert_eq!(traffic_filter_indices(&rows, "", "", "5xx"), vec![3]);
        assert_eq!(traffic_filter_indices(&rows, "", "", "err"), vec![4]);
        assert_eq!(traffic_filter_indices(&rows, "", "post", "4xx"), vec![2]);
        assert_eq!(traffic_filter_indices(&rows, "", "", "200x"), vec![0]);
        assert_eq!(normalize_status_filter("error"), "err");
        assert_eq!(normalize_status_filter("all"), "");
    }

    #[::core::prelude::v1::test]
    fn long_durations_stay_compact_in_list_rows() {
        assert_eq!(duration_ms_text(0), "0 ms");
        assert_eq!(duration_ms_text(950), "950 ms");
        assert_eq!(duration_ms_text(1_500), "1.5s");
        assert_eq!(duration_ms_text(1_229_234), "20m29s");
    }

    #[::core::prelude::v1::test]
    fn domain_tree_groups_aggregates_and_collapses() {
        let rows = tree_rows();
        let collapsed = HashSet::new();
        let items = traffic_items(&rows, "", "", "", true, &collapsed);
        assert_eq!(
            items,
            vec![
                TrafficItem::Group {
                    host: "api.test".into(),
                    count: 2,
                    size: 40,
                    start: 800,
                    end: 1050,
                },
                TrafficItem::Row {
                    index: 0,
                    nested: true,
                },
                TrafficItem::Row {
                    index: 2,
                    nested: true,
                },
                TrafficItem::Group {
                    host: "static.test".into(),
                    count: 1,
                    size: 20,
                    start: 900,
                    end: 1000,
                },
                TrafficItem::Row {
                    index: 1,
                    nested: true,
                },
            ]
        );
        let collapsed = HashSet::from(["api.test".to_owned()]);
        let items = traffic_items(&rows, "", "", "", true, &collapsed);
        assert_eq!(
            items,
            vec![
                TrafficItem::Group {
                    host: "api.test".into(),
                    count: 2,
                    size: 40,
                    start: 800,
                    end: 1050,
                },
                TrafficItem::Group {
                    host: "static.test".into(),
                    count: 1,
                    size: 20,
                    start: 900,
                    end: 1000,
                },
                TrafficItem::Row {
                    index: 1,
                    nested: true,
                },
            ]
        );
        let flat = traffic_items(&rows, "", "POST", "", false, &collapsed);
        assert_eq!(
            flat,
            vec![TrafficItem::Row {
                index: 1,
                nested: false,
            }]
        );
    }

    #[::core::prelude::v1::test]
    fn keyboard_moves_through_visible_requests_and_skips_domain_groups() {
        let rows = tree_rows();
        let empty = HashSet::new();
        let tree = traffic_items(&rows, "", "", "", true, &empty);
        assert_eq!(
            traffic_move_target(&tree, &rows, None, "down", 5),
            Some((1, 3))
        );
        assert_eq!(
            traffic_move_target(&tree, &rows, Some(3), "down", 5),
            Some((2, 1))
        );
        assert_eq!(
            traffic_move_target(&tree, &rows, Some(1), "down", 5),
            Some((4, 2))
        );
        assert_eq!(
            traffic_move_target(&tree, &rows, Some(2), "down", 5),
            Some((4, 2))
        );
        assert_eq!(
            traffic_move_target(&tree, &rows, Some(2), "up", 5),
            Some((2, 1))
        );
        assert_eq!(
            traffic_move_target(&tree, &rows, Some(3), "home", 5),
            Some((1, 3))
        );
        assert_eq!(
            traffic_move_target(&tree, &rows, Some(3), "end", 5),
            Some((4, 2))
        );
        assert_eq!(
            traffic_move_target(&tree, &rows, Some(3), "pagedown", 5),
            Some((4, 2))
        );
        assert_eq!(
            traffic_move_target(&tree, &rows, Some(1), "pageup", 5),
            Some((1, 3))
        );

        let mut collapsed = HashSet::new();
        collapsed.insert("api.test".to_owned());
        let grouped = traffic_items(&rows, "", "", "", true, &collapsed);
        assert_eq!(
            traffic_move_target(&grouped, &rows, Some(1), "down", 5),
            Some((2, 2))
        );

        let flat = traffic_items(&rows, "", "", "2xx", false, &empty);
        assert_eq!(
            traffic_move_target(&flat, &rows, None, "down", 5),
            Some((0, 3))
        );
        assert_eq!(
            traffic_move_target(&flat, &rows, None, "up", 5),
            Some((2, 1))
        );
        assert_eq!(
            traffic_move_target(&flat, &rows, Some(3), "pagedown", 1),
            Some((1, 2))
        );
    }

    #[::core::prelude::v1::test]
    fn waterfall_window_and_methods_cover_custom_methods() {
        let rows = tree_rows();
        assert_eq!(traffic_window(&rows, "", "", ""), Some((800, 1050)));
        assert_eq!(traffic_window(&rows, "", "POST", ""), Some((900, 1000)));
        assert_eq!(traffic_window(&rows, "host:none", "", ""), None);
        let custom = vec![json!({"method": "trace", "host": "x", "time": 1})];
        let methods = traffic_methods(&custom, "CONNECT");
        assert!(methods.contains(&"GET".to_owned()));
        assert!(methods.contains(&"TRACE".to_owned()));
        assert_eq!(methods.last().map(String::as_str), Some("CONNECT"));
    }

    #[::core::prelude::v1::test]
    fn curl_command_quotes_and_skips_transport_headers() {
        let detail = json!({
            "summary": {"method": "POST", "url": "https://example.test/api?q=1"},
            "request": {
                "headers": [
                    ["Host", "example.test"],
                    ["Content-Type", "application/json"],
                    ["Cookie", "sid=abc"],
                    ["Accept-Encoding", "gzip"],
                    ["X-Note", "it's"],
                ],
                "text": r#"{"a":1}"#,
                "binary": false,
            },
        });
        let command = traffic_curl(&detail);
        assert!(
            command.starts_with("curl.exe 'https://example.test/api?q=1' -X 'POST'"),
            "{command}"
        );
        assert!(command.contains("-H 'Content-Type: application/json'"));
        assert!(command.contains("-H 'Cookie: sid=abc'"));
        assert!(command.contains("-H 'X-Note: it''s'"));
        assert!(!command.contains("Host:"));
        assert!(!command.contains("Accept-Encoding"));
        assert!(command.ends_with(r#"--data-raw '{\"a\":1}'"#));
    }

    #[::core::prelude::v1::test]
    fn powershell_quotes_smart_single_quotes_quotes_and_trailing_backslashes() {
        assert_eq!(shell_quote("it's"), "'it''s'");
        assert_eq!(
            shell_quote("don\u{2018}t \u{2019}now"),
            "'don\u{2018}\u{2018}t \u{2019}\u{2019}now'"
        );
        assert_eq!(shell_quote("a\"b"), r#"'a\"b'"#);
        assert_eq!(shell_quote("a \"b\" c"), r#"'a \"b\" c'"#);
        assert_eq!(shell_quote(r#"a\"b"#), r#"'a\\\"b'"#);
        assert_eq!(shell_quote(r"C:\dir\"), r#"'C:\dir\'"#);
        assert_eq!(
            shell_quote(r"C:\dir with space\"),
            r#"'C:\dir with space\\'"#
        );
        assert_eq!(shell_quote("a\"\\"), r#"'a\"\'"#);

        let detail = json!({
            "summary": {"method": "POST", "url": "https://example.test/a"},
            "request": {
                "headers": [
                    ["X-Smart", "‘it’s’"],
                    ["X-Quote", "say \"hi\""],
                    ["X-Path", r"C:\folder with space\"],
                ],
                "text": r#"{"path":"C:\dir\","q":"a\"b"}"#,
                "binary": false,
            },
        });
        let command = traffic_curl(&detail);
        assert!(
            command.contains("-H 'X-Smart: \u{2018}\u{2018}it\u{2019}\u{2019}s\u{2019}\u{2019}'"),
            "{command}"
        );
        assert!(command.contains(r#"-H 'X-Quote: say \"hi\"'"#));
        assert!(command.contains(r#"-H 'X-Path: C:\folder with space\\'"#));
        assert!(command.ends_with(r#"--data-raw '{\"path\":\"C:\dir\\\",\"q\":\"a\\\"b\"}'"#));

        let split = json!({
            "summary": {"method": "POST", "url": "https://example.test/a"},
            "request": {
                "headers": [],
                "text": "a\" b\\",
                "binary": false,
            },
        });
        let command = traffic_curl(&split);
        assert!(command.starts_with("Start-Process -FilePath curl.exe -ArgumentList '"));
        assert!(command.ends_with("' -NoNewWindow -Wait"));
        assert!(command.contains(r#""https://example.test/a" -X "POST" --data-raw "a\" b\\""#));
    }

    #[::core::prelude::v1::test]
    fn query_pairs_and_json_pretty_helpers_decode_and_format() {
        assert_eq!(
            query_pairs("https://example.test/p?a=1&b=two%20words"),
            vec![
                ("a".to_owned(), "1".to_owned()),
                ("b".to_owned(), "two words".to_owned())
            ]
        );
        assert_eq!(
            pretty_json(r#"{"a":[1,2]}"#).unwrap(),
            "{\n  \"a\": [\n    1,\n    2\n  ]\n}"
        );
        assert_eq!(pretty_json("not json"), None);
    }

    #[::core::prelude::v1::test]
    fn url_parts_cover_scheme_host_path_query_and_fragment() {
        let parts = url_parts("https://example.test:8080/a/b.json?q=1#top");
        assert_eq!(
            parts,
            vec![
                (0..8, UrlPart::Scheme),
                (8..25, UrlPart::Host),
                (25..34, UrlPart::Path),
                (34..38, UrlPart::Query),
                (38..42, UrlPart::Fragment),
            ]
        );
        let host_path = url_parts("example.test/a?q=1");
        assert_eq!(
            host_path,
            vec![
                (0..12, UrlPart::Host),
                (12..14, UrlPart::Path),
                (14..18, UrlPart::Query),
            ]
        );
        assert_eq!(
            url_parts("/a/b?q=1"),
            vec![(0..4, UrlPart::Path), (4..8, UrlPart::Query)]
        );
    }

    #[::core::prelude::v1::test]
    fn mime_types_and_cookies_are_summarized() {
        assert_eq!(
            type_text(&json!({"contentType": "application/json"})),
            "JSON"
        );
        assert_eq!(type_text(&json!({"websocket": true})), "WS");
        assert_eq!(type_text(&json!({})), "—");
        let headers = vec![
            ("Cookie".to_owned(), "sid=abc; theme=light".to_owned()),
            ("Set-Cookie".to_owned(), "theme=dark; Path=/".to_owned()),
        ];
        assert_eq!(
            cookies_of(&headers, false),
            vec![
                ("sid".to_owned(), "abc".to_owned()),
                ("theme".to_owned(), "light".to_owned())
            ]
        );
        assert_eq!(
            cookies_of(&headers, true),
            vec![("theme".to_owned(), "dark".to_owned())]
        );
    }

    #[::core::prelude::v1::test]
    fn replay_safety_preview_and_hide_host_helpers_work() {
        assert!(traffic_replay_safe("get"));
        assert!(traffic_replay_safe(" HEAD "));
        assert!(traffic_replay_safe("Options"));
        assert!(!traffic_replay_safe("POST"));
        assert!(!traffic_replay_safe("DELETE"));
        assert!(!traffic_replay_safe(""));
        let detail = json!({
            "request": {
                "headers": [["Content-Type", "application/json"], ["X-Note", "1"]],
                "text": "{\"a\":1}",
                "binary": false,
            }
        });
        let preview = traffic_replay_preview(&detail);
        assert!(preview.contains("Content-Type: application/json"));
        assert!(preview.contains("{\"a\":1}"));
        let big = json!({
            "request": {"headers": [], "text": "x".repeat(2000), "binary": false}
        });
        assert!(traffic_replay_preview(&big).chars().count() <= 1201);
        assert_eq!(traffic_hide_host_query("", "api.test"), "-host:api.test");
        assert_eq!(
            traffic_hide_host_query("method:get", "api.test"),
            "method:get -host:api.test"
        );
        assert_eq!(
            traffic_hide_host_query("method:get -host:api.test", "api.test"),
            "method:get -host:api.test"
        );
        assert_eq!(traffic_hide_host_query("  ", "  "), "");
        let rows = tree_rows();
        let query = traffic_hide_host_query("", "api.test");
        assert_eq!(traffic_filter_indices(&rows, &query, "", ""), vec![1]);
    }
}
