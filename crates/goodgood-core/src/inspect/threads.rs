//! The threads of one process. The scheduler's own list (`SystemProcessInformation`)
//! holds every thread of every process, the protected ones too, with state,
//! wait reason, priority and times, so none of it needs an open process. What
//! it lacks (the name a thread gave itself, and where its function starts) is
//! read from the thread when the thread can be opened, within a time budget.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use windows::Wdk::System::SystemInformation::SystemProcessInformation;
use windows::Wdk::System::Threading::{NtQueryInformationThread, ThreadQuerySetWin32StartAddress};
use windows::Win32::Foundation::{ERROR_ACCESS_DENIED, FILETIME, HANDLE, HLOCAL, LocalFree};
use windows::Win32::System::Memory::MEM_IMAGE;
use windows::Win32::System::Threading::{
    GetThreadDescription, GetThreadTimes, OpenThread, PROCESS_QUERY_INFORMATION,
    THREAD_QUERY_INFORMATION, THREAD_QUERY_LIMITED_INFORMATION,
};

use super::memory::{clean_text, mapped_file_name, query_region};
use super::model::{ThreadRow, ThreadState, Truncated, file_name, limit_rows, thread_state};
use super::{Access, MAX_THREAD_ROWS};
use crate::actions;
use crate::nt::{ProcessIter, SystemThreadInformation, query_system_information};
use crate::paths::PathResolver;
use crate::util::{AlignedBuf, OwnedHandle, filetime_ticks, ticks_to_unix_ms};

/// Threads whose name and start address are read, and how long that may take.
const MAX_ENRICHED_THREADS: usize = 2048;
const ENRICH_BUDGET: Duration = Duration::from_millis(150);

pub(super) struct ThreadsRead {
    pub rows: Vec<ThreadRow>,
    pub truncated: Option<Truncated>,
    /// The process had no threads left to list: it is exiting.
    pub partial: bool,
}

pub(super) fn read(pid: u32, create_time: i64) -> Result<ThreadsRead, Access> {
    if create_time < 0 {
        return Err(Access::Exited);
    }
    let mut buf = AlignedBuf::with_capacity(512 * 1024);
    query_system_information(SystemProcessInformation, &mut buf)
        .map_err(|_| Access::Unsupported)?;
    // The same identity check the process actions make: a PID that was reused
    // shows as an exit, never as the new process's threads.
    let entry = ProcessIter::new(&buf)
        .find(|entry| {
            entry.info.unique_process_id.0 as usize as u32 == pid
                && (create_time == 0 || ticks_to_unix_ms(entry.info.create_time) == create_time)
        })
        .ok_or(Access::Exited)?;
    let (mut rows, truncated) = limit_rows(
        entry
            .threads
            .iter()
            .map(|thread| row_from(thread, pid))
            .collect(),
        MAX_THREAD_ROWS,
    );
    enrich(&mut rows, entry.threads, pid, create_time);
    Ok(ThreadsRead {
        partial: entry.threads.is_empty(),
        rows,
        truncated,
    })
}

fn row_from(thread: &SystemThreadInformation, pid: u32) -> ThreadRow {
    let state = thread_state(thread.thread_state);
    let kernel_start = thread.start_address as usize as u64;
    ThreadRow {
        tid: thread.unique_thread.0 as usize as u32,
        state,
        wait_reason: (state == ThreadState::Waiting).then_some(thread.wait_reason),
        priority: thread.priority,
        base_priority: thread.base_priority,
        kernel_ms: ticks_to_ms(thread.kernel_time),
        user_ms: ticks_to_ms(thread.user_time),
        context_switches: thread.context_switches,
        created_at: ticks_to_unix_ms(thread.create_time),
        // The scheduler's start address of a user thread is the same loader
        // stub for all of them; only the System process's threads start at a
        // function of their own there.
        start_address: (pid == 4 && kernel_start != 0).then_some(kernel_start),
        start_module: None,
        start_offset: None,
        name: None,
    }
}

fn ticks_to_ms(ticks: i64) -> u64 {
    (ticks.max(0) / 10_000) as u64
}

