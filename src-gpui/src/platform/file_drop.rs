//! Windows' file-message transport remains available across integrity levels.
use crate::native_runtime::Host;
use windows::Win32::{
    Foundation::{HGLOBAL, HWND, LPARAM, LRESULT, WPARAM},
    System::{
        Memory::{GlobalLock, GlobalSize, GlobalUnlock},
        Ole::RevokeDragDrop,
    },
    UI::{
        Shell::{
            DefSubclassProc, DragAcceptFiles, DragFinish, DragQueryFileW, HDROP,
            RemoveWindowSubclass, SetWindowSubclass,
        },
        WindowsAndMessaging::{
            ChangeWindowMessageFilterEx, MSGFLT_ALLOW, WM_COPYDATA, WM_DROPFILES, WM_NCDESTROY,
        },
    },
};

const SUBCLASS: usize = 0x4152_4746;
// Used by the shell to marshal the drop's global-memory block.
const WM_COPYGLOBALDATA: u32 = 0x0049;
const MAX_FILES: u32 = 128;
const MAX_PATH_UNITS: usize = 32767;
const MAX_TOTAL_UNITS: usize = 65536;
// DROPFILES header: pFiles offset, point, non-client flag and wide flag.
const DROPFILES_HEADER: usize = 20;
const MAX_DROP_BYTES: usize = DROPFILES_HEADER + MAX_FILES as usize * (MAX_PATH_UNITS + 1) * 2 + 2;

#[derive(Debug, PartialEq, Eq)]
enum Rejected {
    Header,
    Count,
    Length,
    Read,
    Encoding,
}

/// Checks that the locked block is a complete, wide-character DROPFILES block:
/// the header offset stays inside the block, the flag says UTF-16, and the
/// list is a sequence of NUL-terminated names ending in a second NUL.
fn valid_drop_data(bytes: &[u8]) -> bool {
    if bytes.len() < DROPFILES_HEADER || !bytes.len().is_multiple_of(2) {
        return false;
    }
    let offset = u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]) as usize;
    if offset < DROPFILES_HEADER || offset >= bytes.len() || !offset.is_multiple_of(2) {
        return false;
    }
    let wide = i32::from_le_bytes([bytes[16], bytes[17], bytes[18], bytes[19]]);
    if wide == 0 {
        return false;
    }
    let mut index = offset;
    let mut named = false;
    loop {
        let start = index;
        while index + 2 <= bytes.len() {
            let unit = u16::from_le_bytes([bytes[index], bytes[index + 1]]);
            if unit == 0 {
                break;
            }
            index += 2;
        }
        if index + 2 > bytes.len() {
            return false;
        }
        if index == start {
            // The terminating NUL; only zero padding may follow.
            if !named {
                return false;
            }
            let mut rest = index;
            while rest + 2 <= bytes.len() {
                if bytes[rest] != 0 || bytes[rest + 1] != 0 {
                    return false;
                }
                rest += 2;
            }
            return true;
        }
        named = true;
        index += 2;
    }
}

fn validate(drop: HDROP) -> Result<(), Rejected> {
    let global = HGLOBAL(drop.0);
    if global.0.is_null() {
        return Err(Rejected::Header);
    }
    let size = unsafe { GlobalSize(global) };
    if !(DROPFILES_HEADER..=MAX_DROP_BYTES).contains(&size) {
        return Err(Rejected::Header);
    }
    let pointer = unsafe { GlobalLock(global) };
    if pointer.is_null() {
        return Err(Rejected::Header);
    }
    let bytes = unsafe { std::slice::from_raw_parts(pointer.cast::<u8>(), size) };
    let valid = valid_drop_data(bytes);
    let _ = unsafe { GlobalUnlock(global) };
    if valid { Ok(()) } else { Err(Rejected::Header) }
}

