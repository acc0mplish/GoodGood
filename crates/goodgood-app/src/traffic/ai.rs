//! Scoped, paged reads of one captured traffic flow for AI clients.
//!
//! Sensitive header values, query parameters and body fields are masked by
//! default; raw values are returned only when explicitly requested. Every
//! list and text page has both an item and a character limit so one answer
//! stays bounded, and truncated pages carry the next offset.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use super::diagnosis::sensitive_query_key;
use super::{Detail, Summary};

/// One part of a captured flow that an AI client may read.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TrafficScope {
    Metadata,
    PathQuery,
    Headers,
    RequestBody,
    ResponseBody,
    Sse,
    WsFrames,
}

impl TrafficScope {
    pub const ALL: [TrafficScope; 7] = [
        Self::Metadata,
        Self::PathQuery,
        Self::Headers,
        Self::RequestBody,
        Self::ResponseBody,
        Self::Sse,
        Self::WsFrames,
    ];

    pub fn key(self) -> &'static str {
        match self {
            Self::Metadata => "metadata",
            Self::PathQuery => "pathQuery",
            Self::Headers => "headers",
            Self::RequestBody => "requestBody",
            Self::ResponseBody => "responseBody",
            Self::Sse => "sse",
            Self::WsFrames => "wsFrames",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|scope| scope.key() == key)
    }
}

/// The scopes returned when the client does not ask for any.
pub const DEFAULT_SCOPES: [TrafficScope; 2] = [TrafficScope::Metadata, TrafficScope::PathQuery];
pub const DEFAULT_LIMIT: usize = 50;
pub const MAX_LIMIT: usize = 200;
pub const DEFAULT_MAX_CHARS: usize = 4096;
pub const MAX_CHARS: usize = 16_384;

/// One scoped read request, already bounded by the caller.
#[derive(Debug, Clone)]
pub struct FlowRequest {
    pub scopes: Vec<TrafficScope>,
    pub include_sensitive: bool,
    pub offset: usize,
    pub limit: usize,
    pub max_chars: usize,
}

impl Default for FlowRequest {
    fn default() -> Self {
        Self {
            scopes: DEFAULT_SCOPES.to_vec(),
            include_sensitive: false,
            offset: 0,
            limit: DEFAULT_LIMIT,
            max_chars: DEFAULT_MAX_CHARS,
        }
    }
}

impl FlowRequest {
    fn scopes(&self) -> Vec<TrafficScope> {
        if self.scopes.is_empty() {
            DEFAULT_SCOPES.to_vec()
        } else {
            let mut scopes = Vec::new();
            for scope in &self.scopes {
                if !scopes.contains(scope) {
                    scopes.push(*scope);
                }
            }
            scopes
        }
    }

    fn limit(&self) -> usize {
        self.limit.clamp(1, MAX_LIMIT)
    }

    fn max_chars(&self) -> usize {
        self.max_chars.clamp(1, MAX_CHARS)
    }
}

/// Masks sensitive JSON fields and form key/value pairs while keeping the
/// rest of a body readable. Non-structured text is returned unchanged.
pub fn mask_body(text: &str) -> String {
    if let Ok(value) = serde_json::from_str::<Value>(text) {
        let masked = mask_json(value);
        if let Ok(serialized) = serde_json::to_string(&masked) {
            return serialized;
        }
    }
    if text.contains('=') && (text.contains('&') || !text.contains('\n')) {
        let masked = text
            .split('&')
            .map(|pair| match pair.split_once('=') {
                Some((key, _)) if sensitive_query_key(key) => format!("{key}=•••"),
                _ => pair.to_owned(),
            })
            .collect::<Vec<_>>()
            .join("&");
        return masked;
    }
    text.to_owned()
}

fn mask_json(value: Value) -> Value {
    match value {
        Value::Object(object) => Value::Object(
            object
                .into_iter()
                .map(|(key, value)| {
                    if sensitive_query_key(&key) {
                        (key, Value::String("•••".into()))
                    } else {
                        (key, mask_json(value))
                    }
                })
                .collect(),
        ),
        Value::Array(items) => Value::Array(items.into_iter().map(mask_json).collect()),
        other => other,
    }
}

