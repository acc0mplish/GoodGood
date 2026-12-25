//! Registry values under a root the caller names: HKLM, or a scratch key in the
//! tests.

use windows::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS, WIN32_ERROR};
use windows::Win32::System::Registry::{
    HKEY, KEY_SET_VALUE, REG_DWORD, REG_OPEN_CREATE_OPTIONS, REG_OPTION_NON_VOLATILE,
    REG_OPTION_VOLATILE, REG_SZ, REG_VALUE_TYPE, RegCloseKey, RegCreateKeyExW, RegDeleteValueW,
    RegOpenKeyExW, RegSetValueExW,
};
use windows::core::PCWSTR;

use super::super::{Error, Kind, Setting};
use super::ERROR_INVALID_PARAMETER;
use crate::audit::registry::{self, Read};
use crate::util::wide;

const ERROR_NOT_SUPPORTED: u32 = 50;
const OPERATION_READ: &str = "registry.read";
const OPERATION_WRITE: &str = "registry.write";

/// A value of another type than the target's is an error: writing it back
/// would change the type.
pub(super) fn read(root: HKEY, kind: Kind) -> Result<Setting, Error> {
    let setting = |read: Read<Setting>| match read {
        Read::Value(setting) => Ok(setting),
        Read::Missing => Ok(Setting::Missing),
        Read::Failed(code) => Err(Error::new(OPERATION_READ, code)),
    };
    fn to<T>(read: Read<T>, value: impl FnOnce(T) -> Setting) -> Read<Setting> {
        match read {
            Read::Value(found) => Read::Value(value(found)),
            Read::Missing => Read::Missing,
            Read::Failed(code) => Read::Failed(code),
        }
    }
    setting(match kind {
        Kind::Dword { path, name } => to(registry::dword_in(root, path, name), Setting::Number),
        Kind::Text { path, name } => to(registry::sz_in(root, path, name), Setting::Text),
        Kind::Secret { path, name } => {
            to(registry::present_in(root, path, name), |()| Setting::Secret)
        }
        _ => Read::Failed(ERROR_INVALID_PARAMETER),
    })
}

struct Key(HKEY);

impl Drop for Key {
    fn drop(&mut self) {
        unsafe {
            let _ = RegCloseKey(self.0);
        }
    }
}

fn succeeded(code: WIN32_ERROR) -> Result<(), Error> {
    if code == ERROR_SUCCESS {
        Ok(())
    } else {
        Err(Error::new(OPERATION_WRITE, code.0))
    }
}

fn set(root: HKEY, path: &str, name: &str, kind: REG_VALUE_TYPE, data: &[u8]) -> Result<(), Error> {
    set_as(REG_OPTION_NON_VOLATILE, root, path, name, kind, data)
}

/// Leaves a mark that Windows itself drops when it restarts.
pub(super) fn mark(root: HKEY, path: &str, name: &str) -> Result<(), Error> {
    let one = 1u32.to_le_bytes();
    set_as(REG_OPTION_VOLATILE, root, path, name, REG_DWORD, &one)
}

fn set_as(
    lasting: REG_OPEN_CREATE_OPTIONS,
    root: HKEY,
    path: &str,
    name: &str,
    kind: REG_VALUE_TYPE,
    data: &[u8],
) -> Result<(), Error> {
    let path = wide(path);
    let mut key = HKEY::default();
    // A policy key may not be there yet.
    succeeded(unsafe {
        RegCreateKeyExW(
            root,
            PCWSTR(path.as_ptr()),
            None,
            PCWSTR::null(),
            lasting,
            KEY_SET_VALUE,
            None,
            &mut key,
            None,
        )
    })?;
    let key = Key(key);
    let name = wide(name);
    succeeded(unsafe { RegSetValueExW(key.0, PCWSTR(name.as_ptr()), None, kind, Some(data)) })
}

/// Removing what is not there succeeds.
fn delete(root: HKEY, path: &str, name: &str) -> Result<(), Error> {
    let path = wide(path);
    let mut key = HKEY::default();
    let code = unsafe { RegOpenKeyExW(root, PCWSTR(path.as_ptr()), None, KEY_SET_VALUE, &mut key) };
    if code == ERROR_FILE_NOT_FOUND {
        return Ok(());
    }
    succeeded(code)?;
    let key = Key(key);
    let name = wide(name);
    match unsafe { RegDeleteValueW(key.0, PCWSTR(name.as_ptr())) } {
        ERROR_FILE_NOT_FOUND => Ok(()),
        code => succeeded(code),
    }
}

pub(super) fn write(root: HKEY, kind: Kind, setting: &Setting) -> Result<(), Error> {
    match (kind, setting) {
        (Kind::Dword { path, name }, Setting::Number(value)) => {
            set(root, path, name, REG_DWORD, &value.to_le_bytes())
        }
        (Kind::Text { path, name }, Setting::Text(text)) => {
            let data: Vec<u8> = wide(text).into_iter().flat_map(u16::to_le_bytes).collect();
            set(root, path, name, REG_SZ, &data)
        }
        (
            Kind::Dword { path, name } | Kind::Text { path, name } | Kind::Secret { path, name },
            Setting::Missing,
        ) => delete(root, path, name),
        // A secret was never read, so it cannot be written. One that is still
        // there already is what was asked for.
        (Kind::Secret { path, name }, Setting::Secret) => {
            match registry::present_in(root, path, name) {
                Read::Value(()) => Ok(()),
                Read::Missing => Err(Error::new(OPERATION_WRITE, ERROR_NOT_SUPPORTED)),
                Read::Failed(code) => Err(Error::new(OPERATION_WRITE, code)),
            }
        }
        _ => Err(Error::new(OPERATION_WRITE, ERROR_INVALID_PARAMETER)),
    }
}

