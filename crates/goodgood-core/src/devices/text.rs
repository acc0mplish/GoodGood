//! Sanitized display text and privacy-preserving identifiers for devices.

use std::fmt;

use serde::{Serialize, Serializer};

/// Maximum characters kept for a device name or driver text.
pub(crate) const MAX_TEXT_CHARS: usize = 256;

/// Maximum characters kept for an instance ID.
pub(crate) const MAX_ID_CHARS: usize = 1024;

/// Turns a device or firmware string into single-line text of bounded length.
/// Control and direction-changing characters become visible marks.
pub(crate) fn clean(text: &str, max_chars: usize) -> Option<String> {
    let single_line: String = text
        .chars()
        .map(|character| match character {
            '\r' | '\n' | '\t' => ' ',
            other => other,
        })
        .collect();
    let visible = crate::event_log::detail::visible(&single_line);
    let trimmed = visible.trim();
    if trimmed.is_empty() {
        return None;
    }
    Some(trimmed.chars().take(max_chars).collect())
}

/// Cleaned text for names, models, manufacturers and driver fields.
pub(crate) fn clean_text(text: &str) -> Option<String> {
    clean(text, MAX_TEXT_CHARS)
}

/// Cleaned text for an instance ID.
pub(crate) fn clean_id(text: &str) -> Option<String> {
    clean(text, MAX_ID_CHARS)
}

/// A string that may carry a serial number, Bluetooth address, or a name the
/// user gave the device. The interface can read it through [`PrivateText::as_str`],
/// while `Serialize` and `Debug` output never contain the value.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct PrivateText(String);

impl PrivateText {
    pub(crate) fn new(value: String) -> Self {
        Self(value)
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

impl fmt::Debug for PrivateText {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("PrivateText(<hidden>)")
    }
}

impl Serialize for PrivateText {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        serializer.serialize_unit()
    }
}

/// Reduces hardware IDs to the manufacturer and product identifiers only.
///
/// `USB\VID_045E&PID_0825&REV_0100` becomes `USB\VID_045E&PID_0825`; the
/// revision, subsystem, interface and serial-like suffixes are dropped. IDs
/// without a vendor and product pair, such as some Bluetooth IDs, yield `None`
/// rather than carrying an address.
pub(crate) fn public_hardware_id(ids: &[String]) -> Option<String> {
    ids.iter().find_map(|id| reduce_hardware_id(id))
}

fn reduce_hardware_id(id: &str) -> Option<String> {
    let upper = id.to_ascii_uppercase();
    let vendor = find_token(&upper, 0, &["VID_", "VEN_"])?;
    let product = find_token(&upper, vendor.1, &["PID_", "DEV_"])?;
    let value = format!(
        "{}&{}",
        &upper[vendor.0..vendor.1],
        &upper[product.0..product.1]
    );
    let prefix = id
        .split('\\')
        .next()
        .filter(|prefix| {
            !prefix.is_empty()
                && prefix
                    .chars()
                    .all(|character| character.is_ascii_alphanumeric() || character == '_')
        })
        .map(|prefix| format!("{}\\", prefix.to_ascii_uppercase()));
    clean(
        &format!("{}{value}", prefix.unwrap_or_default()),
        MAX_TEXT_CHARS,
    )
}

/// Finds `tag` followed by exactly four hexadecimal digits at a token boundary.
fn find_token(text: &str, from: usize, tags: &[&str]) -> Option<(usize, usize)> {
    let bytes = text.as_bytes();
    for tag in tags {
        let mut search = from;
        while let Some(offset) = text.get(search..)?.find(tag) {
            let start = search + offset;
            let value_start = start + tag.len();
            let value_end = value_start + 4;
            let boundary = start == 0 || !bytes[start - 1].is_ascii_alphanumeric();
            if boundary
                && value_end <= bytes.len()
                && bytes[value_start..value_end]
                    .iter()
                    .all(u8::is_ascii_hexdigit)
            {
                return Some((start, value_end));
            }
            search = value_start;
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_is_bounded_and_control_and_direction_characters_are_replaced() {
        assert_eq!(
            clean("  Mouse\r\n\u{202e}pro\u{0001}\t", 256).as_deref(),
            Some("Mouse  \u{fffd}pro\u{2401}")
        );
        let long = "a".repeat(MAX_TEXT_CHARS + 40);
        assert_eq!(
            clean(&long, MAX_TEXT_CHARS).unwrap().chars().count(),
            MAX_TEXT_CHARS
        );
        assert_eq!(clean(" \r\n ", MAX_TEXT_CHARS), None);
        assert_eq!(clean_id("USB\\VID_1"), Some("USB\\VID_1".to_owned()));
    }

    #[test]
    fn private_text_stays_out_of_debug_and_serialized_output() {
        let private = PrivateText::new("Jane's Mouse serial 1234".to_owned());
        assert_eq!(private.as_str(), "Jane's Mouse serial 1234");
        assert_eq!(format!("{private:?}"), "PrivateText(<hidden>)");
        assert!(!format!("{private:?}").contains("Jane"));
        let json = serde_json::to_string(&private).unwrap();
        assert!(!json.contains("Jane") && !json.contains("1234"));
    }

    #[test]
    fn hardware_ids_keep_only_vendor_and_product() {
        let id = |value: &str| vec![value.to_owned()];
        assert_eq!(
            public_hardware_id(&id(r"USB\VID_045E&PID_0825&REV_0100")).as_deref(),
            Some(r"USB\VID_045E&PID_0825")
        );
        assert_eq!(
            public_hardware_id(&id(r"PCI\VEN_8086&DEV_A70D&SUBSYS_12345678&REV_01")).as_deref(),
            Some(r"PCI\VEN_8086&DEV_A70D")
        );
        assert_eq!(
            public_hardware_id(&id(r"HID\VID_046D&PID_C52B&MI_00&Col01")).as_deref(),
            Some(r"HID\VID_046D&PID_C52B")
        );
        assert_eq!(
            public_hardware_id(&["HID_DEVICE_SYSTEM_MOUSE".to_owned()]),
            None
        );
        assert_eq!(
            public_hardware_id(&["BTHLE\\DEV_98B6EAB1B599".to_owned()]),
            None,
            "a Bluetooth address is not a product identifier"
        );
        assert_eq!(
            public_hardware_id(&id(r"USB\VID_123&PID_4567")),
            None,
            "a short vendor number is rejected"
        );
    }
}
