//! Native API structures not (fully) exposed by the `windows` crate.
//! Layouts follow the phnt headers (System Informer) for x64.

use windows::Wdk::System::SystemInformation::{NtQuerySystemInformation, SYSTEM_INFORMATION_CLASS};
use windows::Win32::Foundation::{HANDLE, NTSTATUS};

use crate::util::AlignedBuf;

#[link(name = "ntdll")]
unsafe extern "system" {
    pub fn NtQuerySystemInformationEx(
        class: SYSTEM_INFORMATION_CLASS,
        input: *const core::ffi::c_void,
        input_len: u32,
        output: *mut core::ffi::c_void,
        output_len: u32,
        returned: *mut u32,
    ) -> NTSTATUS;
    /// Suspends every thread of a process (raises each suspend count by one).
    pub fn NtSuspendProcess(process: HANDLE) -> NTSTATUS;
    /// Resumes every thread of a process (lowers each suspend count by one).
    pub fn NtResumeProcess(process: HANDLE) -> NTSTATUS;
    pub fn NtSetInformationProcess(
        process: HANDLE,
        class: windows::Wdk::System::Threading::PROCESSINFOCLASS,
        information: *const core::ffi::c_void,
        length: u32,
    ) -> NTSTATUS;
}

pub const STATUS_INFO_LENGTH_MISMATCH: i32 = 0xC000_0004_u32 as i32;
pub const STATUS_BUFFER_TOO_SMALL: i32 = 0xC000_0023_u32 as i32;
pub const STATUS_BUFFER_OVERFLOW: i32 = 0x8000_0005_u32 as i32;
pub const STATUS_PROCESS_IS_TERMINATING: i32 = 0xC000_010A_u32 as i32;

pub const SYSTEM_PROCESS_ID_INFORMATION: SYSTEM_INFORMATION_CLASS = SYSTEM_INFORMATION_CLASS(88);
pub const SYSTEM_BASIC_PROCESS_INFORMATION: SYSTEM_INFORMATION_CLASS =
    SYSTEM_INFORMATION_CLASS(252);
pub const SYSTEM_EXTENDED_HANDLE_INFORMATION: SYSTEM_INFORMATION_CLASS =
    SYSTEM_INFORMATION_CLASS(64);
pub const SYSTEM_MEMORY_LIST_INFORMATION: SYSTEM_INFORMATION_CLASS = SYSTEM_INFORMATION_CLASS(80);

#[repr(C)]
#[derive(Default)]
pub struct SystemMemoryListInformation {
    pub zero_page_count: usize,
    pub free_page_count: usize,
    pub modified_page_count: usize,
    pub modified_no_write_page_count: usize,
    pub bad_page_count: usize,
    pub page_count_by_priority: [usize; 8],
    pub repurposed_pages_by_priority: [usize; 8],
    pub modified_page_count_page_file: usize,
}

#[cfg(target_pointer_width = "64")]
const _: () = assert!(std::mem::size_of::<SystemMemoryListInformation>() == 176);

#[repr(C)]
#[derive(Clone, Copy)]
pub struct SystemHandleEntry {
    pub object: usize,
    pub pid: usize,
    pub handle: usize,
    pub granted_access: u32,
    pub creator_backtrace: u16,
    pub object_type: u16,
    pub attributes: u32,
    pub reserved: u32,
}

#[cfg(target_pointer_width = "64")]
const _: () = assert!(std::mem::size_of::<SystemHandleEntry>() == 40);

