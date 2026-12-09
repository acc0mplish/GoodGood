//! The memory map and the module list, from `VirtualQueryEx` and
//! `GetMappedFileNameW`. Both need only `PROCESS_QUERY_INFORMATION`: the
//! process's own memory is never read (that takes `PROCESS_VM_READ`, which
//! anti-cheat software watches for), so the module list is derived from the
//! image views in the map rather than taken from the loader's list.

use std::collections::HashMap;
use std::ffi::c_void;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{
    ERROR_ACCESS_DENIED, ERROR_INVALID_PARAMETER, GetLastError, HANDLE,
};
use windows::Win32::Storage::FileSystem::GetDriveTypeW;
use windows::Win32::System::Memory::{MEMORY_BASIC_INFORMATION, VirtualQueryEx};
use windows::Win32::System::ProcessStatus::GetMappedFileNameW;
use windows::Win32::System::SystemInformation::{GetSystemInfo, SYSTEM_INFO};
use windows::core::PCWSTR;

use super::model::{
    self, Allocation, MemoryTotals, ModuleRow, Truncated, derive_modules, group_allocations,
    limit_allocations, limit_rows, memory_totals, region_from_raw,
};
use super::{Access, MAX_ALLOCATION_ROWS, MAX_MODULES};
use crate::meta::version_info;
use crate::paths::PathResolver;
use crate::util::wide;

/// Regions read before the map is cut short (an address space holding more is
/// shown as far as it was read).
const MAX_REGION_QUERIES: usize = 200_000;
/// How long the map and the names behind it may take.
const MEMORY_BUDGET: Duration = Duration::from_secs(1);
/// How long reading the version resources of the modules may take.
const VERSION_BUDGET: Duration = Duration::from_millis(300);
const MAX_TEXT_CHARS: usize = 256;

/// The region of the process's address space `address` is in.
pub(super) fn query_region(process: HANDLE, address: u64) -> Option<MEMORY_BASIC_INFORMATION> {
    let mut info = MEMORY_BASIC_INFORMATION::default();
    let got = unsafe {
        VirtualQueryEx(
            process,
            Some(address as usize as *const c_void),
            &mut info,
            std::mem::size_of::<MEMORY_BASIC_INFORMATION>(),
        )
    };
    (got != 0).then_some(info)
}

/// The file mapped at `base`, as a DOS path where the volume is known.
pub(super) fn mapped_file_name(
    process: HANDLE,
    base: u64,
    resolver: &PathResolver,
) -> Option<String> {
    let mut chars = vec![0u16; 1024];
    for _ in 0..2 {
        let len = unsafe { GetMappedFileNameW(process, base as usize as *const c_void, &mut chars) }
            as usize;
        if len == 0 {
            return None;
        }
        if len < chars.len() {
            let native = String::from_utf16_lossy(&chars[..len]);
            return Some(resolver.to_dos(&native).unwrap_or(native));
        }
        // The name filled the buffer and may be cut: read it into a larger one.
        chars = vec![0u16; 32 * 1024];
    }
    None
}

/// The regions of the address space as allocations.
struct Scan {
    allocations: Vec<Allocation>,
    /// The read stopped before the end of the address space.
    partial: bool,
}

fn scan(process: HANDLE, deadline: Instant) -> Result<Scan, Access> {
    let mut system = SYSTEM_INFO::default();
    unsafe { GetSystemInfo(&mut system) };
    let highest = system.lpMaximumApplicationAddress as usize as u64;
    let mut address = 0u64;
    let mut regions = Vec::new();
    let mut partial = false;
    let mut queries = 0usize;
    while address <= highest {
        if queries >= MAX_REGION_QUERIES || Instant::now() >= deadline {
            partial = true;
            break;
        }
        queries += 1;
        let Some(info) = query_region(process, address) else {
            let error = unsafe { GetLastError() };
            // Past the last address is the normal end; anything else (denied,
            // or the process went away) cuts the read short, and when it was
            // the first query nothing could be read at all.
            if queries == 1 {
                return Err(if error == ERROR_ACCESS_DENIED {
                    Access::Denied
                } else {
                    Access::Exited
                });
            }
            partial = error != ERROR_INVALID_PARAMETER;
            break;
        };
        let size = info.RegionSize as u64;
        let base = info.BaseAddress as usize as u64;
        if let Some(region) = region_from_raw(
            base,
            info.AllocationBase as usize as u64,
            info.AllocationProtect.0,
            size,
            info.State.0,
            info.Protect.0,
            info.Type.0,
        ) {
            regions.push(region);
        }
        match base.checked_add(size) {
            Some(next) if size > 0 && next > address => address = next,
            _ => break,
        }
    }
    Ok(Scan {
        allocations: group_allocations(&regions),
        partial,
    })
}

pub(super) struct MemoryRead {
    pub totals: MemoryTotals,
    pub allocations: Vec<Allocation>,
    pub truncated: Option<Truncated>,
    pub partial: bool,
}

