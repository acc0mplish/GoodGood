//! Safe, bounded reads of PnP device node properties through `CM_Get_DevNode_PropertyW`.
//!
//! Every read is a query; nothing here changes a device. Values are asked for
//! their size first, capped, and retried when the reported size changes between
//! the two calls. Values that do not match the expected type or length are
//! treated as unread (`None`) rather than guessed.

use windows::Win32::Devices::DeviceAndDriverInstallation::{
    CM_Get_DevNode_PropertyW, CONFIGRET, CR_BUFFER_SMALL, CR_SUCCESS,
};
use windows::Win32::Devices::Properties::{
    DEVPROP_TYPE_FILETIME, DEVPROP_TYPE_GUID, DEVPROP_TYPE_STRING, DEVPROP_TYPE_STRING_LIST,
    DEVPROP_TYPE_UINT32, DEVPROPTYPE,
};
use windows::Win32::Foundation::{DEVPROPKEY, FILETIME, SYSTEMTIME};
use windows::Win32::System::Time::FileTimeToSystemTime;

/// Largest property value read, in bytes. A bigger value is treated as unread.
pub(crate) const MAX_PROPERTY_BYTES: usize = 64 * 1024;

/// How many times a changing property may be queried before giving up.
const MAX_ATTEMPTS: usize = 3;

fn fetch(node: u32, key: &DEVPROPKEY) -> Option<(DEVPROPTYPE, Vec<u8>)> {
    fetch_with(MAX_PROPERTY_BYTES, |buffer, size, kind| {
        let pointer = buffer.map(|bytes| bytes.as_mut_ptr().cast());
        unsafe { CM_Get_DevNode_PropertyW(node, key, kind, pointer, size, 0) }
    })
}

fn fetch_with(
    max: usize,
    mut call: impl FnMut(Option<&mut [u8]>, &mut u32, &mut DEVPROPTYPE) -> CONFIGRET,
) -> Option<(DEVPROPTYPE, Vec<u8>)> {
    for _ in 0..MAX_ATTEMPTS {
        let mut kind = DEVPROPTYPE::default();
        let mut size = 0u32;
        let status = call(None, &mut size, &mut kind);
        if status != CR_BUFFER_SMALL && status != CR_SUCCESS {
            return None;
        }
        let needed = size as usize;
        if needed == 0 || needed > max {
            return None;
        }
        let mut bytes = vec![0u8; needed];
        let mut used = needed as u32;
        let status = call(Some(&mut bytes), &mut used, &mut kind);
        if status == CR_BUFFER_SMALL {
            // The value changed size between the two calls; ask again.
            continue;
        }
        if status != CR_SUCCESS {
            return None;
        }
        let used = used as usize;
        if used > bytes.len() {
            return None;
        }
        bytes.truncate(used);
        return Some((kind, bytes));
    }
    None
}

/// Raw typed property bytes, which callers that need several types decode themselves.
pub(crate) fn bytes(node: u32, key: &DEVPROPKEY) -> Option<(DEVPROPTYPE, Vec<u8>)> {
    fetch(node, key)
}

fn utf16(bytes: &[u8]) -> Option<Vec<u16>> {
    let (pairs, rest) = bytes.as_chunks::<2>();
    if !rest.is_empty() {
        return None;
    }
    Some(pairs.iter().map(|pair| u16::from_le_bytes(*pair)).collect())
}

fn join_utf16(words: &[u16], strict: bool) -> Option<String> {
    if strict {
        String::from_utf16(words).ok()
    } else {
        Some(String::from_utf16_lossy(words))
    }
}

/// Decodes a NUL-terminated UTF-16 property string strictly, trimmed and non-empty.
pub(crate) fn decode_string(bytes: &[u8]) -> Option<String> {
    let words = utf16(bytes)?;
    let end = words.iter().position(|&word| word == 0)?;
    let value = join_utf16(&words[..end], true)?.trim().to_owned();
    (!value.is_empty()).then_some(value)
}

/// Decodes a UTF-16 property string tolerating missing terminators and invalid surrogates.
pub(crate) fn decode_string_lossy(bytes: &[u8]) -> Option<String> {
    let words = utf16(bytes)?;
    let end = words
        .iter()
        .position(|&word| word == 0)
        .unwrap_or(words.len());
    let value = join_utf16(&words[..end], false)?;
    (!value.is_empty()).then_some(value)
}