/// SYSTEM_HANDLE_INFORMATION_EX starts with two ULONG_PTRs. Never trust the
/// count independently of the returned buffer length, including on newer OSes.
pub fn handle_entries(buf: &AlignedBuf, returned: usize) -> Option<&[SystemHandleEntry]> {
    let header = 2 * std::mem::size_of::<usize>();
    let available = returned.min(buf.len());
    if available < header {
        return None;
    }
    let count = unsafe { *buf.as_ptr().cast::<usize>() };
    if count > (available - header) / std::mem::size_of::<SystemHandleEntry>() {
        return None;
    }
    Some(unsafe { std::slice::from_raw_parts(buf.as_ptr().add(header).cast(), count) })
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct UnicodeString {
    pub length: u16,
    pub maximum_length: u16,
    pub buffer: *mut u16,
}

impl UnicodeString {
    /// # Safety
    /// `buffer` must point to at least `length` valid bytes.
    pub unsafe fn to_string_lossy(self) -> String {
        if self.buffer.is_null() || self.length == 0 {
            return String::new();
        }
        let s = unsafe { std::slice::from_raw_parts(self.buffer, self.length as usize / 2) };
        String::from_utf16_lossy(s)
    }
}

#[repr(C)]
pub struct SystemBasicProcessInformation {
    pub next: u32,
    pub pid: HANDLE,
    pub parent: HANDLE,
    pub sequence: u64,
    pub name: UnicodeString,
}

const _: () = assert!(size_of::<SystemBasicProcessInformation>() == 48);

#[repr(C)]
pub struct SystemProcessInformation {
    pub next_entry_offset: u32,
    pub number_of_threads: u32,
    pub working_set_private_size: i64,
    pub hard_fault_count: u32,
    pub number_of_threads_high_watermark: u32,
    pub cycle_time: u64,
    pub create_time: i64,
    pub user_time: i64,
    pub kernel_time: i64,
    pub image_name: UnicodeString,
    pub base_priority: i32,
    pub unique_process_id: HANDLE,
    pub inherited_from_unique_process_id: HANDLE,
    pub handle_count: u32,
    pub session_id: u32,
    pub unique_process_key: usize,
    pub peak_virtual_size: usize,
    pub virtual_size: usize,
    pub page_fault_count: u32,
    pub peak_working_set_size: usize,
    pub working_set_size: usize,
    pub quota_peak_paged_pool_usage: usize,
    pub quota_paged_pool_usage: usize,
    pub quota_peak_non_paged_pool_usage: usize,
    pub quota_non_paged_pool_usage: usize,
    pub pagefile_usage: usize,
    pub peak_pagefile_usage: usize,
    pub private_page_count: usize,
    pub read_operation_count: i64,
    pub write_operation_count: i64,
    pub other_operation_count: i64,
    pub read_transfer_count: i64,
    pub write_transfer_count: i64,
    pub other_transfer_count: i64,
    // SYSTEM_THREAD_INFORMATION[number_of_threads] follows.
}

#[cfg(target_pointer_width = "64")]
const _: () = assert!(std::mem::size_of::<SystemProcessInformation>() == 256);

#[repr(C)]
pub struct SystemThreadInformation {
    pub kernel_time: i64,
    pub user_time: i64,
    pub create_time: i64,
    pub wait_time: u32,
    pub start_address: *mut core::ffi::c_void,
    pub unique_process: HANDLE,
    pub unique_thread: HANDLE,
    pub priority: i32,
    pub base_priority: i32,
    pub context_switches: u32,
    pub thread_state: u32,
    pub wait_reason: u32,
}

#[cfg(target_pointer_width = "64")]
const _: () = assert!(std::mem::size_of::<SystemThreadInformation>() == 80);

pub const THREAD_STATE_WAITING: u32 = 5;
pub const WAIT_REASON_SUSPENDED: u32 = 5;

/// One entry of `ProcessHandleInformation` (`PROCESS_HANDLE_TABLE_ENTRY_INFO`).
/// The class returns a 16-byte header (the count and a reserved word) followed
/// by the entries.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct ProcessHandleTableEntry {
    pub handle: usize,
    pub handle_count: usize,
    pub pointer_count: usize,
    pub granted_access: u32,
    pub object_type_index: u32,
    pub attributes: u32,
    pub reserved: u32,
}

#[cfg(target_pointer_width = "64")]
const _: () = assert!(std::mem::size_of::<ProcessHandleTableEntry>() == 40);

/// The entries of a `ProcessHandleInformation` buffer. The count is checked
/// against the bytes the kernel returned, never trusted on its own.
pub fn process_handle_entries(
    buf: &AlignedBuf,
    returned: usize,
) -> Option<&[ProcessHandleTableEntry]> {
    let header = 2 * std::mem::size_of::<usize>();
    let available = returned.min(buf.len());
    if available < header {
        return None;
    }
    let count = unsafe { *buf.as_ptr().cast::<usize>() };
    if count > (available - header) / std::mem::size_of::<ProcessHandleTableEntry>() {
        return None;
    }
    Some(unsafe { std::slice::from_raw_parts(buf.as_ptr().add(header).cast(), count) })
}

/// `OBJECT_TYPE_INFORMATION` (x64, Windows 8.1 and later). The type name's
/// characters follow the record in the same buffer.
#[repr(C)]
pub struct ObjectTypeInformation {
    pub type_name: UnicodeString,
    /// Object, handle, pool and high-water counters (`0x10..0x40`).
    pub counters: [u32; 12],
    pub invalid_attributes: u32,
    pub generic_mapping: [u32; 4],
    pub valid_access_mask: u32,
    pub security_required: u8,
    pub maintain_handle_count: u8,
    /// The index a handle table entry names its type by.
    pub type_index: u8,
    pub reserved: u8,
    pub pool_type: u32,
    pub default_paged_pool_charge: u32,
    pub default_non_paged_pool_charge: u32,
}