fn paths(drop: HDROP) -> Result<Vec<String>, Rejected> {
    let count = unsafe { DragQueryFileW(drop, u32::MAX, None) };
    if count > MAX_FILES {
        return Err(Rejected::Count);
    }
    let mut result = Vec::with_capacity(count as usize);
    let mut total = 0;
    for index in 0..count {
        let length = unsafe { DragQueryFileW(drop, index, None) } as usize;
        total += length;
        if length == 0 || length > MAX_PATH_UNITS || total > MAX_TOTAL_UNITS {
            return Err(Rejected::Length);
        }
        let mut name = vec![0; length + 1];
        if unsafe { DragQueryFileW(drop, index, Some(&mut name)) } as usize != length {
            return Err(Rejected::Read);
        }
        result.push(String::from_utf16(&name[..length]).map_err(|_| Rejected::Encoding)?);
    }
    Ok(result)
}

pub(super) fn install(host: &Host, hwnd: HWND) {
    let data = Box::into_raw(Box::new(host.clone()));
    if !unsafe { SetWindowSubclass(hwnd, Some(window_proc), SUBCLASS, data as usize) }.as_bool() {
        unsafe {
            drop(Box::from_raw(data));
        }
        goodgood_core::diagnostics::windows_failure(
            "file drop subclass",
            &windows::core::Error::from_thread(),
        );
        return;
    }
    unsafe {
        DragAcceptFiles(hwnd, true);
    }
    let mut allowed = true;
    for message in [WM_DROPFILES, WM_COPYGLOBALDATA, WM_COPYDATA] {
        if let Err(error) =
            unsafe { ChangeWindowMessageFilterEx(hwnd, message, MSGFLT_ALLOW, None) }
        {
            allowed = false;
            goodgood_core::diagnostics::windows_failure("file drop message filter", &error);
        }
    }
    if allowed && goodgood_core::privilege::is_elevated() {
        // An inaccessible OLE target prevents the shell's file-message
        // fallback. Elevated windows use the registered native transport.
        if let Err(error) = unsafe { RevokeDragDrop(hwnd) } {
            goodgood_core::diagnostics::windows_failure(
                "administrator file drop transport",
                &error,
            );
        }
    }
}

