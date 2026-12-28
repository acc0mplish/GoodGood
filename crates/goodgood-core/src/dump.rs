//! Memory dump files of processes: the whole address space, threads and
//! modules, written as a minidump (`MDMP`).
//!
//! The dump is written from a snapshot (`PssCaptureSnapshot` with a clone of
//! the address space), so the process stops only while the snapshot is taken,
//! not for the whole write: a full dump of a large process takes seconds to
//! minutes. Where the snapshot is denied or fails, the process itself is
//! dumped and stays suspended while it is written.
//!
//! Handle names are left out of both. Reading a file handle's name waits on
//! the file object, and a handle with a synchronous read pending on a pipe
//! blocks the query until that read completes, possibly forever; the handle
//! stream of a snapshot dump still lists each handle and its type.

use std::ffi::c_void;
use std::fs::{File, OpenOptions};
use std::io;
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::AsRawHandle;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

use serde::{Deserialize, Serialize};
use windows::Win32::Foundation::{
    ERROR_DISK_FULL, ERROR_SUCCESS, GENERIC_WRITE, HANDLE, S_FALSE, WIN32_ERROR,
};
use windows::Win32::Storage::FileSystem::{
    BY_HANDLE_FILE_INFORMATION, DELETE, FILE_DISPOSITION_INFO, FileDispositionInfo,
    GetDiskFreeSpaceExW, GetFileInformationByHandle, SetFileInformationByHandle,
};
use windows::Win32::System::Diagnostics::Debug::{
    MINIDUMP_TYPE, MiniDumpIgnoreInaccessibleMemory, MiniDumpWithFullMemory,
    MiniDumpWithFullMemoryInfo, MiniDumpWithHandleData, MiniDumpWithThreadInfo,
    MiniDumpWithUnloadedModules,
};
use windows::Win32::System::LibraryLoader::{
    GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW,
};
use windows::Win32::System::ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS_EX};
use windows::Win32::System::Threading::{
    GetCurrentProcess, GetCurrentProcessId, PROCESS_ACCESS_RIGHTS, PROCESS_CREATE_PROCESS,
    PROCESS_DUP_HANDLE, PROCESS_QUERY_INFORMATION, PROCESS_VM_OPERATION, PROCESS_VM_READ,
};
use windows::core::{BOOL, PCWSTR, s, w};

use crate::actions::{ActionError, image_name, open_instance};
use crate::util::{OwnedHandle, wide};

/// What the snapshot takes: a copy-on-write clone of the address space
/// (`PROCESS_CREATE_PROCESS`, `PROCESS_VM_OPERATION`), the threads and their
/// registers, and the handles (`PROCESS_DUP_HANDLE`).
const SNAPSHOT_ACCESS: PROCESS_ACCESS_RIGHTS = PROCESS_ACCESS_RIGHTS(
    PROCESS_QUERY_INFORMATION.0
        | PROCESS_VM_READ.0
        | PROCESS_VM_OPERATION.0
        | PROCESS_DUP_HANDLE.0
        | PROCESS_CREATE_PROCESS.0,
);
/// What dumping the process itself takes.
const DIRECT_ACCESS: PROCESS_ACCESS_RIGHTS =
    PROCESS_ACCESS_RIGHTS(PROCESS_QUERY_INFORMATION.0 | PROCESS_VM_READ.0);

