//! HKLM reads that keep "not there" apart from "could not read".

use windows::Win32::Foundation::{
    ERROR_FILE_NOT_FOUND, ERROR_NO_MORE_ITEMS, ERROR_PATH_NOT_FOUND, ERROR_SUCCESS, WIN32_ERROR,
};
use windows::Win32::System::Registry::{
    HKEY, HKEY_LOCAL_MACHINE, KEY_READ, REG_DWORD, REG_EXPAND_SZ, REG_MULTI_SZ, REG_SZ,
    REG_VALUE_TYPE, RegCloseKey, RegEnumKeyExW, RegOpenKeyExW, RegQueryValueExW,
};
use windows::core::{PCWSTR, PWSTR};

use crate::util::{from_wide, wide};

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Read<T> {
    Value(T),
    Missing,
    /// Win32 error code; 13 (invalid data) for an unexpected type.
    Failed(u32),
}

impl<T> Read<T> {
    /// The value, or what Windows does when it is not there. `Err` when the
    /// read failed.
    pub fn or_default(self, default: T) -> Result<T, u32> {
        match self {
            Self::Value(value) => Ok(value),
            Self::Missing => Ok(default),
            Self::Failed(code) => Err(code),
        }
    }
}

const INVALID_DATA: u32 = 13;

struct Key(HKEY);

impl Drop for Key {
    fn drop(&mut self) {
        unsafe {
            let _ = RegCloseKey(self.0);
        }
    }
}

fn failure<T>(code: WIN32_ERROR) -> Read<T> {
    if code == ERROR_FILE_NOT_FOUND || code == ERROR_PATH_NOT_FOUND {
        Read::Missing
    } else {
        Read::Failed(code.0)
    }
}

fn open(root: HKEY, path: &str) -> Read<Key> {
    let path = wide(path);
    let mut key = HKEY::default();
    let code = unsafe { RegOpenKeyExW(root, PCWSTR(path.as_ptr()), None, KEY_READ, &mut key) };
    if code == ERROR_SUCCESS {
        Read::Value(Key(key))
    } else {
        failure(code)
    }
}

#[cfg(test)]
thread_local!(static DATA_READS: std::cell::Cell<u32> = const { std::cell::Cell::new(0) });

fn raw(root: HKEY, path: &str, name: &str) -> Read<(REG_VALUE_TYPE, Vec<u8>)> {
    let key = match open(root, path) {
        Read::Value(key) => key,
        Read::Missing => return Read::Missing,
        Read::Failed(code) => return Read::Failed(code),
    };
    let name = wide(name);
    let name = PCWSTR(name.as_ptr());
    let mut kind = REG_VALUE_TYPE::default();
    let mut size = 0u32;
    // The value may grow between the two calls.
    for _ in 0..4 {
        let code =
            unsafe { RegQueryValueExW(key.0, name, None, Some(&mut kind), None, Some(&mut size)) };
        if code != ERROR_SUCCESS {
            return failure(code);
        }
        let mut data = vec![0u8; size as usize];
        #[cfg(test)]
        DATA_READS.with(|reads| reads.set(reads.get() + 1));
        let code = unsafe {
            RegQueryValueExW(
                key.0,
                name,
                None,
                Some(&mut kind),
                Some(data.as_mut_ptr()),
                Some(&mut size),
            )
        };
        if code == ERROR_SUCCESS {
            data.truncate(size as usize);
            return Read::Value((kind, data));
        }
        if code != windows::Win32::Foundation::ERROR_MORE_DATA {
            return failure(code);
        }
    }
    Read::Failed(windows::Win32::Foundation::ERROR_MORE_DATA.0)
}

fn units(data: &[u8]) -> Vec<u16> {
    data.as_chunks::<2>()
        .0
        .iter()
        .map(|pair| u16::from_le_bytes(*pair))
        .collect()
}

/// A number stored as REG_DWORD or, as some settings are, as decimal text.
pub(super) fn number_in(root: HKEY, path: &str, name: &str) -> Read<u32> {
    match raw(root, path, name) {
        Read::Value((REG_DWORD, data)) => match data[..].try_into() {
            Ok(bytes) => Read::Value(u32::from_le_bytes(bytes)),
            Err(_) => Read::Failed(INVALID_DATA),
        },
        Read::Value((REG_SZ, data)) => from_wide(&units(&data))
            .trim()
            .parse()
            .map_or(Read::Failed(INVALID_DATA), Read::Value),
        Read::Value(_) => Read::Failed(INVALID_DATA),
        Read::Missing => Read::Missing,
        Read::Failed(code) => Read::Failed(code),
    }
}

pub(super) fn number(path: &str, name: &str) -> Read<u32> {
    number_in(HKEY_LOCAL_MACHINE, path, name)
}

/// REG_SZ or REG_EXPAND_SZ, not expanded.
pub(super) fn text_in(root: HKEY, path: &str, name: &str) -> Read<String> {
    match raw(root, path, name) {
        Read::Value((REG_SZ | REG_EXPAND_SZ, data)) => Read::Value(from_wide(&units(&data))),
        Read::Value(_) => Read::Failed(INVALID_DATA),
        Read::Missing => Read::Missing,
        Read::Failed(code) => Read::Failed(code),
    }
}

pub(super) fn text(path: &str, name: &str) -> Read<String> {
    text_in(HKEY_LOCAL_MACHINE, path, name)
}

