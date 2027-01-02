//! Server-sent events decoded from a `text/event-stream` response while the
//! proxy relays it. The parser never touches the bytes forwarded to the
//! client; it only observes them and keeps a bounded view for the interface.

use serde::Serialize;

/// The most event and comment items kept for one stream.
pub const SSE_ITEM_LIMIT: usize = 500;
/// The most text bytes kept across the items of one stream.
pub const SSE_BYTE_LIMIT: usize = 256 * 1024;
/// The most text bytes kept for one event's `data` field.
pub const SSE_ITEM_BYTE_LIMIT: usize = 64 * 1024;
/// The longest single line the parser buffers before dropping the rest.
const SSE_LINE_LIMIT: usize = 128 * 1024;

/// One parsed event or comment line from a server-sent event stream.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SseItem {
    /// Arrival time of the event's first line or the comment line, Unix ms.
    pub time: u64,
    /// `event` or `comment`.
    pub kind: String,
    /// Event name from the `event` field; empty for the default event.
    pub event: String,
    /// Joined `data` lines, or the comment text for a comment.
    pub data: String,
    /// Last `id` field value carried by the event; empty when absent.
    pub id: String,
    /// `retry` field value in milliseconds when present and valid.
    pub retry: Option<u64>,
    /// Size of the raw lines that produced this item, in bytes.
    pub size: usize,
    /// Whether the stored body was cut at the parser's byte limit.
    pub truncated: bool,
}

/// The bounded view of one SSE stream kept with the exchange.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SseView {
    pub items: Vec<SseItem>,
    /// Data events seen since the response began, including dropped items.
    pub events: u64,
    /// Comment lines seen since the response began, including dropped items.
    pub comments: u64,
    /// Items dropped from the front because a display buffer limit was hit.
    pub dropped: u64,
    /// Items currently kept.
    pub remaining: usize,
    /// True when items were dropped or any kept item was cut.
    pub truncated: bool,
    pub first_event_at: Option<u64>,
    pub last_activity_at: Option<u64>,
    /// True while the response is still being relayed.
    pub streaming: bool,
    pub ended: bool,
    /// Empty while streaming, otherwise one of `completed`, `upstreamError`,
    /// `clientClosed`, `timeout` or `error`.
    pub end_reason: String,
    /// Raw response bytes observed so far.
    pub bytes: u64,
}

impl Default for SseView {
    fn default() -> Self {
        Self {
            items: Vec::new(),
            events: 0,
            comments: 0,
            dropped: 0,
            remaining: 0,
            truncated: false,
            first_event_at: None,
            last_activity_at: None,
            streaming: true,
            ended: false,
            end_reason: String::new(),
            bytes: 0,
        }
    }
}

/// Maps a relay error code to the end reason shown for an SSE stream.
pub fn end_reason(error: Option<&str>) -> &'static str {
    match error {
        None => "completed",
        Some("clientWriteFailed") | Some("clientClosed") => "clientClosed",
        Some("upstreamTimeout") | Some("timeout") => "timeout",
        Some("responseRelayFailed") | Some("upstreamWriteFailed") | Some("upstreamClosed") => {
            "upstreamError"
        }
        Some(_) => "error",
    }
}

fn item_cost(item: &SseItem) -> usize {
    item.data.len() + item.event.len() + item.id.len() + 64
}

fn push_limited(data: &mut String, value: &str, truncated: &mut bool) {
    if data.len().saturating_add(value.len()) <= SSE_ITEM_BYTE_LIMIT {
        data.push_str(value);
        return;
    }
    let mut end = value.len().min(SSE_ITEM_BYTE_LIMIT - data.len());
    while end > 0 && !value.is_char_boundary(end) {
        end -= 1;
    }
    data.push_str(&value[..end]);
    *truncated = true;
}

/// Parses server-sent event bytes across arbitrary chunk boundaries.
pub struct SseParser {
    line: Vec<u8>,
    line_overflow: bool,
    line_bytes: usize,
    line_time: Option<u64>,
    pending_cr: bool,
    block_bytes: usize,
    block_time: Option<u64>,
    data_seen: bool,
    event: String,
    data: String,
    data_truncated: bool,
    id: String,
    retry: Option<u64>,
    has_fields: bool,
}