/// Decodes a REG_MULTI_SZ-style property string list.
pub(crate) fn decode_string_list(bytes: &[u8]) -> Option<Vec<String>> {
    let words = utf16(bytes)?;
    let values: Vec<String> = words
        .split(|&word| word == 0)
        .filter(|part| !part.is_empty())
        .map(|part| String::from_utf16_lossy(part).trim().to_owned())
        .filter(|value| !value.is_empty())
        .collect();
    (!values.is_empty()).then_some(values)
}

/// Decodes a little-endian 32-bit property value.
pub(crate) fn decode_u32(bytes: &[u8]) -> Option<u32> {
    Some(u32::from_le_bytes(bytes.try_into().ok()?))
}

/// Decodes a little-endian FILETIME value, rejecting the zero and maximum sentinels.
pub(crate) fn decode_filetime(bytes: &[u8]) -> Option<FILETIME> {
    let ticks = u64::from_le_bytes(bytes.try_into().ok()?);
    if ticks == 0 || ticks == u64::MAX {
        return None;
    }
    Some(FILETIME {
        dwLowDateTime: ticks as u32,
        dwHighDateTime: (ticks >> 32) as u32,
    })
}

fn filetime_date(filetime: FILETIME) -> Option<String> {
    let mut date = SYSTEMTIME::default();
    // Property dates are UTC calendar dates, never shifted to local time.
    unsafe { FileTimeToSystemTime(&filetime, &mut date) }.ok()?;
    Some(format!(
        "{:04}-{:02}-{:02}",
        date.wYear, date.wMonth, date.wDay
    ))
}

/// Formats a little-endian FILETIME as `YYYY-MM-DD`.
#[cfg(test)]
pub(crate) fn decode_date(bytes: &[u8]) -> Option<String> {
    filetime_date(decode_filetime(bytes)?)
}

/// Decodes and formats a binary GUID property as lowercase hyphenated text.
pub(crate) fn decode_guid(bytes: &[u8]) -> Option<String> {
    let bytes: [u8; 16] = bytes.try_into().ok()?;
    let data1 = u32::from_le_bytes(bytes[..4].try_into().ok()?);
    let data2 = u16::from_le_bytes(bytes[4..6].try_into().ok()?);
    let data3 = u16::from_le_bytes(bytes[6..8].try_into().ok()?);
    Some(format!(
        "{data1:08x}-{data2:04x}-{data3:04x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
        bytes[8], bytes[9], bytes[10], bytes[11], bytes[12], bytes[13], bytes[14], bytes[15]
    ))
}

/// A trimmed, non-empty UTF-16 device property.
pub(crate) fn string(node: u32, key: &DEVPROPKEY) -> Option<String> {
    let (kind, data) = fetch(node, key)?;
    (kind == DEVPROP_TYPE_STRING)
        .then(|| decode_string(&data))
        .flatten()
}

/// A UTF-16 device property decoded lossily without trimming.
pub(crate) fn string_lossy(node: u32, key: &DEVPROPKEY) -> Option<String> {
    let (kind, data) = fetch(node, key)?;
    (kind == DEVPROP_TYPE_STRING)
        .then(|| decode_string_lossy(&data))
        .flatten()
}

/// A multi-string device property.
pub(crate) fn string_list(node: u32, key: &DEVPROPKEY) -> Option<Vec<String>> {
    let (kind, data) = fetch(node, key)?;
    (kind == DEVPROP_TYPE_STRING_LIST)
        .then(|| decode_string_list(&data))
        .flatten()
}

/// A 32-bit unsigned device property.
pub(crate) fn u32(node: u32, key: &DEVPROPKEY) -> Option<u32> {
    let (kind, data) = fetch(node, key)?;
    (kind == DEVPROP_TYPE_UINT32)
        .then(|| decode_u32(&data))
        .flatten()
}

/// A `FILETIME` device property.
pub(crate) fn filetime(node: u32, key: &DEVPROPKEY) -> Option<FILETIME> {
    let (kind, data) = fetch(node, key)?;
    (kind == DEVPROP_TYPE_FILETIME)
        .then(|| decode_filetime(&data))
        .flatten()
}

/// A `FILETIME` device property formatted as `YYYY-MM-DD`.
pub(crate) fn date(node: u32, key: &DEVPROPKEY) -> Option<String> {
    let date = filetime(node, key)?;
    filetime_date(date)
}

