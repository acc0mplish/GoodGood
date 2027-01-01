//! Environment variable and hosts file editors.
//!
//! The registry and hosts file are shared machine state, so the same rules
//! apply to both editors: validate before writing, keep a timestamped backup
//! of the previous state, apply changes as one unit with rollback on failure,
//! and never log the edited values.
pub mod backup;
pub mod env;
pub mod hosts;
pub mod protocol;

use serde::{Deserialize, Serialize};
use std::time::{SystemTime, UNIX_EPOCH};

/// A failure of an editor operation. `code` names a localized message and
/// `os_code` is the original Win32 error code, when Windows returned one.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EditorError {
    pub code: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub os_code: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rollback_os_code: Option<u32>,
}

impl EditorError {
    pub fn new(code: impl Into<String>) -> Self {
        Self {
            code: code.into(),
            os_code: None,
            rollback_os_code: None,
        }
    }

    pub fn with_os(code: impl Into<String>, os_code: u32) -> Self {
        Self {
            code: code.into(),
            os_code: Some(os_code),
            rollback_os_code: None,
        }
    }

    pub fn io(code: impl Into<String>, error: &std::io::Error) -> Self {
        let code = code.into();
        match error.raw_os_error() {
            Some(raw) => Self::with_os(code, raw as u32),
            None => Self::new(code),
        }
    }

    /// Marks that undoing a failed change also failed with `os_code`.
    pub fn rollback_failed(mut self, os_code: u32) -> Self {
        self.rollback_os_code = Some(os_code);
        self
    }
}

/// A successful backup-producing operation.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SaveOutcome {
    pub changed: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub backup: Option<String>,
}

pub(crate) fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis().min(i64::MAX as u128) as i64)
        .unwrap_or(0)
}

pub fn encode_hex(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        out.push(DIGITS[(byte >> 4) as usize] as char);
        out.push(DIGITS[(byte & 0x0f) as usize] as char);
    }
    out
}

pub fn decode_hex(text: &str) -> Option<Vec<u8>> {
    if !text.len().is_multiple_of(2) {
        return None;
    }
    let byte = |pair: &str| u8::from_str_radix(pair, 16).ok();
    text.as_bytes()
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| std::str::from_utf8(pair).ok().and_then(byte))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::{decode_hex, encode_hex};

    #[test]
    fn hex_round_trips_arbitrary_bytes() {
        let bytes = [0u8, 1, 15, 16, 127, 128, 255];
        assert_eq!(encode_hex(&bytes), "00010f107f80ff");
        assert_eq!(decode_hex("00010f107f80ff"), Some(bytes.to_vec()));
        assert_eq!(decode_hex(""), Some(Vec::new()));
        assert_eq!(decode_hex("0"), None);
        assert_eq!(decode_hex("zz"), None);
    }
}