impl Default for SseParser {
    fn default() -> Self {
        Self::new()
    }
}

impl SseParser {
    pub fn new() -> Self {
        Self {
            line: Vec::new(),
            line_overflow: false,
            line_bytes: 0,
            line_time: None,
            pending_cr: false,
            block_bytes: 0,
            block_time: None,
            data_seen: false,
            event: String::new(),
            data: String::new(),
            data_truncated: false,
            id: String::new(),
            retry: None,
            has_fields: false,
        }
    }

    /// Feeds one chunk and returns the items it completed. The caller's
    /// `now` is the arrival time in Unix milliseconds.
    pub fn feed(&mut self, bytes: &[u8], now: u64) -> Vec<SseItem> {
        let mut out = Vec::new();
        for &byte in bytes {
            if self.pending_cr {
                if byte == b'\n' {
                    self.pending_cr = false;
                    self.line_bytes = self.line_bytes.saturating_add(1);
                    self.finish_line(now, &mut out);
                    continue;
                }
                self.pending_cr = false;
                self.finish_line(now, &mut out);
            }
            self.line_bytes = self.line_bytes.saturating_add(1);
            if self.line_time.is_none() {
                self.line_time = Some(now);
            }
            match byte {
                b'\n' => self.finish_line(now, &mut out),
                b'\r' => self.pending_cr = true,
                _ => {
                    if self.line.len() < SSE_LINE_LIMIT {
                        self.line.push(byte);
                    } else {
                        self.line_overflow = true;
                    }
                }
            }
        }
        out
    }

    /// Flushes an event whose terminating blank line never arrived. Comments
    /// were already emitted as their lines completed.
    pub fn finish(&mut self, now: u64, out: &mut Vec<SseItem>) {
        if self.pending_cr {
            self.pending_cr = false;
            self.finish_line(now, out);
        }
        if !self.line.is_empty() || self.line_overflow {
            self.finish_line(now, out);
        }
        if self.has_fields {
            let size = self.block_bytes.saturating_add(self.line_bytes.max(1));
            self.emit_event(now, out, size);
        }
        self.reset_line();
    }

    fn reset_line(&mut self) {
        self.line.clear();
        self.line_overflow = false;
        self.line_bytes = 0;
        self.line_time = None;
    }

    fn finish_line(&mut self, now: u64, out: &mut Vec<SseItem>) {
        let line = std::mem::take(&mut self.line);
        let overflow = std::mem::take(&mut self.line_overflow);
        let bytes = std::mem::take(&mut self.line_bytes);
        let time = self.line_time.take().unwrap_or(now);
        if line.is_empty() && !overflow {
            if self.has_fields {
                let size = self.block_bytes.saturating_add(bytes);
                self.emit_event(now, out, size);
            } else {
                self.block_bytes = 0;
                self.block_time = None;
            }
            return;
        }
        if line.first() == Some(&b':') {
            let text = String::from_utf8_lossy(&line[1..]).into_owned();
            out.push(SseItem {
                time,
                kind: "comment".into(),
                event: String::new(),
                data: text,
                id: String::new(),
                retry: None,
                size: bytes,
                truncated: overflow,
            });
            return;
        }
        self.has_fields = true;
        if self.block_time.is_none() {
            self.block_time = Some(time);
        }
        self.block_bytes = self.block_bytes.saturating_add(bytes);
        let (field, value) = match line.iter().position(|&byte| byte == b':') {
            Some(at) => {
                let field = String::from_utf8_lossy(&line[..at]).into_owned();
                let mut value = &line[at + 1..];
                if value.first() == Some(&b' ') {
                    value = &value[1..];
                }
                (field, String::from_utf8_lossy(value).into_owned())
            }
            None => (String::from_utf8_lossy(&line).into_owned(), String::new()),
        };
        match field.as_str() {
            "event" => {
                self.event = value;
                if overflow {
                    self.event.push('…');
                }
            }
            "data" => {
                if self.data_seen {
                    push_limited(&mut self.data, "\n", &mut self.data_truncated);
                }
                self.data_seen = true;
                push_limited(&mut self.data, &value, &mut self.data_truncated);
                if overflow {
                    self.data_truncated = true;
                }
            }
            "id" => {
                if !value.contains('\0') {
                    self.id = value;
                }
            }
            "retry" => {
                if !value.is_empty() && value.bytes().all(|byte| byte.is_ascii_digit()) {
                    self.retry = value.parse().ok();
                }
            }
            _ => {}
        }
    }