// `PSS_CAPTURE_FLAGS` (processsnapshot.h): Microsoft's sample for dumping a
// snapshot, without `PSS_CAPTURE_HANDLE_NAME_INFORMATION` (see the module).
const PSS_CAPTURE_VA_CLONE: u32 = 0x0000_0001;
const PSS_CAPTURE_HANDLES: u32 = 0x0000_0004;
const PSS_CAPTURE_HANDLE_BASIC_INFORMATION: u32 = 0x0000_0010;
const PSS_CAPTURE_HANDLE_TYPE_SPECIFIC_INFORMATION: u32 = 0x0000_0020;
const PSS_CAPTURE_HANDLE_TRACE: u32 = 0x0000_0040;
const PSS_CAPTURE_THREADS: u32 = 0x0000_0080;
const PSS_CAPTURE_THREAD_CONTEXT: u32 = 0x0000_0100;
const PSS_CAPTURE_THREAD_CONTEXT_EXTENDED: u32 = 0x0000_0200;
const PSS_CREATE_BREAKAWAY_OPTIONAL: u32 = 0x0400_0000;
const PSS_CREATE_BREAKAWAY: u32 = 0x0800_0000;
const PSS_CREATE_USE_VM_ALLOCATIONS: u32 = 0x2000_0000;
const PSS_CREATE_RELEASE_SECTION: u32 = 0x8000_0000;
const SNAPSHOT_FLAGS: u32 = PSS_CAPTURE_VA_CLONE
    | PSS_CAPTURE_HANDLES
    | PSS_CAPTURE_HANDLE_BASIC_INFORMATION
    | PSS_CAPTURE_HANDLE_TYPE_SPECIFIC_INFORMATION
    | PSS_CAPTURE_HANDLE_TRACE
    | PSS_CAPTURE_THREADS
    | PSS_CAPTURE_THREAD_CONTEXT
    | PSS_CAPTURE_THREAD_CONTEXT_EXTENDED
    | PSS_CREATE_BREAKAWAY
    | PSS_CREATE_BREAKAWAY_OPTIONAL
    | PSS_CREATE_USE_VM_ALLOCATIONS
    | PSS_CREATE_RELEASE_SECTION;

/// `CONTEXT_ALL` of the machine GoodGood runs on: the snapshot's thread registers.
#[cfg(target_arch = "x86_64")]
const CONTEXT_ALL: u32 = windows::Win32::System::Diagnostics::Debug::CONTEXT_ALL_AMD64.0;
#[cfg(target_arch = "aarch64")]
const CONTEXT_ALL: u32 = windows::Win32::System::Diagnostics::Debug::CONTEXT_ALL_ARM64.0;
#[cfg(target_arch = "x86")]
const CONTEXT_ALL: u32 = windows::Win32::System::Diagnostics::Debug::CONTEXT_ALL_X86.0;

/// A full dump, as Task Manager and `procdump -ma` write: all memory and its
/// layout, threads with their times, and the modules unloaded so far.
const FULL: MINIDUMP_TYPE = MINIDUMP_TYPE(
    MiniDumpWithFullMemory.0
        | MiniDumpWithFullMemoryInfo.0
        | MiniDumpWithThreadInfo.0
        | MiniDumpWithUnloadedModules.0
        | MiniDumpIgnoreInaccessibleMemory.0,
);
/// A snapshot also lists the handles it captured, without their names.
const FULL_WITH_HANDLES: MINIDUMP_TYPE = MINIDUMP_TYPE(FULL.0 | MiniDumpWithHandleData.0);

/// `MINIDUMP_CALLBACK_TYPE` `IsProcessSnapshotCallback`.
const IS_PROCESS_SNAPSHOT_CALLBACK: u32 = 16;

/// The extra room the destination volume must have beyond the estimate.
const SPACE_MARGIN_MIN: u64 = 16 * 1024 * 1024;

/// What a memory dump attempt can fail with. Errors name no paths, so the
/// interface and logs never carry the dump path or the process name by it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "message", rename_all = "camelCase")]
pub enum DumpError {
    AccessDenied,
    NotFound,
    OwnProcess,
    SystemProcess,
    Credentials,
    InsufficientSpace,
    Cancelled,
    Os(String),
}

impl From<ActionError> for DumpError {
    fn from(error: ActionError) -> Self {
        match error {
            ActionError::AccessDenied => Self::AccessDenied,
            ActionError::NotFound => Self::NotFound,
            ActionError::Refused => Self::SystemProcess,
            other => Self::Os(other.diagnostic().into_owned()),
        }
    }
}

/// Why a process is not dumped at all.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    OwnProcess,
    System,
    Credentials,
}

impl From<Refusal> for DumpError {
    fn from(refusal: Refusal) -> Self {
        match refusal {
            Refusal::OwnProcess => Self::OwnProcess,
            Refusal::System => Self::SystemProcess,
            Refusal::Credentials => Self::Credentials,
        }
    }
}

/// The progress reported while a dump is written.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Progress {
    pub written: u64,
    pub total: u64,
}

/// Whether a process is one that is never dumped: GoodGood itself, the core
/// system processes, or the Local Security Authority with its sign-in secrets.
/// `own_pid` is GoodGood's process ID.
pub fn refused(pid: u32, image: &str, own_pid: u32) -> Option<Refusal> {
    if pid == own_pid {
        return Some(Refusal::OwnProcess);
    }
    if pid == 0 || pid == 4 || core_system_image(image) {
        return Some(Refusal::System);
    }
    if holds_credentials(image) {
        return Some(Refusal::Credentials);
    }
    None
}