#[cfg(target_pointer_width = "64")]
const _: () = {
    assert!(std::mem::size_of::<ObjectTypeInformation>() == 0x68);
    assert!(std::mem::offset_of!(ObjectTypeInformation, type_index) == 0x5a);
};

/// The (type index, name) pairs of an `ObjectTypesInformation` buffer: a
/// `ULONG` count, then records each followed by its name and rounded up to
/// eight bytes. Every record and name is bounds-checked against the bytes the
/// kernel returned.
pub fn object_types(buf: &AlignedBuf, returned: usize) -> Vec<(u8, String)> {
    let available = returned.min(buf.len());
    let record = std::mem::size_of::<ObjectTypeInformation>();
    let mut found = Vec::new();
    if available < 8 {
        return found;
    }
    let count = unsafe { *buf.as_ptr().cast::<u32>() } as usize;
    let mut offset = 8usize;
    for _ in 0..count.min(512) {
        if offset + record > available {
            break;
        }
        // SAFETY: the record lies inside the buffer (checked above) at an
        // 8-byte aligned offset in an 8-byte aligned allocation.
        let info = unsafe { &*(buf.as_ptr().add(offset) as *const ObjectTypeInformation) };
        let name_bytes = info.type_name.length as usize;
        let reserved = info.type_name.maximum_length as usize;
        if offset + record + name_bytes > available {
            break;
        }
        // The name follows the record; the pointer is not followed.
        let name = unsafe {
            std::slice::from_raw_parts(
                buf.as_ptr().add(offset + record).cast::<u16>(),
                name_bytes / 2,
            )
        };
        found.push((info.type_index, String::from_utf16_lossy(name)));
        offset = (offset + record + reserved).next_multiple_of(8);
    }
    found
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct SystemProcessorPerformanceInformation {
    pub idle_time: i64,
    pub kernel_time: i64,
    pub user_time: i64,
    pub dpc_time: i64,
    pub interrupt_time: i64,
    pub interrupt_count: u32,
}

#[repr(C)]
pub struct SystemProcessIdInformation {
    pub process_id: HANDLE,
    pub image_name: UnicodeString,
}

/// Upper bound for variable-size queries; the process list on a busy machine is
/// a few MB, so anything beyond this means the call is failing for another reason.
const MAX_QUERY_BYTES: usize = 64 * 1024 * 1024;

/// Runs `NtQuerySystemInformation` for a variable-size class, growing `buf`
/// to the size the kernel reports. Returns the number of bytes written.
pub fn query_system_information(
    class: SYSTEM_INFORMATION_CLASS,
    buf: &mut AlignedBuf,
) -> Result<usize, NTSTATUS> {
    for _ in 0..4 {
        let mut needed = 0u32;
        let status = unsafe {
            NtQuerySystemInformation(class, buf.as_mut_ptr(), buf.len() as u32, &mut needed)
        };
        match status.0 {
            STATUS_INFO_LENGTH_MISMATCH | STATUS_BUFFER_TOO_SMALL
                if needed as usize > buf.len() && (needed as usize) < MAX_QUERY_BYTES =>
            {
                // The process list can grow between calls; leave headroom.
                buf.grow_to(needed as usize + needed as usize / 8 + 16 * 1024);
            }
            s if s < 0 => return Err(status),
            _ => return Ok(needed as usize),
        }
    }
    Err(NTSTATUS(STATUS_INFO_LENGTH_MISMATCH))
}

/// Iterates the variable-length records of a `SystemProcessInformation` buffer.
pub struct ProcessIter<'a> {
    buf: &'a AlignedBuf,
    offset: Option<usize>,
}

impl<'a> ProcessIter<'a> {
    pub fn new(buf: &'a AlignedBuf) -> Self {
        Self {
            buf,
            offset: Some(0),
        }
    }
}

pub struct ProcessEntry<'a> {
    pub info: &'a SystemProcessInformation,
    pub threads: &'a [SystemThreadInformation],
}

impl<'a> Iterator for ProcessIter<'a> {
    type Item = ProcessEntry<'a>;