unsafe extern "system" fn window_proc(
    hwnd: HWND,
    message: u32,
    wp: WPARAM,
    lp: LPARAM,
    id: usize,
    data: usize,
) -> LRESULT {
    if message == WM_DROPFILES {
        let handle = HDROP(wp.0 as _);
        let result = match validate(handle) {
            Ok(()) => {
                let result = paths(handle);
                unsafe {
                    DragFinish(handle);
                }
                result
            }
            Err(reason) => Err(reason),
        };
        match result {
            Ok(paths) if !paths.is_empty() => {
                let host = unsafe { &*(data as *const Host) };
                let _ = host.emit("goodgood-files-dropped", paths);
            }
            Err(reason) => {
                goodgood_core::diagnostics::warn("file drop rejected", format!("reason={reason:?}"))
            }
            _ => {}
        }
        return LRESULT(0);
    }
    if message == WM_NCDESTROY {
        unsafe {
            let _ = RemoveWindowSubclass(hwnd, Some(window_proc), id);
            let result = DefSubclassProc(hwnd, message, wp, lp);
            drop(Box::from_raw(data as *mut Host));
            return result;
        }
    }
    unsafe { DefSubclassProc(hwnd, message, wp, lp) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::{
        Foundation::{GlobalFree, HGLOBAL},
        System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock},
    };

    struct DropData(HGLOBAL);
    impl DropData {
        fn new(names: &[String]) -> Self {
            let mut bytes = Vec::new();
            // DROPFILES: data offset, point, non-client flag, UTF-16 flag.
            for value in [20u32, 0, 0, 0, 1] {
                bytes.extend(value.to_le_bytes());
            }
            for name in names {
                for unit in name.encode_utf16().chain(Some(0)) {
                    bytes.extend(unit.to_le_bytes());
                }
            }
            bytes.extend(0u16.to_le_bytes());
            unsafe {
                let memory = GlobalAlloc(GMEM_MOVEABLE, bytes.len()).unwrap();
                let pointer = GlobalLock(memory);
                assert!(!pointer.is_null());
                std::ptr::copy_nonoverlapping(bytes.as_ptr(), pointer.cast(), bytes.len());
                let _ = GlobalUnlock(memory);
                Self(memory)
            }
        }
        fn read(&self) -> Result<Vec<String>, Rejected> {
            validate(HDROP(self.0.0))?;
            paths(HDROP(self.0.0))
        }
    }
    impl Drop for DropData {
        fn drop(&mut self) {
            unsafe {
                let _ = GlobalFree(Some(self.0));
            }
        }
    }

    fn header(offset: u32, wide: u32) -> Vec<u8> {
        let mut bytes = Vec::new();
        for value in [offset, 0, 0, 0, wide] {
            bytes.extend(value.to_le_bytes());
        }
        bytes
    }

    #[test]
    fn native_file_message_preserves_unicode_files_and_directories() {
        let expected = vec![
            r"C:\자료\example.txt".into(),
            r"C:\folder with spaces".into(),
        ];
        assert_eq!(DropData::new(&expected).read().unwrap(), expected);
    }
    #[test]
    fn native_file_message_rejects_excessive_payloads() {
        assert_eq!(
            DropData::new(&vec!["C:\\a".into(); 129]).read(),
            Err(Rejected::Count)
        );
        assert_eq!(
            DropData::new(&["a".repeat(32768)]).read(),
            Err(Rejected::Length)
        );
        assert_eq!(
            DropData::new(&vec!["a".repeat(24000); 3]).read(),
            Err(Rejected::Length)
        );
    }
    #[test]
    fn native_file_message_validates_the_dropfiles_header_and_list() {
        let mut good = header(20, 1);
        for unit in "C:\\a"
            .encode_utf16()
            .chain(std::iter::once(0).chain(std::iter::once(0)))
        {
            good.extend(unit.to_le_bytes());
        }
        assert!(valid_drop_data(&good));

        assert!(!valid_drop_data(&good[..19]));
        let mut short = good.clone();
        short[..4].copy_from_slice(&12u32.to_le_bytes());
        assert!(!valid_drop_data(&short));
        let mut past = good.clone();
        past[..4].copy_from_slice(&(good.len() as u32).to_le_bytes());
        assert!(!valid_drop_data(&past));
        let mut odd = good.clone();
        odd[..4].copy_from_slice(&21u32.to_le_bytes());
        assert!(!valid_drop_data(&odd));
        let mut ansi = good.clone();
        ansi[16..20].copy_from_slice(&0u32.to_le_bytes());
        assert!(!valid_drop_data(&ansi));
        let mut unterminated = good.clone();
        unterminated.truncate(unterminated.len() - 2);
        assert!(!valid_drop_data(&unterminated));
        let mut empty = header(20, 1);
        empty.extend(0u16.to_le_bytes());
        assert!(!valid_drop_data(&empty));
        // A double NUL where a name should be has no list entries and no final name.
        let mut empty_list = header(20, 1);
        empty_list.extend(0u16.to_le_bytes());
        empty_list.extend(0u16.to_le_bytes());
        assert!(!valid_drop_data(&empty_list));
        let mut odd_length = good.clone();
        odd_length.push(0);
        assert!(!valid_drop_data(&odd_length));
    }
    #[test]
    fn native_file_message_ignores_invalid_handles_and_dangling_headers() {
        assert_eq!(validate(HDROP(std::ptr::null_mut())), Err(Rejected::Header));
        let dangling = DropData::new(&[r"C:\a".into(), r"C:\b".into()]);
        let handle = HDROP(dangling.0.0);
        drop(dangling);
        assert_eq!(validate(handle), Err(Rejected::Header));
    }
}