fn core_system_image(image: &str) -> bool {
    matches!(
        image.to_ascii_lowercase().as_str(),
        "system"
            | "idle"
            | "registry"
            | "memcompression"
            | "memory compression"
            | "secure system"
            | "smss.exe"
            | "csrss.exe"
            | "wininit.exe"
            | "winlogon.exe"
            | "services.exe"
    )
}

/// The Local Security Authority keeps the system's sign-in secrets in its
/// memory. Security software treats a program reading it as credential theft
/// and may quarantine that program, so it is never opened for reading.
pub fn holds_credentials(image: &str) -> bool {
    image.eq_ignore_ascii_case("lsass.exe")
}

/// The space a full dump needs beyond its estimate, so a write does not fill
/// the destination volume.
pub fn required_space(estimated: u64) -> u64 {
    estimated.saturating_add((estimated / 10).max(SPACE_MARGIN_MIN))
}

/// Whether a destination with `available` bytes has room for a dump of
/// `estimated` bytes and the margin.
pub fn space_sufficient(available: u64, estimated: u64) -> bool {
    available >= required_space(estimated)
}

/// Free bytes on the volume holding `dir`.
pub fn free_space(dir: &Path) -> Result<u64, DumpError> {
    let wdir = wide(&dir.to_string_lossy());
    let mut available = 0u64;
    unsafe { GetDiskFreeSpaceExW(PCWSTR(wdir.as_ptr()), Some(&mut available), None, None) }
        .map_err(|error| DumpError::Os(error.to_string()))?;
    Ok(available)
}

/// Opens the process instance and returns it with its image name after every
/// rule that keeps a process from being dumped: GoodGood itself, core system
/// processes, credential holders and critical processes. Both the estimate
/// and the dump use this check, so the dialog refuses a process it cannot
/// dump before asking the user to pick a folder.
fn target(pid: u32, create_time: i64) -> Result<(OwnedHandle, String), DumpError> {
    let own = unsafe { GetCurrentProcessId() };
    checked_target(pid, create_time, own, crate::actions::criticality)
}

fn checked_target(
    pid: u32,
    create_time: i64,
    own: u32,
    critical: impl FnOnce(&OwnedHandle) -> Result<bool, ActionError>,
) -> Result<(OwnedHandle, String), DumpError> {
    if pid == own {
        return Err(DumpError::OwnProcess);
    }
    if pid == 0 || pid == 4 {
        return Err(DumpError::SystemProcess);
    }
    let probe = open_instance(pid, create_time, PROCESS_ACCESS_RIGHTS(0))?;
    let image = image_name(probe.0)?;
    if let Some(refusal) = refused(pid, &image, own) {
        return Err(refusal.into());
    }
    if critical(&probe)? {
        return Err(DumpError::SystemProcess);
    }
    Ok((probe, image))
}

/// The estimated size of a full dump: the process's private committed
/// memory. Refuses processes `target` refuses, and reports access denied or
/// a vanished instance as such.
pub fn estimate(pid: u32, create_time: i64) -> Result<u64, DumpError> {
    let (probe, _image) = target(pid, create_time)?;
    Ok(private_bytes(probe.0))
}

fn private_bytes(process: HANDLE) -> u64 {
    let mut counters = PROCESS_MEMORY_COUNTERS_EX {
        cb: size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32,
        ..Default::default()
    };
    if unsafe {
        GetProcessMemoryInfo(
            process,
            (&mut counters as *mut PROCESS_MEMORY_COUNTERS_EX).cast(),
            counters.cb,
        )
    }
    .is_err()
    {
        return 0;
    }
    let private = counters.PrivateUsage as u64;
    private.max(counters.WorkingSetSize as u64)
}

/// The image name Task Manager names a dump after, without its extension.
fn stem(image: &str) -> &str {
    let stem = Path::new(image)
        .file_stem()
        .and_then(|stem| stem.to_str())
        .unwrap_or_default();
    if stem.is_empty() { "process" } else { stem }
}