    fn next(&mut self) -> Option<Self::Item> {
        let offset = self.offset?;
        let header = std::mem::size_of::<SystemProcessInformation>();
        if offset + header > self.buf.len() {
            self.offset = None;
            return None;
        }
        // SAFETY: the kernel wrote a chain of 8-byte aligned records into the buffer,
        // and every access below is bounds-checked against it.
        let base = unsafe { self.buf.as_ptr().add(offset) };
        let info = unsafe { &*(base as *const SystemProcessInformation) };
        let max_threads =
            (self.buf.len() - offset - header) / std::mem::size_of::<SystemThreadInformation>();
        let n = (info.number_of_threads as usize).min(max_threads);
        let threads = unsafe {
            std::slice::from_raw_parts(base.add(header) as *const SystemThreadInformation, n)
        };
        self.offset = match info.next_entry_offset {
            0 => None,
            n => Some(offset + n as usize),
        };
        Some(ProcessEntry { info, threads })
    }
}

#[cfg(test)]
mod handle_tests {
    use super::*;
    #[test]
    fn bounds_checks_the_native_handle_count() {
        let mut buffer = AlignedBuf::with_capacity(16 + 40);
        assert!(handle_entries(&buffer, 8).is_none());
        unsafe {
            *buffer.as_mut_ptr().cast::<usize>() = 2;
        }
        assert!(handle_entries(&buffer, 56).is_none());
        unsafe {
            *buffer.as_mut_ptr().cast::<usize>() = 1;
        }
        assert_eq!(handle_entries(&buffer, 56).unwrap().len(), 1);
    }
}

#[cfg(test)]
mod inspect_tests {
    use super::*;

    /// Writes one `OBJECT_TYPE_INFORMATION` record and its name at `at`;
    /// returns the offset of the next record.
    fn write_type(buf: &mut AlignedBuf, at: usize, index: u8, name: &str) -> usize {
        let record = size_of::<ObjectTypeInformation>();
        let wide: Vec<u16> = name.encode_utf16().collect();
        let reserved = wide.len() * 2 + 2;
        unsafe {
            let base = buf.as_mut_ptr().cast::<u8>().add(at);
            std::ptr::write_bytes(base, 0, record);
            let info = &mut *(base as *mut ObjectTypeInformation);
            info.type_name.length = (wide.len() * 2) as u16;
            info.type_name.maximum_length = reserved as u16;
            info.type_index = index;
            std::ptr::copy_nonoverlapping(
                wide.as_ptr(),
                base.add(record).cast::<u16>(),
                wide.len(),
            );
        }
        (at + record + reserved).next_multiple_of(8)
    }

    #[test]
    fn object_types_follow_the_records_and_their_names() {
        let mut buf = AlignedBuf::with_capacity(1024);
        unsafe { *buf.as_mut_ptr().cast::<u32>() = 3 };
        let next = write_type(&mut buf, 8, 7, "Event");
        let next = write_type(&mut buf, next, 37, "File");
        let end = write_type(&mut buf, next, 42, "Key");
        let found = object_types(&buf, end);
        assert_eq!(
            found,
            [
                (7, "Event".to_owned()),
                (37, "File".to_owned()),
                (42, "Key".to_owned())
            ]
        );
    }

    #[test]
    fn object_types_stop_at_the_bytes_returned() {
        let mut buf = AlignedBuf::with_capacity(1024);
        unsafe { *buf.as_mut_ptr().cast::<u32>() = 500 };
        let next = write_type(&mut buf, 8, 7, "Event");
        // The count claims more records than the returned length holds.
        assert_eq!(object_types(&buf, next).len(), 1);
        // A record cut short (its name past the returned length) is dropped.
        assert!(object_types(&buf, 8 + size_of::<ObjectTypeInformation>() + 2).is_empty());
        assert!(object_types(&buf, 4).is_empty());
    }

    #[test]
    fn process_handle_entries_check_the_count_against_the_returned_bytes() {
        let mut buf = AlignedBuf::with_capacity(16 + 2 * 40);
        assert!(process_handle_entries(&buf, 8).is_none());
        unsafe {
            *buf.as_mut_ptr().cast::<usize>() = 3;
        }
        assert!(process_handle_entries(&buf, 96).is_none());
        unsafe {
            *buf.as_mut_ptr().cast::<usize>() = 2;
            let first = buf
                .as_mut_ptr()
                .cast::<u8>()
                .add(16)
                .cast::<ProcessHandleTableEntry>();
            (*first).handle = 0x44;
            (*first).object_type_index = 7;
        }
        let entries = process_handle_entries(&buf, 96).unwrap();
        assert_eq!(entries.len(), 2);
        assert_eq!((entries[0].handle, entries[0].object_type_index), (0x44, 7));
        assert!(process_handle_entries(&buf, 56).is_none());
    }
}