/// Characters of `text` from `offset`, bounded by `max_chars`, with the next
/// character offset when more remains.
fn text_page(text: &str, offset: usize, max_chars: usize) -> (String, usize, Option<usize>) {
    let chars: Vec<char> = text.chars().collect();
    let total = chars.len();
    let start = offset.min(total);
    let end = start.saturating_add(max_chars).min(total);
    let chunk: String = chars[start..end].iter().collect();
    let next = (end < total).then_some(end);
    (chunk, total, next)
}

fn take_page(
    items: Vec<Value>,
    offset: usize,
    limit: usize,
    max_chars: usize,
) -> (Vec<Value>, usize, Option<usize>, bool) {
    let total = items.len();
    let mut page = Vec::new();
    let mut used = 0usize;
    let mut index = offset;
    while index < total && page.len() < limit {
        let item = &items[index];
        let size = serde_json::to_string(item)
            .map(|text| text.chars().count())
            .unwrap_or(0);
        if !page.is_empty() && used.saturating_add(size) > max_chars {
            break;
        }
        used = used.saturating_add(size);
        page.push(item.clone());
        index += 1;
    }
    let next = (index < total).then_some(index);
    let truncated = next.is_some();
    (page, total, next, truncated)
}

fn metadata(summary: &Summary) -> Value {
    json!({
        "id": summary.id,
        "time": summary.time,
        "method": summary.method,
        "host": summary.host,
        "status": summary.status,
        "reason": summary.reason,
        "responseVersion": summary.response_version,
        "elapsedMs": summary.elapsed_ms,
        "error": summary.error,
        "finished": summary.finished,
        "websocket": summary.websocket,
        "requestSize": summary.request_size,
        "responseSize": summary.response_size,
        "frames": summary.frames,
        "timings": summary.timings,
        "tunneled": summary.tunneled,
    })
}

fn header_page(
    headers: &[(String, String)],
    include_sensitive: bool,
    offset: usize,
    limit: usize,
    max_chars: usize,
) -> Value {
    let kept: Vec<(String, String)> = if include_sensitive {
        headers.to_vec()
    } else {
        super::mask_headers(headers)
    };
    let items: Vec<Value> = kept
        .into_iter()
        .map(|(name, value)| json!({"name": name, "value": value}))
        .collect();
    let total = items.len();
    let (page, _, next, truncated) = take_page(items, offset, limit, max_chars);
    json!({
        "items": page,
        "total": total,
        "offset": offset,
        "limit": limit,
        "nextOffset": next,
        "truncated": truncated,
    })
}

fn body_read(
    body: &super::PayloadView,
    include_sensitive: bool,
    offset: usize,
    max_chars: usize,
) -> Value {
    let text = if include_sensitive {
        body.text.clone()
    } else {
        mask_body(&body.text)
    };
    let (page, total_chars, next) = text_page(&text, offset, max_chars);
    let truncated = body.truncated || next.is_some();
    json!({
        "text": page,
        "size": body.size,
        "binary": body.binary,
        "complete": body.complete,
        "truncated": truncated,
        "encoding": body.encoding,
        "decoded": body.decoded,
        "decodeError": body.decode_error,
        "offset": offset,
        "length": page.chars().count(),
        "totalChars": total_chars,
        "nextOffset": next,
    })
}