#[cfg(test)]
mod tests {
    use windows::Win32::System::Registry::{HKEY_CURRENT_USER, RegDeleteKeyW, RegDeleteTreeW};

    use super::super::ERROR_INVALID_DATA;
    use super::*;

    /// A key of this test alone under HKCU, removed with everything in it.
    struct Scratch(&'static str);

    impl Scratch {
        fn new(name: &str) -> Self {
            let path = format!(r"Software\GoodGoodTest-{}\{name}", std::process::id());
            Self(path.leak())
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let path = wide(self.0);
            let parent = wide(&format!(r"Software\GoodGoodTest-{}", std::process::id()));
            unsafe {
                let _ = RegDeleteTreeW(HKEY_CURRENT_USER, PCWSTR(path.as_ptr()));
                let _ = RegDeleteKeyW(HKEY_CURRENT_USER, PCWSTR(path.as_ptr()));
                // Goes with the last test: it fails while another has a key.
                let _ = RegDeleteKeyW(HKEY_CURRENT_USER, PCWSTR(parent.as_ptr()));
            }
        }
    }

    const ROOT: HKEY = HKEY_CURRENT_USER;

    #[test]
    fn a_mark_is_seen_and_its_key_does_not_outlast_a_restart() {
        let key = Scratch::new("mark");
        let marked = |name| matches!(registry::present_in(ROOT, key.0, name), Read::Value(()));
        assert!(!marked("W-50"));
        assert_eq!(mark(ROOT, key.0, "W-50"), Ok(()));
        assert_eq!(mark(ROOT, key.0, "W-50"), Ok(()));
        assert!(marked("W-50") && !marked("W-54"));
        // Windows lets nothing lasting be made under a volatile key.
        let below = format!(r"{}\below", key.0);
        let error = set(ROOT, &below, "value", REG_DWORD, &[0; 4]).unwrap_err();
        assert_eq!(error.code, 1021); // ERROR_CHILD_MUST_BE_VOLATILE
    }

    #[test]
    fn a_value_and_its_absence_are_both_put_back() {
        let key = Scratch::new("dword");
        let dword = Kind::Dword {
            path: key.0,
            name: "value",
        };
        // Neither the key nor the value is there.
        assert_eq!(read(ROOT, dword), Ok(Setting::Missing));
        assert_eq!(write(ROOT, dword, &Setting::Missing), Ok(()));
        for value in [0, u32::MAX] {
            assert_eq!(write(ROOT, dword, &Setting::Number(value)), Ok(()));
            assert_eq!(read(ROOT, dword), Ok(Setting::Number(value)));
        }
        assert_eq!(write(ROOT, dword, &Setting::Missing), Ok(()));
        assert_eq!(read(ROOT, dword), Ok(Setting::Missing));
        assert_eq!(write(ROOT, dword, &Setting::Missing), Ok(()));
    }

    #[test]
    fn text_comes_back_as_it_was_written() {
        let key = Scratch::new("text");
        let text = Kind::Text {
            path: key.0,
            name: "value",
        };
        for value in ["", "pool.example,0x9", "경고\r\n둘째 줄"] {
            let value = Setting::Text(value.into());
            assert_eq!(write(ROOT, text, &value), Ok(()));
            assert_eq!(read(ROOT, text), Ok(value));
        }
        assert_eq!(write(ROOT, text, &Setting::Missing), Ok(()));
        assert_eq!(read(ROOT, text), Ok(Setting::Missing));
    }

    #[test]
    fn a_value_of_another_type_is_not_taken() {
        let key = Scratch::new("types");
        let dword = Kind::Dword {
            path: key.0,
            name: "value",
        };
        let text = Kind::Text {
            path: key.0,
            name: "value",
        };
        let invalid = Err(Error::new(OPERATION_READ, ERROR_INVALID_DATA));
        // A number kept as text, which the check reads, would come back as a
        // DWORD.
        write(ROOT, text, &Setting::Text("1".into())).unwrap();
        assert_eq!(read(ROOT, dword), invalid);
        write(ROOT, dword, &Setting::Number(1)).unwrap();
        assert_eq!(read(ROOT, text), invalid);
        // Text a rewrite would cut short.
        set(
            ROOT,
            key.0,
            "value",
            REG_SZ,
            &[b'a', 0, 0, 0, b'b', 0, 0, 0],
        )
        .unwrap();
        assert_eq!(read(ROOT, text), invalid);
        set(ROOT, key.0, "value", REG_SZ, &[b'a', 0, 0]).unwrap();
        assert_eq!(read(ROOT, text), invalid);
        // Without its terminator it is still whole.
        set(ROOT, key.0, "value", REG_SZ, &[b'a', 0]).unwrap();
        assert_eq!(read(ROOT, text), Ok(Setting::Text("a".into())));
    }

    #[test]
    fn a_secret_is_only_seen_and_removed() {
        let key = Scratch::new("secret");
        let secret = Kind::Secret {
            path: key.0,
            name: "value",
        };
        let as_text = Kind::Text {
            path: key.0,
            name: "value",
        };
        assert_eq!(read(ROOT, secret), Ok(Setting::Missing));
        write(ROOT, as_text, &Setting::Text("not a real one".into())).unwrap();
        assert_eq!(read(ROOT, secret), Ok(Setting::Secret));
        assert_eq!(write(ROOT, secret, &Setting::Secret), Ok(()));
        assert_eq!(write(ROOT, secret, &Setting::Missing), Ok(()));
        assert_eq!(read(ROOT, secret), Ok(Setting::Missing));
        // Once removed it cannot be made again.
        assert!(write(ROOT, secret, &Setting::Secret).is_err());
        assert_eq!(read(ROOT, secret), Ok(Setting::Missing));
    }
}