/// The allocations of the address space, with the file behind each image and
/// each mapped view. Totals count every allocation, also those cut from the
/// list.
pub(super) fn read_memory(process: HANDLE) -> Result<MemoryRead, Access> {
    let deadline = Instant::now() + MEMORY_BUDGET;
    let mut scanned = scan(process, deadline)?;
    let resolver = PathResolver::new();
    for allocation in &mut scanned.allocations {
        if allocation.kind == model::MemoryKind::Private {
            continue;
        }
        if Instant::now() >= deadline {
            scanned.partial = true;
            break;
        }
        allocation.path = mapped_file_name(process, allocation.base, &resolver);
    }
    let totals = memory_totals(&scanned.allocations);
    let (allocations, truncated) = limit_allocations(scanned.allocations, MAX_ALLOCATION_ROWS);
    Ok(MemoryRead {
        totals,
        allocations,
        truncated,
        partial: scanned.partial,
    })
}

pub(super) struct ModulesRead {
    pub rows: Vec<ModuleRow>,
    pub truncated: Option<Truncated>,
    pub partial: bool,
}

/// The loaded modules, with the description and version of those on a local
/// drive. Files on a network share are not opened for their version: the
/// share may not answer.
pub(super) fn read_modules(process: HANDLE) -> Result<ModulesRead, Access> {
    let deadline = Instant::now() + MEMORY_BUDGET;
    let mut scanned = scan(process, deadline)?;
    let resolver = PathResolver::new();
    let mut named_in_time = true;
    let mut rows = derive_modules(&scanned.allocations, |base| {
        if Instant::now() >= deadline {
            named_in_time = false;
            return None;
        }
        mapped_file_name(process, base, &resolver)
    });
    scanned.partial |= !named_in_time;
    let (mut rows, truncated) = limit_rows(std::mem::take(&mut rows), MAX_MODULES);
    let versions_until = Instant::now() + VERSION_BUDGET;
    let mut drive_kinds = HashMap::new();
    for row in &mut rows {
        if Instant::now() >= versions_until {
            break;
        }
        let Some(path) = row
            .path
            .as_deref()
            .filter(|path| on_local_volume(path, &mut drive_kinds))
        else {
            continue;
        };
        let info = version_info(path);
        row.description = info
            .description
            .map(clean_text)
            .filter(|text| !text.is_empty());
        row.version = info
            .file_version
            .map(clean_text)
            .filter(|text| !text.is_empty());
    }
    Ok(ModulesRead {
        rows,
        truncated,
        partial: scanned.partial,
    })
}

/// The drive letter `path` starts with, upper-cased.
fn drive_letter(path: &str) -> Option<u8> {
    let bytes = path.as_bytes();
    (bytes.len() > 3 && bytes[0].is_ascii_alphabetic() && &bytes[1..3] == b":\\")
        .then(|| bytes[0].to_ascii_uppercase())
}

/// Whether `path` is on a volume of this machine (a fixed, removable, optical
/// or RAM disk). A mapped network drive has a letter too, and opening a file
/// on it can wait on the network, so its version is not read. `kinds` keeps
/// the answer per letter.
fn on_local_volume(path: &str, kinds: &mut HashMap<u8, bool>) -> bool {
    let Some(letter) = drive_letter(path) else {
        return false;
    };
    *kinds.entry(letter).or_insert_with(|| {
        let root = wide(&format!("{}:\\", letter as char));
        // DRIVE_REMOVABLE, DRIVE_FIXED, DRIVE_CDROM, DRIVE_RAMDISK.
        matches!(
            unsafe { GetDriveTypeW(PCWSTR(root.as_ptr())) },
            2 | 3 | 5 | 6
        )
    })
}

/// Text from another program's files, kept short and free of control
/// characters before it is shown.
pub(super) fn clean_text(text: String) -> String {
    text.chars()
        .filter(|c| !c.is_control())
        .take(MAX_TEXT_CHARS)
        .collect::<String>()
        .trim()
        .to_owned()
}

#[cfg(test)]
mod tests {
    use super::{clean_text, drive_letter, on_local_volume};
    use std::collections::HashMap;

    #[test]
    fn a_path_names_a_drive_only_by_its_letter_and_a_backslash() {
        assert_eq!(drive_letter(r"C:\Windows\System32\ntdll.dll"), Some(b'C'));
        assert_eq!(drive_letter(r"d:\x.dll"), Some(b'D'));
        assert_eq!(drive_letter(r"\\server\share\x.dll"), None);
        assert_eq!(drive_letter(r"\Device\HarddiskVolume9\x.dll"), None);
        assert_eq!(drive_letter("C:"), None);
        assert_eq!(drive_letter(""), None);
    }

    #[test]
    fn paths_without_a_drive_letter_are_never_local_volumes() {
        let mut kinds = HashMap::new();
        assert!(!on_local_volume(r"\\server\share\x.dll", &mut kinds));
        assert!(kinds.is_empty());
    }

    #[test]
    fn text_from_files_loses_control_characters_and_is_cut_short() {
        assert_eq!(clean_text("  A\u{0}B\r\nC ".into()), "ABC");
        assert_eq!(clean_text("x".repeat(1000)).chars().count(), 256);
    }
}