/// The `n`th name for a dump of `image`, counting from 1.
fn file_name(image: &str, n: u32) -> String {
    match n {
        1 => format!("{}.DMP", stem(image)),
        n => format!("{} ({n}).DMP", stem(image)),
    }
}

/// Sets or clears a file's delete-pending state.
fn set_delete(file: &File, delete: bool) -> windows::core::Result<()> {
    let info = FILE_DISPOSITION_INFO { DeleteFile: delete };
    unsafe {
        SetFileInformationByHandle(
            HANDLE(file.as_raw_handle()),
            FileDispositionInfo,
            (&raw const info).cast(),
            size_of::<FILE_DISPOSITION_INFO>() as u32,
        )
    }
}

/// A new dump file, held in delete-pending state while it is written so
/// Windows removes a partial file even if GoodGood ends abruptly. Volumes
/// that cannot set the state fall back to removing the file on failure.
struct DumpFile {
    path: PathBuf,
    file: File,
    pending: bool,
}

impl DumpFile {
    fn handle(&self) -> &File {
        &self.file
    }

    /// Clears the delete-pending state so closing the handle keeps the file.
    fn keep(&mut self) -> windows::core::Result<()> {
        if self.pending {
            set_delete(&self.file, false)?;
            self.pending = false;
        }
        Ok(())
    }

    /// Closes the handle and removes the file if it was not delete-pending.
    fn remove(self) {
        let Self {
            path,
            file,
            pending,
        } = self;
        drop(file);
        if !pending {
            let _ = std::fs::remove_file(&path);
        }
    }
}

/// Creates the first free dump file for `image` in `dir`, never replacing an
/// earlier dump. The handle requests delete access so the file can be put in
/// the delete-pending state while it is written.
fn reserve(dir: &Path, image: &str) -> io::Result<DumpFile> {
    for n in 1..=1000 {
        let path = dir.join(file_name(image, n));
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .access_mode(GENERIC_WRITE.0 | DELETE.0)
            .open(&path)
        {
            Ok(file) => {
                let pending = set_delete(&file, true).is_ok();
                return Ok(DumpFile {
                    path,
                    file,
                    pending,
                });
            }
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        }
    }
    Err(io::ErrorKind::AlreadyExists.into())
}

/// Writes a full memory dump of the process instance `pid` + `create_time`
/// (Unix ms) into `dir`, naming it after the image without replacing an
/// existing file. `progress` receives the estimate before the write and the
/// written size as the dump proceeds; returning `false` cancels the dump and
/// removes the partial file. The file stays delete-pending until the write
/// succeeds, so a partial dump does not remain after an abrupt exit.
pub fn create_in(
    dir: &Path,
    pid: u32,
    create_time: i64,
    progress: &mut dyn FnMut(Progress) -> bool,
) -> Result<PathBuf, DumpError> {
    let (probe, image) = target(pid, create_time)?;
    let expected = private_bytes(probe.0);
    let available = free_space(dir)?;
    if !space_sufficient(available, expected) {
        crate::diagnostics::warn(
            "memory dump free space",
            crate::diagnostics::code(ERROR_DISK_FULL.0),
        );
        return Err(DumpError::InsufficientSpace);
    }
    let initial = Progress {
        written: 0,
        total: expected,
    };
    if !progress(initial) {
        return Err(DumpError::Cancelled);
    }
    drop(probe);
    let write = writer()?;
    let mut file = reserve(dir, &image).map_err(|error| {
        crate::diagnostics::warn("memory dump create file", crate::diagnostics::io(&error));
        DumpError::Os(error.to_string())
    })?;
    let result = {
        let _serial = DBGHELP
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        dump(write, pid, create_time, file.handle(), expected, progress)
    };
    match result {
        Ok(()) => match file.keep() {
            Ok(()) => {
                let DumpFile { path, file, .. } = file;
                drop(file);
                Ok(path)
            }
            Err(error) => {
                crate::diagnostics::windows_failure("memory dump keep file", &error);
                file.remove();
                Err(DumpError::Os(error.to_string()))
            }
        },
        Err(error) => {
            file.remove();
            Err(error)
        }
    }
}

/// `MiniDumpWriteDump` (dbghelp.h).
type WriteDump = unsafe extern "system" fn(
    process: HANDLE,
    pid: u32,
    file: HANDLE,
    kind: MINIDUMP_TYPE,
    exception: *const c_void,
    streams: *const c_void,
    callback: *const CallbackInformation,
) -> BOOL;

