//! Bounded storage for captured WebSocket frames.
//!
//! Frames are kept in arrival order with a count and a byte limit. When a
//! limit is exceeded the oldest frames are dropped first and counted, so the
//! latest frame and the recent stream stay available.

use serde::Serialize;

/// The most frames kept for one WebSocket exchange.
pub const MAX_FRAMES: usize = 2000;
/// The most preview bytes kept across the frames of one exchange.
pub const MAX_FRAME_BYTES: usize = 2 * 1024 * 1024;
/// The most bytes shown as a hexadecimal preview of a binary frame.
pub const HEX_PREVIEW_BYTES: usize = 64;

/// One WebSocket frame (or reassembled fragmented message) observed on the wire.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Frame {
    pub time: u64,
    pub direction: String,
    pub kind: String,
    pub text: String,
    pub size: usize,
    pub truncated: bool,
    /// Whether the frame carries binary data rather than UTF-8 text.
    pub binary: bool,
    /// Hexadecimal preview of the first [`HEX_PREVIEW_BYTES`] bytes of a
    /// binary frame.
    pub hex: String,
    /// Preview bytes kept for saving a binary frame; not sent to the interface.
    #[serde(skip)]
    pub bytes: Vec<u8>,
}

impl Frame {
    pub fn text(
        time: u64,
        direction: &str,
        kind: &str,
        text: String,
        size: usize,
        truncated: bool,
    ) -> Self {
        Self {
            time,
            direction: direction.into(),
            kind: kind.into(),
            text,
            size,
            truncated,
            binary: false,
            hex: String::new(),
            bytes: Vec::new(),
        }
    }

    pub fn binary(
        time: u64,
        direction: &str,
        kind: &str,
        bytes: Vec<u8>,
        size: usize,
        truncated: bool,
    ) -> Self {
        Self {
            time,
            direction: direction.into(),
            kind: kind.into(),
            text: String::new(),
            size,
            truncated,
            binary: true,
            hex: preview_hex(&bytes),
            bytes,
        }
    }

    fn cost(&self) -> usize {
        self.text
            .len()
            .saturating_add(self.bytes.len())
            .saturating_add(self.hex.len())
            .saturating_add(32)
    }
}

/// Formats up to [`HEX_PREVIEW_BYTES`] bytes as lowercase hexadecimal pairs.
pub fn preview_hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len().min(HEX_PREVIEW_BYTES) * 2);
    for byte in bytes.iter().take(HEX_PREVIEW_BYTES) {
        use std::fmt::Write as _;
        let _ = write!(out, "{byte:02x}");
    }
    out
}

/// Counts and sizes of the frames seen for one WebSocket exchange.
#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FrameStats {
    /// Frames seen in both directions since the exchange began.
    pub total: u64,
    pub sent: u64,
    pub received: u64,
    pub sent_bytes: u64,
    pub received_bytes: u64,
    /// Oldest frames dropped to stay within the storage limits.
    pub dropped: u64,
    /// Frames currently kept.
    pub kept: usize,
    /// True when frames were dropped or any kept frame preview was cut.
    pub truncated: bool,
}

/// Bounded frame list of one WebSocket exchange.
#[derive(Clone, Debug)]
pub struct FrameStore {
    frames: Vec<Frame>,
    bytes: usize,
    dropped: u64,
    sent: u64,
    received: u64,
    sent_bytes: u64,
    received_bytes: u64,
    max_frames: usize,
    max_bytes: usize,
}

impl Default for FrameStore {
    fn default() -> Self {
        Self::with_limits(MAX_FRAMES, MAX_FRAME_BYTES)
    }
}

impl FrameStore {
    pub fn with_limits(max_frames: usize, max_bytes: usize) -> Self {
        Self {
            frames: Vec::new(),
            bytes: 0,
            dropped: 0,
            sent: 0,
            received: 0,
            sent_bytes: 0,
            received_bytes: 0,
            max_frames: max_frames.max(1),
            max_bytes: max_bytes.max(1),
        }
    }

