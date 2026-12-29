//! The environment block of one process, read from its PEB. This is the one
//! inspection tab that reads the target's memory (`PROCESS_VM_READ`), so it is
//! opened only when that tab is asked for.

use std::ffi::c_void;

use windows::Wdk::System::Threading::{
    NtQueryInformationProcess, ProcessBasicInformation, ProcessWow64Information,
};
use windows::Win32::Foundation::HANDLE;
use windows::Win32::System::Diagnostics::Debug::ReadProcessMemory;
use windows::Win32::System::Threading::{
    IsWow64Process, PROCESS_QUERY_INFORMATION, PROCESS_VM_READ,
};

use super::model::{EnvRow, Truncated, limit_rows, parse_environment_block};
use super::{Access, MAX_ENV_VARS, open_with};

/// The most of an environment block that is copied out of the target.
const MAX_ENV_BYTES: usize = 1024 * 1024;
const CHUNK_BYTES: usize = 16 * 1024;

#[repr(C)]
struct ProcessBasicInformationRaw {
    exit_status: i32,
    peb_base_address: usize,
    affinity_mask: usize,
    base_priority: i32,
    unique_process_id: usize,
    parent_process_id: usize,
}

pub(super) struct EnvRead {
    pub rows: Vec<EnvRow>,
    pub truncated: Option<Truncated>,
    pub partial: bool,
}

pub(super) fn read(pid: u32, create_time: i64) -> Result<EnvRead, Access> {
    let process = open_with(
        pid,
        create_time,
        PROCESS_QUERY_INFORMATION | PROCESS_VM_READ,
    )?;
    let handle = process.0;
    let mut wow64 = windows::core::BOOL::default();
    let is_wow64 = unsafe { IsWow64Process(handle, &mut wow64) }.is_ok() && wow64.as_bool();
    let (peb, parameters_offset, environment_offset, pointer_bytes) = if is_wow64 {
        // PEB32.ProcessParameters and PROCESS_PARAMETERS32.Environment.
        (query_wow64_peb(handle)?, 0x10u64, 0x48u64, 4usize)
    } else {
        let mut info = ProcessBasicInformationRaw {
            exit_status: 0,
            peb_base_address: 0,
            affinity_mask: 0,
            base_priority: 0,
            unique_process_id: 0,
            parent_process_id: 0,
        };
        let mut returned = 0u32;
        let status = unsafe {
            NtQueryInformationProcess(
                handle,
                ProcessBasicInformation,
                (&mut info as *mut ProcessBasicInformationRaw).cast(),
                std::mem::size_of::<ProcessBasicInformationRaw>() as u32,
                &mut returned,
            )
        };
        if status.0 < 0 || info.peb_base_address == 0 {
            return Err(Access::Denied);
        }
        // PEB.ProcessParameters and PROCESS_PARAMETERS.Environment.
        (info.peb_base_address as u64, 0x20u64, 0x80u64, 8usize)
    };
    let parameters =
        read_pointer(handle, peb + parameters_offset, pointer_bytes).ok_or(Access::Denied)?;
    let environment = read_pointer(handle, parameters + environment_offset, pointer_bytes)
        .ok_or(Access::Denied)?;
    if environment == 0 {
        return Ok(EnvRead {
            rows: Vec::new(),
            truncated: None,
            partial: false,
        });
    }
    let (rows, terminated, stopped) = read_block(handle, environment);
    if rows.is_empty() && !terminated && stopped {
        return Err(Access::Denied);
    }
    let (rows, truncated) = limit_rows(rows, MAX_ENV_VARS);
    Ok(EnvRead {
        rows,
        truncated,
        partial: !terminated || stopped,
    })
}

fn query_wow64_peb(handle: HANDLE) -> Result<u64, Access> {
    let mut value = 0u64;
    let mut returned = 0u32;
    let status = unsafe {
        NtQueryInformationProcess(
            handle,
            ProcessWow64Information,
            (&mut value as *mut u64).cast(),
            8,
            &mut returned,
        )
    };
    if status.0 < 0 || value == 0 {
        Err(Access::Denied)
    } else {
        Ok(value)
    }
}

fn read_pointer(handle: HANDLE, address: u64, bytes: usize) -> Option<u64> {
    let mut buffer = [0u8; 8];
    read_memory(handle, address, &mut buffer[..bytes]).then(|| {
        if bytes == 4 {
            u64::from(u32::from_le_bytes([
                buffer[0], buffer[1], buffer[2], buffer[3],
            ]))
        } else {
            u64::from_le_bytes(buffer)
        }
    })
}

fn read_memory(handle: HANDLE, address: u64, buffer: &mut [u8]) -> bool {
    let mut read = 0usize;
    unsafe {
        ReadProcessMemory(
            handle,
            address as usize as *const c_void,
            buffer.as_mut_ptr().cast(),
            buffer.len(),
            Some(&mut read),
        )
    }
    .is_ok()
        && read == buffer.len()
}

/// Reads the environment block in chunks until its terminating empty entry,
/// the cap or an unreadable page. Returns the rows, whether the terminator was
/// seen, and whether a read failed before the end.
fn read_block(handle: HANDLE, address: u64) -> (Vec<EnvRow>, bool, bool) {
    let mut bytes = Vec::with_capacity(CHUNK_BYTES);
    let mut stopped = false;
    while bytes.len() < MAX_ENV_BYTES {
        let remaining = (MAX_ENV_BYTES - bytes.len()).min(CHUNK_BYTES);
        let mut chunk = vec![0u8; remaining];
        if !read_memory(handle, address + bytes.len() as u64, &mut chunk) {
            stopped = true;
            break;
        }
        bytes.extend_from_slice(&chunk);
        if has_terminator(&bytes) {
            break;
        }
    }
    let (rows, terminated) = parse_environment_block(&bytes);
    (rows, terminated, stopped)
}

/// Whether `bytes` holds the empty entry that ends an environment block.
fn has_terminator(bytes: &[u8]) -> bool {
    let mut at = 0usize;
    let mut entry_start = 0usize;
    while at + 2 <= bytes.len() {
        let unit = u16::from_le_bytes([bytes[at], bytes[at + 1]]);
        if unit == 0 {
            if at == entry_start {
                return true;
            }
            entry_start = at + 2;
        }
        at += 2;
    }
    false
}

#[cfg(test)]
mod tests {
    use super::has_terminator;

    #[test]
    fn a_terminator_is_an_empty_entry_only_at_an_entry_boundary() {
        // "A=1\0\0"
        let block: Vec<u8> = "A=1\0\0"
            .encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect();
        assert!(has_terminator(&block));
        let partial: Vec<u8> = "A=1\0".encode_utf16().flat_map(u16::to_le_bytes).collect();
        assert!(!has_terminator(&partial));
        // A zero inside a UTF-16 code unit is not an entry boundary.
        assert!(!has_terminator(&[0, 1, 0, 0]));
    }
}