/// Which image a start address is in. Looks the address up one at a time
/// (many threads start at the same few functions), so no map of the whole
/// address space is needed for the threads.
struct StartModules {
    process: Option<OwnedHandle>,
    resolver: PathResolver,
    /// Image allocation base to its file name.
    names: HashMap<u64, Option<String>>,
}

impl StartModules {
    fn find(&mut self, address: u64) -> (Option<String>, Option<u64>) {
        let Some(process) = &self.process else {
            return (None, None);
        };
        let Some(region) = query_region(process.0, address) else {
            return (None, None);
        };
        if region.Type != MEM_IMAGE {
            return (None, None);
        }
        let base = region.AllocationBase as usize as u64;
        let resolver = &self.resolver;
        let name = self
            .names
            .entry(base)
            .or_insert_with(|| {
                mapped_file_name(process.0, base, resolver).map(|path| file_name(&path).to_owned())
            })
            .clone();
        (name, address.checked_sub(base))
    }
}

/// Fills in names and start addresses of the first threads, as far as the
/// threads can be opened and the budget lasts. A thread that cannot be opened
/// (another user's, or a protected process's) keeps what the scheduler said.
fn enrich(rows: &mut [ThreadRow], threads: &[SystemThreadInformation], pid: u32, create_time: i64) {
    let deadline = Instant::now() + ENRICH_BUDGET;
    // The image lookups need the process open for query; System and Idle have none.
    let process = (pid > 4)
        .then(|| actions::open_instance_quiet(pid, create_time, PROCESS_QUERY_INFORMATION).ok())
        .flatten();
    let mut modules = StartModules {
        process,
        resolver: PathResolver::new(),
        names: HashMap::new(),
    };
    // Once a thread refuses a query-information open, the others of the same
    // process will: only the limited rights are asked from then on.
    let mut full_rights = true;
    for (row, thread) in rows.iter_mut().zip(threads).take(MAX_ENRICHED_THREADS) {
        if Instant::now() >= deadline {
            break;
        }
        let Some((handle, full)) = open_thread(row.tid, &mut full_rights) else {
            continue;
        };
        // A thread ID can be reused: only the thread that was listed is read.
        let mut created = FILETIME::default();
        let (mut exited, mut kernel, mut user) = Default::default();
        if unsafe { GetThreadTimes(handle.0, &mut created, &mut exited, &mut kernel, &mut user) }
            .is_err()
            || filetime_ticks(created) != thread.create_time
        {
            continue;
        }
        row.name = description(handle.0);
        if full && let Some(address) = win32_start_address(handle.0) {
            row.start_address = Some(address);
            (row.start_module, row.start_offset) = modules.find(address);
        }
    }
}

fn open_thread(tid: u32, full_rights: &mut bool) -> Option<(OwnedHandle, bool)> {
    if *full_rights {
        match unsafe {
            OpenThread(
                THREAD_QUERY_INFORMATION | THREAD_QUERY_LIMITED_INFORMATION,
                false,
                tid,
            )
        } {
            Ok(handle) => return Some((OwnedHandle(handle), true)),
            Err(error) if error.code() == ERROR_ACCESS_DENIED.to_hresult() => *full_rights = false,
            Err(_) => return None,
        }
    }
    unsafe { OpenThread(THREAD_QUERY_LIMITED_INFORMATION, false, tid) }
        .ok()
        .map(|handle| (OwnedHandle(handle), false))
}

/// The name a thread set with `SetThreadDescription`.
fn description(thread: HANDLE) -> Option<String> {
    let name = unsafe { GetThreadDescription(thread) }.ok()?;
    if name.is_null() {
        return None;
    }
    let text = unsafe { name.to_string() }.ok();
    unsafe {
        let _ = LocalFree(Some(HLOCAL(name.0.cast())));
    }
    text.map(clean_text).filter(|text| !text.is_empty())
}

/// The function the program gave `CreateThread`, where the system records it.
fn win32_start_address(thread: HANDLE) -> Option<u64> {
    let mut address = 0usize;
    let status = unsafe {
        NtQueryInformationThread(
            thread,
            ThreadQuerySetWin32StartAddress,
            (&mut address as *mut usize).cast(),
            std::mem::size_of::<usize>() as u32,
            std::ptr::null_mut(),
        )
    };
    (status.0 >= 0 && address != 0).then_some(address as u64)
}