/// The leading fields of `MINIDUMP_CALLBACK_INPUT`, packed as dbghelp.h is.
#[repr(C, packed(4))]
struct CallbackInput {
    process_id: u32,
    process_handle: HANDLE,
    callback_type: u32,
}

/// `MINIDUMP_CALLBACK_INFORMATION`.
#[repr(C, packed(4))]
struct CallbackInformation {
    routine: unsafe extern "system" fn(*mut c_void, *const CallbackInput, *mut c_void) -> BOOL,
    param: *mut c_void,
}

struct CallbackContext<'a> {
    progress: &'a mut dyn FnMut(Progress) -> bool,
    total: u64,
    file: HANDLE,
    snapshot: bool,
    cancelled: bool,
}

/// Reports progress and checks for cancellation during the write, and tells
/// dbghelp that a snapshot's handle is a snapshot's.
unsafe extern "system" fn dump_callback(
    param: *mut c_void,
    input: *const CallbackInput,
    output: *mut c_void,
) -> BOOL {
    let context = unsafe { &mut *(param as *mut CallbackContext) };
    if context.cancelled {
        return BOOL(0);
    }
    let kind = unsafe { std::ptr::addr_of!((*input).callback_type).read_unaligned() };
    let written = written_bytes(context.file);
    if !(context.progress)(Progress {
        written,
        total: context.total,
    }) {
        context.cancelled = true;
        return BOOL(0);
    }
    if kind == IS_PROCESS_SNAPSHOT_CALLBACK && context.snapshot {
        // `MINIDUMP_CALLBACK_OUTPUT` is a union: `Status` is its first member.
        unsafe { output.cast::<i32>().write_unaligned(S_FALSE.0) };
    }
    BOOL(1)
}

fn written_bytes(file: HANDLE) -> u64 {
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    unsafe { GetFileInformationByHandle(file, &mut info) }
        .ok()
        .map(|()| ((info.nFileSizeHigh as u64) << 32) | info.nFileSizeLow as u64)
        .unwrap_or(0)
}