    pub fn push(&mut self, frame: Frame) {
        let size = frame.size as u64;
        if frame.direction == "sent" {
            self.sent = self.sent.saturating_add(1);
            self.sent_bytes = self.sent_bytes.saturating_add(size);
        } else {
            self.received = self.received.saturating_add(1);
            self.received_bytes = self.received_bytes.saturating_add(size);
        }
        let cost = frame.cost();
        self.bytes = self.bytes.saturating_add(cost);
        self.frames.push(frame);
        while (self.frames.len() > self.max_frames
            || (self.bytes > self.max_bytes && self.frames.len() > 1))
            && !self.frames.is_empty()
        {
            let old = self.frames.remove(0);
            self.bytes = self.bytes.saturating_sub(old.cost());
            self.dropped = self.dropped.saturating_add(1);
        }
    }

    pub fn frames(&self) -> &[Frame] {
        &self.frames
    }

    pub fn len(&self) -> usize {
        self.frames.len()
    }

    pub fn is_empty(&self) -> bool {
        self.frames.is_empty()
    }

    pub fn frame(&self, index: usize) -> Option<&Frame> {
        self.frames.get(index)
    }

    pub fn stats(&self) -> FrameStats {
        FrameStats {
            total: self.sent.saturating_add(self.received),
            sent: self.sent,
            received: self.received,
            sent_bytes: self.sent_bytes,
            received_bytes: self.received_bytes,
            dropped: self.dropped,
            kept: self.frames.len(),
            truncated: self.dropped > 0 || self.frames.iter().any(|frame| frame.truncated),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frame_store_drops_oldest_frames_over_the_count_limit() {
        let mut store = FrameStore::with_limits(3, 1024 * 1024);
        for index in 0..5u64 {
            store.push(Frame::text(
                index,
                if index % 2 == 0 { "sent" } else { "received" },
                "TEXT",
                format!("frame-{index}"),
                7,
                false,
            ));
        }
        let stats = store.stats();
        assert_eq!(stats.total, 5);
        assert_eq!(stats.dropped, 2);
        assert_eq!(stats.kept, 3);
        assert_eq!(stats.sent, 3);
        assert_eq!(stats.received, 2);
        assert!(stats.truncated);
        let kept: Vec<&str> = store
            .frames()
            .iter()
            .map(|frame| frame.text.as_str())
            .collect();
        assert_eq!(kept, vec!["frame-2", "frame-3", "frame-4"]);
        assert_eq!(store.frame(0).unwrap().text, "frame-2");
        assert_eq!(store.frame(2).unwrap().text, "frame-4");
        assert!(store.frame(3).is_none());
    }

    #[test]
    fn frame_store_drops_oldest_over_the_byte_limit_and_keeps_the_latest() {
        let mut store = FrameStore::with_limits(100, 600);
        for index in 0..10u64 {
            store.push(Frame::text(
                index,
                "received",
                "TEXT",
                "x".repeat(200),
                200,
                false,
            ));
        }
        let stats = store.stats();
        assert!(stats.dropped > 0);
        assert!(stats.kept >= 1);
        assert_eq!(stats.kept, store.len());
        assert_eq!(stats.total, 10);
        assert!(stats.truncated);
        assert!(store.frames().len() >= 1);
        assert_eq!(store.frames().last().unwrap().time, 9);
    }

    #[test]
    fn binary_frames_keep_a_bounded_hex_preview_and_save_bytes() {
        let bytes: Vec<u8> = (0..200u8).collect();
        let frame = Frame::binary(10, "received", "BINARY", bytes.clone(), bytes.len(), true);
        assert!(frame.binary);
        assert!(frame.text.is_empty());
        assert_eq!(frame.hex.len(), HEX_PREVIEW_BYTES * 2);
        assert!(frame.hex.starts_with("0001020304"));
        assert_eq!(frame.bytes, bytes);
        let mut store = FrameStore::default();
        store.push(frame);
        assert_eq!(store.stats().received_bytes, 200);
        assert_eq!(store.stats().truncated, true);
        let serialized = serde_json::to_value(store.frame(0).unwrap()).unwrap();
        assert_eq!(serialized["binary"], true);
        assert!(serialized["hex"].as_str().unwrap().starts_with("000102"));
        assert!(serialized.get("bytes").is_none());
    }
}