/// A GUID device property formatted as lowercase hyphenated text.
pub(crate) fn guid_string(node: u32, key: &DEVPROPKEY) -> Option<String> {
    let (kind, data) = fetch(node, key)?;
    (kind == DEVPROP_TYPE_GUID)
        .then(|| decode_guid(&data))
        .flatten()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn utf16_bytes(text: &str) -> Vec<u8> {
        text.encode_utf16().flat_map(u16::to_le_bytes).collect()
    }

    #[test]
    fn fetch_retries_when_the_size_changes_between_calls() {
        let mut calls = 0;
        let (kind, bytes) = fetch_with(64, |buffer, size, kind| {
            calls += 1;
            *kind = DEVPROP_TYPE_STRING;
            match (calls, buffer) {
                (1, None) => {
                    *size = 4;
                    CR_BUFFER_SMALL
                }
                (2, Some(_)) => {
                    *size = 8;
                    CR_BUFFER_SMALL
                }
                (3, None) => {
                    *size = 8;
                    CR_BUFFER_SMALL
                }
                (4, Some(buffer)) => {
                    buffer.copy_from_slice(b"changed\0");
                    *size = 8;
                    CR_SUCCESS
                }
                _ => panic!("unexpected call {calls}"),
            }
        })
        .unwrap();
        assert_eq!(kind, DEVPROP_TYPE_STRING);
        assert_eq!(bytes, b"changed\0");
    }

    #[test]
    fn fetch_caps_values_and_gives_up_after_three_attempts() {
        let large = fetch_with(4, |_, size, _| {
            *size = 8;
            CR_BUFFER_SMALL
        });
        assert!(large.is_none());
        let mut calls = 0;
        let changing = fetch_with(1024, |_, size, _| {
            calls += 1;
            *size = 4;
            CR_BUFFER_SMALL
        });
        assert!(changing.is_none());
        assert_eq!(calls, MAX_ATTEMPTS * 2);
    }

    #[test]
    fn strings_keep_strict_and_lossy_decoding_semantics() {
        let encoded = utf16_bytes("32.0.15.9999\0");
        assert_eq!(decode_string(&encoded).as_deref(), Some("32.0.15.9999"));
        assert_eq!(
            decode_string(&encoded[..encoded.len() - 2]),
            None,
            "strict decoding requires the terminator"
        );
        assert_eq!(decode_string(&[0]), None);
        assert_eq!(
            decode_string_lossy(&encoded[..encoded.len() - 2]).as_deref(),
            Some("32.0.15.9999")
        );
        assert_eq!(decode_string(b"a\0"), None);
    }

    #[test]
    fn string_lists_are_split_on_nul_and_empties_are_dropped() {
        let encoded = utf16_bytes("USB\\VID_1&PID_2\0USB\\VID_3&PID_4\0\0");
        assert_eq!(
            decode_string_list(&encoded),
            Some(vec![
                "USB\\VID_1&PID_2".to_owned(),
                "USB\\VID_3&PID_4".to_owned()
            ])
        );
        assert_eq!(decode_string_list(&[0; 4]), None);
    }

    #[test]
    fn numbers_dates_and_guids_decode_from_little_endian_bytes() {
        assert_eq!(decode_u32(&[4, 0, 0, 0]), Some(4));
        assert_eq!(decode_u32(&[4, 0, 0]), None);
        assert_eq!(
            decode_date(&116444736000000000u64.to_le_bytes()).as_deref(),
            Some("1970-01-01")
        );
        assert_eq!(decode_filetime(&[0; 8]), None);
        assert_eq!(decode_date(&[255; 8]), None);
        assert_eq!(decode_date(&[1; 7]), None);
        let mut guid = [0u8; 16];
        guid[..4].copy_from_slice(&0x8c7ed206u32.to_le_bytes());
        guid[4..6].copy_from_slice(&0x3f8au16.to_le_bytes());
        guid[6..8].copy_from_slice(&0x4827u16.to_le_bytes());
        guid[8..].copy_from_slice(&[0xb3, 0xab, 0xae, 0x9e, 0x1f, 0xae, 0xfc, 0x6c]);
        assert_eq!(
            decode_guid(&guid).as_deref(),
            Some("8c7ed206-3f8a-4827-b3ab-ae9e1faefc6c")
        );
        assert_eq!(decode_guid(&[0; 15]), None);
    }
}