/// The non-empty strings of a REG_MULTI_SZ (or a single REG_SZ).
pub(super) fn list(path: &str, name: &str) -> Read<Vec<String>> {
    match raw(HKEY_LOCAL_MACHINE, path, name) {
        Read::Value((REG_MULTI_SZ | REG_SZ, data)) => Read::Value(
            units(&data)
                .split(|unit| *unit == 0)
                .filter(|part| !part.is_empty())
                .map(String::from_utf16_lossy)
                .collect(),
        ),
        Read::Value(_) => Read::Failed(INVALID_DATA),
        Read::Missing => Read::Missing,
        Read::Failed(code) => Read::Failed(code),
    }
}

/// A REG_DWORD and nothing else, for a value that is to be written back as the
/// type it has now.
#[cfg(any(test, feature = "remediation"))]
pub(super) fn dword_in(root: HKEY, path: &str, name: &str) -> Read<u32> {
    match raw(root, path, name) {
        Read::Value((REG_DWORD, data)) => match data[..].try_into() {
            Ok(bytes) => Read::Value(u32::from_le_bytes(bytes)),
            Err(_) => Read::Failed(INVALID_DATA),
        },
        Read::Value(_) => Read::Failed(INVALID_DATA),
        Read::Missing => Read::Missing,
        Read::Failed(code) => Read::Failed(code),
    }
}

/// A REG_SZ that writing the returned string back reproduces: another type, an
/// embedded NUL or an unpaired surrogate is a failure.
#[cfg(any(test, feature = "remediation"))]
pub(super) fn sz_in(root: HKEY, path: &str, name: &str) -> Read<String> {
    match raw(root, path, name) {
        Read::Value((REG_SZ, data)) => {
            let mut units = units(&data);
            if units.last() == Some(&0) {
                units.pop();
            }
            match String::from_utf16(&units) {
                Ok(text) if data.len() % 2 == 0 && !units.contains(&0) => Read::Value(text),
                _ => Read::Failed(INVALID_DATA),
            }
        }
        Read::Value(_) => Read::Failed(INVALID_DATA),
        Read::Missing => Read::Missing,
        Read::Failed(code) => Read::Failed(code),
    }
}

/// Whether the value is there. What it holds, possibly a password, is never
/// read: the query gives no buffer for it.
pub(super) fn present(path: &str, name: &str) -> Read<()> {
    present_in(HKEY_LOCAL_MACHINE, path, name)
}

pub(super) fn present_in(root: HKEY, path: &str, name: &str) -> Read<()> {
    let key = match open(root, path) {
        Read::Value(key) => key,
        Read::Missing => return Read::Missing,
        Read::Failed(code) => return Read::Failed(code),
    };
    let name = wide(name);
    let code = unsafe { RegQueryValueExW(key.0, PCWSTR(name.as_ptr()), None, None, None, None) };
    if code == ERROR_SUCCESS {
        Read::Value(())
    } else {
        failure(code)
    }
}

pub(super) fn subkeys_in(root: HKEY, path: &str) -> Read<Vec<String>> {
    let key = match open(root, path) {
        Read::Value(key) => key,
        Read::Missing => return Read::Missing,
        Read::Failed(code) => return Read::Failed(code),
    };
    let mut names = Vec::new();
    for index in 0.. {
        // A key name has at most 255 characters.
        let mut name = [0u16; 256];
        let mut length = name.len() as u32;
        let code = unsafe {
            RegEnumKeyExW(
                key.0,
                index,
                Some(PWSTR(name.as_mut_ptr())),
                &mut length,
                None,
                None,
                None,
                None,
            )
        };
        if code == ERROR_NO_MORE_ITEMS {
            break;
        }
        if code != ERROR_SUCCESS {
            return Read::Failed(code.0);
        }
        names.push(String::from_utf16_lossy(&name[..length as usize]));
    }
    Read::Value(names)
}

pub(super) fn subkeys(path: &str) -> Read<Vec<String>> {
    subkeys_in(HKEY_LOCAL_MACHINE, path)
}

#[cfg(test)]
mod tests {
    use super::*;

    const VERSION: &str = r"SOFTWARE\Microsoft\Windows NT\CurrentVersion";

    #[test]
    fn presence_is_told_without_reading_the_data() {
        let reads = || DATA_READS.with(std::cell::Cell::get);
        let before = reads();
        assert_eq!(present(VERSION, "ProductName"), Read::Value(()));
        assert_eq!(present(VERSION, "GoodGoodNotThere"), Read::Missing);
        assert_eq!(present(r"SOFTWARE\GoodGoodNotThere", "x"), Read::Missing);
        assert_eq!(reads(), before);
        // The counter does see a read that takes the data.
        assert!(matches!(text(VERSION, "ProductName"), Read::Value(_)));
        assert_eq!(reads(), before + 1);
    }

    #[test]
    fn an_absent_value_is_missing_and_a_wrong_type_is_a_failure() {
        assert!(matches!(
            text(VERSION, "CurrentBuildNumber"),
            Read::Value(_)
        ));
        assert!(matches!(
            number(VERSION, "CurrentBuildNumber"),
            Read::Value(_)
        ));
        assert_eq!(number(VERSION, "GoodGoodNotThere"), Read::Missing);
        assert_eq!(number(r"SOFTWARE\GoodGoodNotThere", "x"), Read::Missing);
        assert_eq!(number(VERSION, "ProductName"), Read::Failed(INVALID_DATA));
    }
}