/// Splits a `text/event-stream` body into events with their data masked.
fn sse_read(body: &super::PayloadView, include_sensitive: bool) -> (bool, Vec<Value>) {
    let applicable = body.text.contains("data:")
        || body.encoding.eq_ignore_ascii_case("text/event-stream")
        || !body.text.is_empty() && body.text.contains("event:");
    // The caller also checks the content type; this flag only says whether
    // any event blocks were found.
    let normalized = body.text.replace("\r\n", "\n").replace('\r', "\n");
    let mut events = Vec::new();
    for block in normalized.split("\n\n") {
        let mut event = None;
        let mut id = None;
        let mut data_lines = Vec::new();
        for line in block.lines() {
            if line.starts_with(':') {
                continue;
            }
            if let Some(value) = line.strip_prefix("event:") {
                event = Some(value.trim().to_owned());
            } else if let Some(value) = line.strip_prefix("id:") {
                id = Some(value.trim().to_owned());
            } else if let Some(value) = line.strip_prefix("data:") {
                data_lines.push(value.strip_prefix(' ').unwrap_or(value).to_owned());
            }
        }
        if data_lines.is_empty() && event.is_none() && id.is_none() {
            continue;
        }
        let raw_data = data_lines.join("\n");
        let data = if include_sensitive {
            raw_data
        } else {
            mask_body(&raw_data)
        };
        let size = data.chars().count();
        events.push(json!({
            "index": events.len(),
            "event": event,
            "id": id,
            "data": data,
            "size": size,
        }));
    }
    let _ = applicable;
    (true, events)
}