    fn emit_event(&mut self, now: u64, out: &mut Vec<SseItem>, size: usize) {
        let time = self.block_time.unwrap_or(now);
        out.push(SseItem {
            time,
            kind: "event".into(),
            event: std::mem::take(&mut self.event),
            data: std::mem::take(&mut self.data),
            id: std::mem::take(&mut self.id),
            retry: self.retry.take(),
            size: size.max(1),
            truncated: self.data_truncated,
        });
        self.data_seen = false;
        self.data_truncated = false;
        self.has_fields = false;
        self.block_bytes = 0;
        self.block_time = None;
    }
}

/// The bounded event list of one live SSE response.
pub struct SseStream {
    parser: SseParser,
    view: SseView,
    stored_bytes: usize,
}

impl Default for SseStream {
    fn default() -> Self {
        Self::new()
    }
}

impl SseStream {
    pub fn new() -> Self {
        Self {
            parser: SseParser::new(),
            view: SseView::default(),
            stored_bytes: 0,
        }
    }

    pub fn feed(&mut self, bytes: &[u8], now: u64) {
        if self.view.ended {
            return;
        }
        self.view.bytes = self.view.bytes.saturating_add(bytes.len() as u64);
        self.view.last_activity_at = Some(now);
        let items = self.parser.feed(bytes, now);
        for item in items {
            self.push(item);
        }
    }

    pub fn finish(&mut self, now: u64, reason: &str) {
        if self.view.ended {
            return;
        }
        let mut pending = Vec::new();
        self.parser.finish(now, &mut pending);
        for item in pending {
            self.push(item);
        }
        self.view.ended = true;
        self.view.streaming = false;
        self.view.end_reason = reason.to_owned();
    }

    fn push(&mut self, item: SseItem) {
        if item.kind == "comment" {
            self.view.comments = self.view.comments.saturating_add(1);
        } else {
            self.view.events = self.view.events.saturating_add(1);
            if self.view.first_event_at.is_none() {
                self.view.first_event_at = Some(item.time);
            }
        }
        let cost = item_cost(&item);
        while !self.view.items.is_empty()
            && (self.view.items.len() >= SSE_ITEM_LIMIT
                || self.stored_bytes.saturating_add(cost) > SSE_BYTE_LIMIT)
        {
            let old = self.view.items.remove(0);
            self.stored_bytes = self.stored_bytes.saturating_sub(item_cost(&old));
            self.view.dropped = self.view.dropped.saturating_add(1);
        }
        self.stored_bytes = self.stored_bytes.saturating_add(cost);
        self.view.items.push(item);
        self.view.remaining = self.view.items.len();
        self.view.truncated =
            self.view.dropped > 0 || self.view.items.iter().any(|item| item.truncated);
    }

    pub fn view(&self) -> SseView {
        let mut view = self.view.clone();
        view.remaining = view.items.len();
        view
    }

    pub fn events(&self) -> u64 {
        self.view.events
    }

