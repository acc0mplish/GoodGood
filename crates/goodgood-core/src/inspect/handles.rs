//! The handles of one process: type, handle value, granted access and
//! attributes, from `NtQueryInformationProcess(ProcessHandleInformation)`.
//! The objects the handles point to are not opened, duplicated or named: the
//! name of a file or pipe object can block inside a driver, and a handle is
//! only ever read from the table, never touched in the owning process.

use std::collections::HashMap;

use windows::Wdk::Foundation::{NtQueryObject, OBJECT_INFORMATION_CLASS};
use windows::Wdk::System::Threading::{NtQueryInformationProcess, ProcessHandleInformation};
use windows::Win32::Foundation::HANDLE;

use super::model::{HandleRow, Truncated, TypeCount, limit_rows, summarize_types, type_name};
use super::{Access, MAX_HANDLE_ROWS};
use crate::nt::{
    STATUS_INFO_LENGTH_MISMATCH, STATUS_PROCESS_IS_TERMINATING, object_types,
    process_handle_entries,
};
use crate::util::AlignedBuf;

/// The largest handle table read (some 1.6 million handles).
const MAX_TABLE_BYTES: usize = 64 * 1024 * 1024;
const ACCESS_DENIED: i32 = 0xC000_0022_u32 as i32;
/// `ObjectTypesInformation`.
const OBJECT_TYPES: OBJECT_INFORMATION_CLASS = OBJECT_INFORMATION_CLASS(3);

pub(super) struct HandlesRead {
    pub total: u64,
    pub by_type: Vec<TypeCount>,
    pub rows: Vec<HandleRow>,
    pub truncated: Option<Truncated>,
    pub partial: bool,
}

pub(super) fn read(process: HANDLE) -> Result<HandlesRead, Access> {
    let mut buf = AlignedBuf::with_capacity(256 * 1024);
    loop {
        let mut returned = 0u32;
        let status = unsafe {
            NtQueryInformationProcess(
                process,
                ProcessHandleInformation,
                buf.as_mut_ptr(),
                buf.len() as u32,
                &mut returned,
            )
        };
        match status.0 {
            STATUS_INFO_LENGTH_MISMATCH => {
                // The class does not always report how much it needs: double.
                let wanted = (returned as usize).max(buf.len() * 2);
                if wanted > MAX_TABLE_BYTES {
                    return Ok(HandlesRead {
                        total: 0,
                        by_type: Vec::new(),
                        rows: Vec::new(),
                        truncated: None,
                        partial: true,
                    });
                }
                buf.grow_to(wanted);
            }
            ACCESS_DENIED => return Err(Access::Denied),
            STATUS_PROCESS_IS_TERMINATING => return Err(Access::Exited),
            s if s < 0 => return Err(Access::Unsupported),
            _ => break,
        }
    }
    let names = type_names();
    // The table's order is the system's; the list is in handle order.
    let mut entries: Vec<_> = process_handle_entries(&buf, buf.len())
        .ok_or(Access::Unsupported)?
        .to_vec();
    entries.sort_by_key(|entry| entry.handle);
    let mut counts: HashMap<u32, u64> = HashMap::new();
    for entry in &entries {
        *counts.entry(entry.object_type_index).or_default() += 1;
    }
    let total = entries.len() as u64;
    let rows: Vec<HandleRow> = entries
        .iter()
        .take(MAX_HANDLE_ROWS + 1)
        .map(|entry| HandleRow {
            handle: entry.handle as u64,
            type_name: type_name(entry.object_type_index, &names),
            granted_access: entry.granted_access,
            attributes: entry.attributes,
        })
        .collect();
    let (rows, mut truncated) = limit_rows(rows, MAX_HANDLE_ROWS);
    if let Some(cut) = &mut truncated {
        // Only one more row was built to see that there are more.
        cut.rows = (total - MAX_HANDLE_ROWS as u64).min(u32::MAX as u64) as u32;
    }
    Ok(HandlesRead {
        total,
        by_type: summarize_types(&counts, &names),
        rows,
        truncated,
        partial: false,
    })
}

/// The names of the object types by the index a handle table entry uses,
/// asked of the system without a handle. Empty when it cannot be read: the
/// types then show as `#<index>`.
fn type_names() -> HashMap<u32, String> {
    let mut buf = AlignedBuf::with_capacity(32 * 1024);
    for _ in 0..4 {
        let mut returned = 0u32;
        let status = unsafe {
            NtQueryObject(
                None,
                OBJECT_TYPES,
                Some(buf.as_mut_ptr()),
                buf.len() as u32,
                Some(&mut returned),
            )
        };
        match status.0 {
            STATUS_INFO_LENGTH_MISMATCH if (returned as usize) > buf.len() => {
                buf.grow_to(returned as usize + 4096)
            }
            s if s < 0 => break,
            _ => {
                return object_types(&buf, buf.len())
                    .into_iter()
                    .map(|(index, name)| (index as u32, name))
                    .collect();
            }
        }
    }
    HashMap::new()
}
