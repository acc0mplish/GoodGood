//! Explains the numeric codes found in events, in Windows' own words.

use crate::util::from_wide;
use windows::Win32::System::Diagnostics::Debug::{
    FORMAT_MESSAGE_FROM_HMODULE, FORMAT_MESSAGE_FROM_SYSTEM, FORMAT_MESSAGE_IGNORE_INSERTS,
    FormatMessageW,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::core::{PWSTR, w};

/// The family a numeric code belongs to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Win32,
    Hresult,
    NtStatus,
}

/// Reads a decimal, signed decimal or `0x` hexadecimal code.
pub fn parse(text: &str) -> Option<u32> {
    let text = text.trim();
    if let Some(hex) = text.strip_prefix("0x").or_else(|| text.strip_prefix("0X")) {
        if hex.is_empty() || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        return u32::from_str_radix(hex, 16).ok();
    }
    if let Some(digits) = text.strip_prefix('-') {
        if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        return text.parse::<i32>().ok().map(|value| value as u32);
    }
    if text.is_empty() || !text.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    text.parse::<u32>().ok()
}

/// Asks Windows for the code's own message text, or `None` when it has none.
pub fn describe(kind: Kind, code: u32) -> Option<String> {
    let (flags, source): (_, Option<*const core::ffi::c_void>) = match kind {
        Kind::NtStatus => {
            // The loader hands back a borrowed handle to an already loaded module,
            // so nothing is freed later and the literal is NUL-terminated.
            let module = unsafe { GetModuleHandleW(w!("ntdll.dll")) }.ok()?;
            (
                FORMAT_MESSAGE_FROM_HMODULE | FORMAT_MESSAGE_IGNORE_INSERTS,
                Some(module.0 as *const core::ffi::c_void),
            )
        }
        Kind::Win32 | Kind::Hresult => (
            FORMAT_MESSAGE_FROM_SYSTEM | FORMAT_MESSAGE_IGNORE_INSERTS,
            None,
        ),
    };
    let mut buffer = [0u16; 2048];
    // The buffer is writable and its capacity is passed in, the source is null or
    // the loaded module above, and ignored inserts mean no arguments are read.
    let written = unsafe {
        FormatMessageW(
            flags,
            source,
            code,
            0,
            PWSTR(buffer.as_mut_ptr()),
            buffer.len() as u32,
            None,
        )
    };
    if written == 0 {
        return None;
    }
    let len = (written as usize).min(buffer.len());
    let text = from_wide(&buffer[..len]);
    let words: Vec<&str> = text.split_whitespace().collect();
    if words.is_empty() {
        return None;
    }
    Some(words.join(" "))
}

#[cfg(test)]
mod tests {
    use super::{Kind, describe, parse};

    #[test]
    fn parse_reads_decimal_hex_and_signed_values() {
        assert_eq!(parse(" 42 "), Some(42));
        assert_eq!(parse("0x10"), Some(16));
        assert_eq!(parse("0X1f"), Some(31));
        assert_eq!(parse("0xFFFFFFFF"), Some(u32::MAX));
        assert_eq!(parse("4294967295"), Some(u32::MAX));
        assert_eq!(parse("-1"), Some(u32::MAX));
        assert_eq!(parse("-2147483648"), Some(0x8000_0000));
        assert_eq!(parse("-2147024891"), Some(0x8007_0005));
    }

    #[test]
    fn parse_rejects_overflow_unknown_forms_and_blanks() {
        assert_eq!(parse("4294967296"), None);
        assert_eq!(parse("0x100000000"), None);
        assert_eq!(parse("-2147483649"), None);
        assert_eq!(parse(""), None);
        assert_eq!(parse("   "), None);
        assert_eq!(parse("0x"), None);
        assert_eq!(parse("c0000005"), None);
        assert_eq!(parse("+5"), None);
    }

    #[test]
    fn describe_has_messages_for_win32_hresult_and_ntstatus() {
        let win32 = describe(Kind::Win32, 5).expect("win32 message");
        assert!(!win32.is_empty());
        assert!(!win32.contains(['\r', '\n']));
        let hresult = describe(Kind::Hresult, 0x8007_0005).expect("hresult message");
        assert!(!hresult.is_empty());
        assert!(!hresult.contains(['\r', '\n']));
        if let Some(text) = describe(Kind::Hresult, 0x8024_0022) {
            assert!(!text.is_empty());
        }
    }

    #[test]
    fn describe_reads_ntstatus_from_ntdll() {
        for code in [0xC000_006A, 0xC000_0005] {
            let text = describe(Kind::NtStatus, code)
                .unwrap_or_else(|| panic!("ntstatus {code:#x} has a message"));
            assert!(!text.is_empty());
            assert!(!text.contains(['\r', '\n']));
        }
        assert_eq!(describe(Kind::Win32, 0xC000_006A), None);
    }

    #[test]
    fn ntstatus_does_not_fall_back_to_win32_messages() {
        assert!(describe(Kind::Win32, 1326).is_some());
        assert_eq!(describe(Kind::NtStatus, 1326), None);
    }
}