    pub fn comments(&self) -> u64 {
        self.view.comments
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_multiline_data_comments_id_retry_and_crlf() {
        let mut parser = SseParser::new();
        let input = b": hello\r\nevent: update\r\nid: 42\r\nretry: 1500\r\ndata: first\r\ndata:second\r\n\r\n";
        let items = parser.feed(input, 10);
        assert_eq!(items.len(), 2);
        let comment = &items[0];
        assert_eq!(comment.kind, "comment");
        assert_eq!(comment.data, " hello");
        assert_eq!(comment.size, 9);
        let event = &items[1];
        assert_eq!(event.kind, "event");
        assert_eq!(event.event, "update");
        assert_eq!(event.data, "first\nsecond");
        assert_eq!(event.id, "42");
        assert_eq!(event.retry, Some(1500));
        assert_eq!(event.time, 10);
        assert_eq!(event.size, input.len() - comment.size);
        assert!(!event.truncated);
    }

    #[test]
    fn parses_arbitrary_chunk_boundaries_without_losing_events() {
        let input = "event: token\ndata: {\"a\":1}\n\ndata: 두 번째\n\nretry: x\nid: 7\n\n";
        let bytes = input.as_bytes();
        let mut parser = SseParser::new();
        let mut items = Vec::new();
        for chunk in bytes.chunks(3) {
            items.extend(parser.feed(chunk, 20));
        }
        assert_eq!(items.len(), 3);
        assert_eq!(items[0].event, "token");
        assert_eq!(items[0].data, "{\"a\":1}");
        assert_eq!(items[1].data, "두 번째");
        assert_eq!(items[2].data, "");
        assert_eq!(items[2].id, "7");
        assert_eq!(items[2].retry, None);
    }

    #[test]
    fn flushes_an_unterminated_event_at_stream_end() {
        let mut parser = SseParser::new();
        assert!(parser.feed(b"data: tail", 30).is_empty());
        let mut items = Vec::new();
        parser.finish(35, &mut items);
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].data, "tail");
        assert_eq!(items[0].time, 30);
        assert!(parser.feed(b"data: after", 40).is_empty());
        parser.finish(41, &mut items);
        assert_eq!(items.len(), 2);
    }

    #[test]
    fn keeps_item_and_byte_limits_and_reports_truncation() {
        let mut stream = SseStream::new();
        for index in 0..(SSE_ITEM_LIMIT + 5) {
            let chunk = format!("data: item-{index}\n\n");
            stream.feed(chunk.as_bytes(), index as u64);
        }
        let view = stream.view();
        assert_eq!(view.events, (SSE_ITEM_LIMIT + 5) as u64);
        assert_eq!(view.dropped, 5);
        assert_eq!(view.items.len(), SSE_ITEM_LIMIT);
        assert_eq!(view.remaining, SSE_ITEM_LIMIT);
        assert!(view.truncated);
        assert_eq!(view.items[0].data, "item-5");
        assert_eq!(
            view.items.last().unwrap().data,
            format!("item-{}", SSE_ITEM_LIMIT + 4)
        );
        assert_eq!(view.first_event_at, Some(0));
        assert_eq!(view.last_activity_at, Some((SSE_ITEM_LIMIT + 4) as u64));

        let mut stream = SseStream::new();
        let large = format!("data: {}\n\n", "x".repeat(SSE_ITEM_BYTE_LIMIT + 10));
        stream.feed(large.as_bytes(), 1);
        let view = stream.view();
        assert_eq!(view.items.len(), 1);
        assert!(view.items[0].truncated);
        assert_eq!(view.items[0].data.len(), SSE_ITEM_BYTE_LIMIT);
        assert!(view.truncated);
    }

    #[test]
    fn byte_limit_drops_old_items_and_keeps_the_latest() {
        let mut stream = SseStream::new();
        let block = 10 * 1024;
        let count = SSE_BYTE_LIMIT / block + 5;
        for index in 0..count {
            let chunk = format!("data: {}{index}\n\n", "a".repeat(block));
            stream.feed(chunk.as_bytes(), index as u64);
        }
        let view = stream.view();
        assert!(view.truncated);
        assert!(view.dropped > 0);
        assert_eq!(view.events, count as u64);
        assert_eq!(view.remaining, view.items.len());
        assert!(
            view.items
                .last()
                .unwrap()
                .data
                .ends_with(&format!("{}", count - 1))
        );
        let stored: usize = view.items.iter().map(item_cost).sum();
        assert!(stored <= SSE_BYTE_LIMIT);
    }

    #[test]
    fn finish_records_end_reason_and_stops_accepting_bytes() {
        let mut stream = SseStream::new();
        stream.feed(b"data: one\n\n", 1);
        stream.finish(2, end_reason(Some("clientWriteFailed")));
        stream.feed(b"data: two\n\n", 3);
        let view = stream.view();
        assert!(view.ended);
        assert!(!view.streaming);
        assert_eq!(view.end_reason, "clientClosed");
        assert_eq!(view.items.len(), 1);
        assert_eq!(end_reason(None), "completed");
        assert_eq!(end_reason(Some("responseRelayFailed")), "upstreamError");
        assert_eq!(end_reason(Some("upstreamTimeout")), "timeout");
    }
}