/// dbghelp, loaded from System32 the first time a dump is written. Its
/// functions are not safe to call from two threads at once.
fn writer() -> Result<WriteDump, DumpError> {
    static WRITER: OnceLock<Result<usize, windows::core::Error>> = OnceLock::new();
    let address = WRITER.get_or_init(|| unsafe {
        let module = LoadLibraryExW(w!("dbghelp.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32)?;
        GetProcAddress(module, s!("MiniDumpWriteDump"))
            .map(|address| address as usize)
            .ok_or_else(windows::core::Error::from_thread)
    });
    match address {
        Ok(address) => Ok(unsafe { std::mem::transmute::<usize, WriteDump>(*address) }),
        Err(error) => {
            crate::diagnostics::windows_failure("memory dump load dbghelp", error);
            Err(DumpError::Os(error.to_string()))
        }
    }
}
static DBGHELP: Mutex<()> = Mutex::new(());

// `PssCaptureSnapshot` and its release in kernel32.
#[link(name = "kernel32")]
unsafe extern "system" {
    fn PssCaptureSnapshot(
        process: HANDLE,
        flags: u32,
        context_flags: u32,
        snapshot: *mut *mut c_void,
    ) -> u32;
    fn PssFreeSnapshot(process: HANDLE, snapshot: *mut c_void) -> u32;
}

/// A process snapshot, freed when dropped.
struct Snapshot(*mut c_void);

impl Snapshot {
    fn capture(process: &OwnedHandle) -> Result<Self, WIN32_ERROR> {
        let mut snapshot = std::ptr::null_mut();
        let status =
            unsafe { PssCaptureSnapshot(process.0, SNAPSHOT_FLAGS, CONTEXT_ALL, &mut snapshot) };
        if status == ERROR_SUCCESS.0 {
            Ok(Self(snapshot))
        } else {
            Err(WIN32_ERROR(status))
        }
    }
}

impl Drop for Snapshot {
    fn drop(&mut self) {
        // Freeing also ends the clone of the address space.
        unsafe { PssFreeSnapshot(GetCurrentProcess(), self.0) };
    }
}

fn dump(
    write: WriteDump,
    pid: u32,
    create_time: i64,
    file: &File,
    total: u64,
    progress: &mut dyn FnMut(Progress) -> bool,
) -> Result<(), DumpError> {
    let process = match open_instance(pid, create_time, SNAPSHOT_ACCESS) {
        Ok(process) => process,
        Err(ActionError::AccessDenied) => {
            let process = open_instance(pid, create_time, DIRECT_ACCESS)?;
            return direct(write, &process, pid, file, total, progress);
        }
        Err(error) => return Err(error.into()),
    };
    let snapshot = match Snapshot::capture(&process) {
        Ok(snapshot) => snapshot,
        Err(status) => {
            crate::diagnostics::warn(
                "memory dump PssCaptureSnapshot",
                crate::diagnostics::code(status.0),
            );
            return direct(write, &process, pid, file, total, progress);
        }
    };
    let mut context = CallbackContext {
        progress,
        total,
        file: HANDLE(file.as_raw_handle()),
        snapshot: true,
        cancelled: false,
    };
    let callback = CallbackInformation {
        routine: dump_callback,
        param: std::ptr::NonNull::from(&mut context).as_ptr().cast(),
    };
    let written = unsafe {
        write(
            HANDLE(snapshot.0),
            pid,
            HANDLE(file.as_raw_handle()),
            FULL_WITH_HANDLES,
            std::ptr::null(),
            std::ptr::null(),
            &callback,
        )
    };
    finished(
        "memory dump MiniDumpWriteDump snapshot",
        written,
        context.cancelled,
    )
}

/// Dumps the process itself, suspended meanwhile.
fn direct(
    write: WriteDump,
    process: &OwnedHandle,
    pid: u32,
    file: &File,
    total: u64,
    progress: &mut dyn FnMut(Progress) -> bool,
) -> Result<(), DumpError> {
    let mut context = CallbackContext {
        progress,
        total,
        file: HANDLE(file.as_raw_handle()),
        snapshot: false,
        cancelled: false,
    };
    let callback = CallbackInformation {
        routine: dump_callback,
        param: std::ptr::NonNull::from(&mut context).as_ptr().cast(),
    };
    let written = unsafe {
        write(
            process.0,
            pid,
            HANDLE(file.as_raw_handle()),
            FULL,
            std::ptr::null(),
            std::ptr::null(),
            &callback,
        )
    };
    finished("memory dump MiniDumpWriteDump", written, context.cancelled)
}

fn finished(event: &'static str, written: BOOL, cancelled: bool) -> Result<(), DumpError> {
    if written.as_bool() {
        return Ok(());
    }
    if cancelled {
        return Err(DumpError::Cancelled);
    }
    // dbghelp leaves an HRESULT as the thread's last error.
    let error = windows::core::Error::from_thread();
    crate::diagnostics::windows_failure(event, &error);
    Err(DumpError::Os(error.to_string()))
}

#[cfg(test)]
mod tests {
    use super::{
        DBGHELP, DIRECT_ACCESS, DumpError, Refusal, SNAPSHOT_ACCESS, checked_target, create_in,
        direct, estimate, file_name, holds_credentials, refused, reserve, space_sufficient, writer,
    };
    use crate::actions::open_instance;
    use crate::util::{filetime_ticks, ticks_to_unix_ms};
    use std::os::windows::io::AsRawHandle;
    use std::os::windows::process::CommandExt;
    use std::time::Instant;
    use windows::Win32::Foundation::{ERROR_SUCCESS, FILETIME, HANDLE};
    use windows::Win32::System::Threading::GetProcessTimes;

    #[test]
    fn dumps_are_named_after_the_image_and_numbered_from_the_second() {
        assert_eq!(file_name("notepad.exe", 1), "notepad.DMP");
        assert_eq!(file_name("notepad.exe", 2), "notepad (2).DMP");
        assert_eq!(
            file_name("Code - Insiders.exe", 3),
            "Code - Insiders (3).DMP"
        );
        assert_eq!(file_name("Registry", 1), "Registry.DMP");
        assert_eq!(file_name("", 1), "process.DMP");
    }

    #[test]
    fn a_dump_never_replaces_an_earlier_one() {
        let dir = std::env::temp_dir().join(format!("goodgood-dump-names-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut first = reserve(&dir, "app.exe").unwrap();
        first.keep().unwrap();
        let second = reserve(&dir, "APP.EXE").unwrap();
        assert_eq!(first.path.file_name().unwrap(), "app.DMP");
        assert_eq!(second.path.file_name().unwrap(), "APP (2).DMP");
        drop((first, second));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_dump_file_is_delete_pending_until_it_is_kept() {
        let dir =
            std::env::temp_dir().join(format!("goodgood-dump-pending-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        // Closing the handle without clearing the state removes the partial file.
        let unfinished = reserve(&dir, "app.exe").unwrap();
        let unfinished_path = unfinished.path.clone();
        assert!(unfinished_path.exists());
        drop(unfinished);
        assert!(!unfinished_path.exists());
        // Keeping it first leaves the finished dump file.
        let mut finished = reserve(&dir, "app.exe").unwrap();
        let finished_path = finished.path.clone();
        finished.keep().unwrap();
        drop(finished);
        assert!(finished_path.exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn only_the_local_security_authority_is_kept_from_dumps() {
        assert!(holds_credentials("lsass.exe"));
        assert!(holds_credentials("LSASS.EXE"));
        assert!(!holds_credentials("lsaiso.exe"));
        assert!(!holds_credentials("svchost.exe"));
    }

    #[test]
    fn self_and_core_system_processes_are_refused() {
        assert_eq!(refused(42, "goodgood.exe", 42), Some(Refusal::OwnProcess));
        assert_eq!(refused(0, "Idle", 42), Some(Refusal::System));
        assert_eq!(refused(4, "System", 42), Some(Refusal::System));
        assert_eq!(refused(500, "Registry", 42), Some(Refusal::System));
        assert_eq!(refused(500, "smss.exe", 42), Some(Refusal::System));
        assert_eq!(refused(500, "CSRSS.EXE", 42), Some(Refusal::System));
        assert_eq!(refused(500, "lsass.exe", 42), Some(Refusal::Credentials));
        assert_eq!(refused(500, "notepad.exe", 42), None);
        assert_eq!(refused(500, "explorer.exe", 42), None);
    }

    #[test]
    fn space_need_covers_the_estimate_plus_a_margin() {
        assert_eq!(super::required_space(0), 16 * 1024 * 1024);
        let estimate = 100 * 1024 * 1024;
        let required = super::required_space(estimate);
        assert!(required > estimate);
        assert!(space_sufficient(required, estimate));
        assert!(!space_sufficient(required - 1, estimate));
        assert_eq!(super::required_space(u64::MAX), u64::MAX);
        assert!(!space_sufficient(u64::MAX - 1, u64::MAX));
    }

    /// A child of the test that has started and does nothing until it is
    /// ended: it waits for an answer to the prompt read here. While a process
    /// still starts, what it unmaps under a direct dump fails the dump with
    /// ERROR_PARTIAL_COPY.
    fn child() -> std::process::Child {
        use std::io::Read;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let mut child = std::process::Command::new(std::env::var("ComSpec").unwrap())
            .args(["/d", "/c", "set /p answer=?"])
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()
            .unwrap();
        let mut prompt = [0];
        let out = child.stdout.as_mut().unwrap();
        out.read_exact(&mut prompt).unwrap();
        assert_eq!(prompt, *b"?");
        child
    }

    fn handle_birth(raw: HANDLE) -> i64 {
        let (mut created, mut exited, mut kernel, mut user) = (
            FILETIME::default(),
            FILETIME::default(),
            FILETIME::default(),
            FILETIME::default(),
        );
        unsafe { GetProcessTimes(raw, &mut created, &mut exited, &mut kernel, &mut user) }.unwrap();
        ticks_to_unix_ms(filetime_ticks(created))
    }

    #[test]
    fn a_running_process_is_dumped_to_a_minidump_file() {
        let mut child = child();
        let birth = handle_birth(HANDLE(child.as_raw_handle()));
        let dir = std::env::temp_dir().join(format!("goodgood-dump-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let started = Instant::now();
        let mut calls = 0usize;
        let result = create_in(&dir, child.id(), birth, &mut |_progress| {
            calls += 1;
            true
        });
        let elapsed = started.elapsed();
        let still_running = child.try_wait().unwrap().is_none();
        let _ = child.kill();
        let _ = child.wait();
        let path = result.unwrap();
        assert!(still_running);
        assert!(calls > 0);
        assert_eq!(path.file_name().unwrap(), "cmd.DMP");
        let bytes = std::fs::read(&path).unwrap();
        assert_eq!(&bytes[..4], b"MDMP");
        assert!(bytes.len() > 16);
        eprintln!(
            "dumped {} bytes in {elapsed:?}",
            std::fs::metadata(&path).unwrap().len()
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_cancelled_dump_removes_its_partial_file() {
        let mut child = child();
        let birth = handle_birth(HANDLE(child.as_raw_handle()));
        let dir = std::env::temp_dir().join(format!("goodgood-dump-cancel-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut calls = 0usize;
        // Accept the initial estimate, then cancel during the write.
        let result = create_in(&dir, child.id(), birth, &mut |_progress| {
            calls += 1;
            calls <= 1
        });
        let _ = child.kill();
        let _ = child.wait();
        assert_eq!(result, Err(DumpError::Cancelled));
        assert!(calls >= 2, "the callback ran during the write");
        let leftovers: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .filter_map(Result::ok)
            .collect();
        assert!(leftovers.is_empty(), "{leftovers:?}");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn snapshots_are_freed_with_the_current_process_handle() {
        let mut child = child();
        let birth = handle_birth(HANDLE(child.as_raw_handle()));
        let process = open_instance(child.id(), birth, SNAPSHOT_ACCESS).unwrap();
        let mut raw = std::ptr::null_mut();
        assert_eq!(
            unsafe {
                super::PssCaptureSnapshot(
                    process.0,
                    super::SNAPSHOT_FLAGS,
                    super::CONTEXT_ALL,
                    &mut raw,
                )
            },
            ERROR_SUCCESS.0
        );
        assert!(!raw.is_null());
        assert_eq!(
            unsafe {
                super::PssFreeSnapshot(windows::Win32::System::Threading::GetCurrentProcess(), raw)
            },
            ERROR_SUCCESS.0
        );
        let _ = child.kill();
        let _ = child.wait();
    }

    #[test]
    fn a_process_is_dumped_directly_without_a_snapshot() {
        let mut child = child();
        let pid = child.id();
        let dir = std::env::temp_dir().join(format!("goodgood-dump-direct-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut file = reserve(&dir, "cmd.exe").unwrap();
        let path = file.path.clone();
        let birth = handle_birth(HANDLE(child.as_raw_handle()));
        let process = open_instance(pid, birth, DIRECT_ACCESS).unwrap();
        let result = {
            let _serial = DBGHELP
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            direct(
                writer().unwrap(),
                &process,
                pid,
                file.handle(),
                0,
                &mut |_| true,
            )
        };
        result.unwrap();
        file.keep().unwrap();
        drop(file);
        let _ = child.kill();
        let _ = child.wait();
        let bytes = std::fs::read(&path).unwrap();
        assert_eq!(&bytes[..4], b"MDMP");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn estimate_refuses_critical_processes_like_a_dump() {
        let own = std::process::id();
        assert_eq!(estimate(own, 0), Err(DumpError::OwnProcess));
        assert_eq!(estimate(0, 0), Err(DumpError::SystemProcess));
        let mut child = child();
        let birth = handle_birth(HANDLE(child.as_raw_handle()));
        assert!(estimate(child.id(), birth).is_ok());
        // The shared refusal rejects a critical process even when its image is
        // not one of the core system images.
        let refused = checked_target(child.id(), birth, own, |_| Ok(true));
        assert_eq!(refused.err(), Some(DumpError::SystemProcess));
        let allowed = checked_target(child.id(), birth, own, |_| Ok(false));
        assert!(allowed.is_ok());
        let _ = child.kill();
        let _ = child.wait();
    }

    #[test]
    fn an_instance_that_is_gone_is_not_dumped() {
        let mut child = child();
        let pid = child.id();
        let birth = handle_birth(HANDLE(child.as_raw_handle()));
        let dir = std::env::temp_dir();
        // A reused PID (or another instance) does not match the start time.
        assert_eq!(
            create_in(&dir, pid, birth + 1, &mut |_| true),
            Err(DumpError::NotFound)
        );
        let _ = child.kill();
        let _ = child.wait();
        assert!(matches!(
            create_in(&dir, 4, 0, &mut |_| true),
            Err(DumpError::SystemProcess)
        ));
        assert!(matches!(
            create_in(&dir, std::process::id(), 0, &mut |_| true),
            Err(DumpError::OwnProcess)
        ));
    }
}