/// Builds the scoped answer for one flow.
pub fn flow_document(detail: &Detail, request: &FlowRequest) -> Value {
    let summary = &detail.summary;
    let scopes = request.scopes();
    let limit = request.limit();
    let max_chars = request.max_chars();
    let offset = request.offset;
    let include_sensitive = request.include_sensitive;
    let mut document = Map::new();
    document.insert("id".into(), json!(summary.id));
    document.insert("time".into(), json!(summary.time));
    document.insert(
        "scopes".into(),
        json!(scopes.iter().map(|scope| scope.key()).collect::<Vec<_>>()),
    );
    document.insert("includeSensitive".into(), json!(include_sensitive));
    document.insert("offset".into(), json!(offset));
    document.insert("limit".into(), json!(limit));
    document.insert("maxChars".into(), json!(max_chars));
    for scope in scopes {
        match scope {
            TrafficScope::Metadata => {
                document.insert("metadata".into(), metadata(summary));
            }
            TrafficScope::PathQuery => {
                let path = if include_sensitive {
                    summary.path.clone()
                } else {
                    super::mask_query(&summary.path)
                };
                let url = if include_sensitive {
                    summary.url.clone()
                } else {
                    super::mask_url(&summary.url)
                };
                document.insert("pathQuery".into(), json!({"path": path, "url": url}));
            }
            TrafficScope::Headers => {
                document.insert(
                    "headers".into(),
                    json!({
                        "request": header_page(&detail.request.headers, include_sensitive, offset, limit, max_chars),
                        "response": header_page(&detail.response.headers, include_sensitive, offset, limit, max_chars),
                    }),
                );
            }
            TrafficScope::RequestBody => {
                document.insert(
                    "requestBody".into(),
                    body_read(&detail.request, include_sensitive, offset, max_chars),
                );
            }
            TrafficScope::ResponseBody => {
                document.insert(
                    "responseBody".into(),
                    body_read(&detail.response, include_sensitive, offset, max_chars),
                );
            }
            TrafficScope::Sse => {
                let is_sse = summary
                    .content_type
                    .eq_ignore_ascii_case("text/event-stream");
                let (applicable, events) = if is_sse {
                    sse_read(&detail.response, include_sensitive)
                } else {
                    (false, Vec::new())
                };
                let total = events.len();
                let (page, _, next, truncated) = take_page(events, offset, limit, max_chars);
                document.insert(
                    "sse".into(),
                    json!({
                        "applicable": applicable && is_sse,
                        "events": page,
                        "total": total,
                        "offset": offset,
                        "limit": limit,
                        "nextOffset": next,
                        "truncated": truncated,
                    }),
                );
            }
            TrafficScope::WsFrames => {
                let frames: Vec<Value> = detail
                    .frames
                    .iter()
                    .enumerate()
                    .map(|(index, frame)| {
                        let text = if include_sensitive {
                            frame.text.clone()
                        } else {
                            mask_body(&frame.text)
                        };
                        json!({
                            "index": index,
                            "time": frame.time,
                            "direction": frame.direction,
                            "kind": frame.kind,
                            "text": text,
                            "size": frame.size,
                            "truncated": frame.truncated,
                        })
                    })
                    .collect();
                let total = frames.len();
                let (page, _, next, truncated) = take_page(frames, offset, limit, max_chars);
                document.insert(
                    "wsFrames".into(),
                    json!({
                        "applicable": !detail.frames.is_empty(),
                        "frames": page,
                        "total": total,
                        "offset": offset,
                        "limit": limit,
                        "nextOffset": next,
                        "truncated": truncated,
                    }),
                );
            }
        }
    }
    Value::Object(document)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::traffic::diagnosis::Timings;

    fn payload(
        headers: Vec<(&str, &str)>,
        text: &str,
        truncated: bool,
    ) -> super::super::PayloadView {
        super::super::PayloadView {
            headers: headers
                .into_iter()
                .map(|(name, value)| (name.to_owned(), value.to_owned()))
                .collect(),
            text: text.to_owned(),
            size: text.len(),
            truncated,
            complete: true,
            binary: false,
            encoding: String::new(),
            decoded: false,
            decode_error: false,
        }
    }

    fn detail(content_type: &str) -> Detail {
        Detail {
            summary: Summary {
                id: 7,
                time: 1_700_000_000_000,
                method: "POST".into(),
                url: "https://api.test/v1?a=1&token=secret-value".into(),
                host: "api.test".into(),
                path: "/v1?a=1&token=secret-value".into(),
                version: "HTTP/1.1".into(),
                content_type: content_type.into(),
                status: Some(200),
                reason: "OK".into(),
                response_version: "HTTP/1.1".into(),
                elapsed_ms: Some(42),
                size: 10,
                error: None,
                finished: true,
                websocket: false,
                request_size: 10,
                response_size: 10,
                frames: 1,
                frame_total: 1,
                sse: false,
                sse_events: 0,
                sse_comments: 0,
                timings: Timings::default(),
                tunneled: None,
                ai_read: None,
                end_reason: None,
                breakpoint: None,
                rewrite: None,
                origin: None,
            },
            request: payload(
                vec![
                    ("Authorization", "Bearer secret"),
                    ("Content-Type", "application/json"),
                ],
                r#"{"user":"good","password":"pa55","token":"abc"}"#,
                false,
            ),
            response: payload(
                vec![("Set-Cookie", "sid=1"), ("Content-Type", content_type)],
                "event: message\ndata: {\"token\":\"sse-secret\",\"ok\":true}\n\n",
                false,
            ),
            frames: vec![
                super::super::Frame {
                    time: 1,
                    direction: "received".into(),
                    kind: "text".into(),
                    text: r#"{"token":"frame-secret","n":1}"#.into(),
                    size: 33,
                    truncated: false,
                    binary: false,
                    hex: String::new(),
                    bytes: Vec::new(),
                },
                super::super::Frame {
                    time: 2,
                    direction: "sent".into(),
                    kind: "text".into(),
                    text: r#"{"n":2}"#.into(),
                    size: 7,
                    truncated: false,
                    binary: false,
                    hex: String::new(),
                    bytes: Vec::new(),
                },
            ],
            frame_stats: Default::default(),
            sse: None,
        }
    }

    #[test]
    fn default_scope_returns_only_metadata_and_masked_path() {
        let document = flow_document(&detail("application/json"), &FlowRequest::default());
        assert_eq!(document["scopes"], json!(["metadata", "pathQuery"]));
        assert_eq!(document["metadata"]["id"], 7);
        assert_eq!(document["metadata"]["host"], "api.test");
        assert!(document.get("metadata").unwrap().get("url").is_none());
        assert!(
            document["pathQuery"]["path"]
                .as_str()
                .unwrap()
                .contains("token=•••")
        );
        assert!(
            !document["pathQuery"]["url"]
                .as_str()
                .unwrap()
                .contains("secret")
        );
        assert!(document.get("headers").is_none());
        assert!(document.get("responseBody").is_none());
    }

    #[test]
    fn headers_bodies_events_and_frames_are_masked_and_can_be_unmasked() {
        let request = FlowRequest {
            scopes: vec![
                TrafficScope::PathQuery,
                TrafficScope::Headers,
                TrafficScope::RequestBody,
                TrafficScope::ResponseBody,
                TrafficScope::Sse,
                TrafficScope::WsFrames,
            ],
            ..FlowRequest::default()
        };
        let masked = flow_document(&detail("text/event-stream"), &request);
        assert_eq!(masked["headers"]["request"]["items"][0]["value"], "•••");
        assert_eq!(masked["headers"]["response"]["items"][0]["value"], "•••");
        assert!(
            !masked["requestBody"]["text"]
                .as_str()
                .unwrap()
                .contains("pa55")
        );
        assert!(
            masked["requestBody"]["text"]
                .as_str()
                .unwrap()
                .contains("good")
        );
        assert!(
            masked["sse"]["events"][0]["data"]
                .as_str()
                .unwrap()
                .contains("•••")
        );
        assert!(
            !masked["sse"]["events"][0]["data"]
                .as_str()
                .unwrap()
                .contains("sse-secret")
        );
        assert!(
            !masked["wsFrames"]["frames"][0]["text"]
                .as_str()
                .unwrap()
                .contains("frame-secret")
        );
        let raw = flow_document(
            &detail("text/event-stream"),
            &FlowRequest {
                include_sensitive: true,
                ..request
            },
        );
        assert_eq!(
            raw["headers"]["request"]["items"][0]["value"],
            "Bearer secret"
        );
        assert!(
            raw["requestBody"]["text"]
                .as_str()
                .unwrap()
                .contains("pa55")
        );
        assert!(
            raw["sse"]["events"][0]["data"]
                .as_str()
                .unwrap()
                .contains("sse-secret")
        );
        assert!(
            raw["wsFrames"]["frames"][0]["text"]
                .as_str()
                .unwrap()
                .contains("frame-secret")
        );
        assert_eq!(raw["pathQuery"]["path"], "/v1?a=1&token=secret-value");
    }

    #[test]
    fn text_lists_and_events_page_with_next_offsets() {
        let document = flow_document(&detail("text/event-stream"), &FlowRequest::default());
        let long_body = "a".repeat(50);
        let value = body_read(&payload(Vec::new(), &long_body, false), false, 10, 20);
        assert_eq!(value["text"], "a".repeat(20));
        assert_eq!(value["offset"], 10);
        assert_eq!(value["totalChars"], 50);
        assert_eq!(value["nextOffset"], 30);
        assert_eq!(value["truncated"], true);

        let items: Vec<Value> = (0..10).map(|n| json!({"n": n})).collect();
        let (page, total, next, truncated) = take_page(items, 2, 3, 10_000);
        assert_eq!(total, 10);
        assert_eq!(page.len(), 3);
        assert_eq!(page[0]["n"], 2);
        assert_eq!(next, Some(5));
        assert!(truncated);
        let (page, _, next, _) = take_page(vec![json!({"a": "x".repeat(100)})], 0, 10, 10);
        assert_eq!(page.len(), 1);
        assert_eq!(next, None);
        // SSE events are paged by offset and limited.
        let request = FlowRequest {
            scopes: vec![TrafficScope::Sse],
            offset: 0,
            limit: 1,
            ..FlowRequest::default()
        };
        let mut stream = detail("text/event-stream");
        stream.response.text = "data: one\n\ndata: two\n\n".into();
        let sse = flow_document(&stream, &request);
        assert_eq!(sse["sse"]["events"].as_array().unwrap().len(), 1);
        assert_eq!(sse["sse"]["nextOffset"], 1);
        let _ = document;
    }

    #[test]
    fn non_sse_responses_report_no_events_and_bad_body_text_is_kept() {
        let document = flow_document(
            &detail("application/json"),
            &FlowRequest {
                scopes: vec![TrafficScope::Sse],
                ..FlowRequest::default()
            },
        );
        assert_eq!(document["sse"]["applicable"], false);
        assert!(document["sse"]["events"].as_array().unwrap().is_empty());
        assert_eq!(mask_body("token=abc&page=2"), "token=•••&page=2");
        assert_eq!(
            mask_body("plain text without pairs"),
            "plain text without pairs"
        );
    }
}
