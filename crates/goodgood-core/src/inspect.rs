//! On-demand inspection of one process: its threads, handles, modules and
//! memory map. Nothing here runs while sampling; the interface asks for one
//! tab at a time while its dialog is open.
//!
//! It runs with GoodGood's own rights and treats a refusal as an answer, not
//! an error: a protected or elevated process shows as unreadable. It never
//! changes the process, asks for no more than `PROCESS_QUERY_INFORMATION`,
//! never reads the process's memory (`PROCESS_VM_READ`), and never duplicates
//! or names a handle (`NtQueryObject` on a foreign handle can block for good;
//! see `handles.rs`). The process is named by PID and start time, so a PID
//! that was reused is reported as exited.

mod env;
mod handles;
mod memory;
pub mod model;
mod threads;

use std::time::{Instant, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use windows::Wdk::System::Threading::{NtQueryInformationProcess, ProcessProtectionInformation};
use windows::Win32::Foundation::HANDLE;
use windows::Win32::System::Threading::{
    GetExitCodeProcess, OpenProcess, PROCESS_ACCESS_RIGHTS, PROCESS_QUERY_INFORMATION,
    PROCESS_QUERY_LIMITED_INFORMATION,
};

use crate::actions::{self, ActionError};
use crate::util::OwnedHandle;
use model::{
    Allocation, ConnectionRow, EnvRow, HandleRow, MemoryTotals, ModuleRow, ThreadRow, Truncated,
    TypeCount, limit_rows,
};

/// Rows each list is cut to, so that a process with a runaway handle or
/// thread count cannot stall the interface that shows them.
pub const MAX_THREAD_ROWS: usize = 10_000;
pub const MAX_HANDLE_ROWS: usize = 10_000;
pub const MAX_ALLOCATION_ROWS: usize = 20_000;
pub const MAX_MODULES: usize = 4_096;
pub const MAX_ENV_VARS: usize = 4_096;
pub const MAX_CONNECTION_ROWS: usize = 4_096;

/// What to inspect.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum InspectKind {
    Threads,
    Handles,
    Modules,
    Memory,
    Environment,
    Connections,
}

impl InspectKind {
    pub fn parse(name: &str) -> Option<Self> {
        match name {
            "threads" => Some(Self::Threads),
            "handles" => Some(Self::Handles),
            "modules" => Some(Self::Modules),
            "memory" => Some(Self::Memory),
            "environment" => Some(Self::Environment),
            "connections" => Some(Self::Connections),
            _ => None,
        }
    }

    pub fn key(self) -> &'static str {
        match self {
            Self::Threads => "threads",
            Self::Handles => "handles",
            Self::Modules => "modules",
            Self::Memory => "memory",
            Self::Environment => "environment",
            Self::Connections => "connections",
        }
    }
}

/// How far the process could be read. `Denied` and `Protected` are ordinary
/// states, not failures: a standard user cannot open an elevated process, and
/// no user can open a protected one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Access {
    Ok,
    /// The system refused the open (elevated, another user's, or guarded by
    /// security software).
    Denied,
    /// A protected process (PPL or protected): only the scheduler's thread
    /// list can be read.
    Protected,
    /// The process is gone, or the PID now belongs to another process.
    Exited,
    /// This build or this Windows cannot read it.
    Unsupported,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum Body {
    None,
    Threads {
        rows: Vec<ThreadRow>,
    },
    #[serde(rename_all = "camelCase")]
    Handles {
        /// How many handles the process has, also those cut from `rows`.
        total: u64,
        by_type: Vec<TypeCount>,
        rows: Vec<HandleRow>,
    },
    Modules {
        rows: Vec<ModuleRow>,
    },
    Memory {
        totals: MemoryTotals,
        allocations: Vec<Allocation>,
    },
    Environment {
        rows: Vec<EnvRow>,
    },
    Connections {
        rows: Vec<ConnectionRow>,
        /// False when one of the system socket tables could not be read.
        complete: bool,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InspectReply {
    pub pid: u32,
    pub create_time: i64,
    pub kind: InspectKind,
    pub access: Access,
    /// The list is not complete: the read was cut by a limit or a time
    /// budget, or the process ended while it was read.
    pub partial: bool,
    pub truncated: Option<Truncated>,
    pub elapsed_ms: u32,
    /// When the read finished, in Unix ms.
    pub read_at: i64,
    pub body: Body,
}

impl InspectReply {
    fn new(pid: u32, create_time: i64, kind: InspectKind) -> Self {
        Self {
            pid,
            create_time,
            kind,
            access: Access::Ok,
            partial: false,
            truncated: None,
            elapsed_ms: 0,
            read_at: 0,
            body: Body::None,
        }
    }

    fn refused(mut self, access: Access) -> Self {
        self.access = access;
        self
    }
}

/// Reads one tab of the process `pid` started at `create_time` (Unix ms; 0
/// skips the identity check). An unknown `kind` is `Unsupported`.
pub fn inspect(pid: u32, create_time: i64, kind: &str) -> InspectReply {
    let started = Instant::now();
    let Some(kind) = InspectKind::parse(kind) else {
        return InspectReply::new(pid, create_time, InspectKind::Threads)
            .refused(Access::Unsupported);
    };
    let mut reply = InspectReply::new(pid, create_time, kind);
    match kind {
        InspectKind::Threads => match threads::read(pid, create_time) {
            Ok(read) => {
                reply.partial = read.partial;
                reply.truncated = read.truncated;
                reply.body = Body::Threads { rows: read.rows };
            }
            Err(access) => reply.access = access,
        },
        InspectKind::Environment => match env::read(pid, create_time) {
            Ok(read) => {
                reply.partial = read.partial;
                reply.truncated = read.truncated;
                reply.body = Body::Environment { rows: read.rows };
            }
            Err(access) => reply.access = access,
        },
        InspectKind::Handles | InspectKind::Modules | InspectKind::Memory => {
            match open(pid, create_time) {
                Ok(process) => read_process(&mut reply, process.0),
                Err(access) => reply.access = access,
            }
        }
        InspectKind::Connections => read_connections(&mut reply, pid, create_time),
    }
    reply.elapsed_ms = started.elapsed().as_millis().min(u32::MAX as u128) as u32;
    reply.read_at = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_millis() as i64);
    reply
}

fn read_process(reply: &mut InspectReply, process: HANDLE) {
    let result = match reply.kind {
        InspectKind::Handles => handles::read(process).map(|read| {
            reply.partial = read.partial;
            reply.truncated = read.truncated;
            Body::Handles {
                total: read.total,
                by_type: read.by_type,
                rows: read.rows,
            }
        }),
        InspectKind::Modules => memory::read_modules(process).map(|read| {
            reply.partial = read.partial;
            reply.truncated = read.truncated;
            Body::Modules { rows: read.rows }
        }),
        InspectKind::Memory => memory::read_memory(process).map(|read| {
            reply.partial = read.partial;
            reply.truncated = read.truncated;
            Body::Memory {
                totals: read.totals,
                allocations: read.allocations,
            }
        }),
        InspectKind::Threads | InspectKind::Environment | InspectKind::Connections => return,
    };
    match result {
        Ok(body) => reply.body = body,
        Err(access) => reply.access = access,
    }
}

/// The process's sockets come from the system socket tables, which are
/// readable with GoodGood's own rights. The process handle only confirms the
/// instance still exists; a refused or protected handle still allows the
/// socket rows to be shown by PID. A table that cannot be read is reported as
/// an incomplete body, not a failure of the whole tab.
fn read_connections(reply: &mut InspectReply, pid: u32, create_time: i64) {
    if matches!(
        open_with(pid, create_time, PROCESS_QUERY_LIMITED_INFORMATION),
        Err(Access::Exited)
    ) {
        reply.access = Access::Exited;
        return;
    }
    let Some(connections) = crate::connections::list_all_tables() else {
        reply.body = Body::Connections {
            rows: Vec::new(),
            complete: false,
        };
        return;
    };
    let rows = connections
        .into_iter()
        .filter(|connection| connection.pid == pid)
        .map(|connection| ConnectionRow {
            protocol: connection.protocol.to_owned(),
            ipv6: connection.ipv6,
            direction: connection.direction.to_owned(),
            state: connection.state.map(str::to_owned),
            local_address: connection.local_address,
            local_port: connection.local_port,
            remote_address: connection.remote_address,
            remote_port: connection.remote_port,
            service: connection.service.map(str::to_owned),
            pid: connection.pid,
        })
        .collect();
    let (rows, truncated) = limit_rows(rows, MAX_CONNECTION_ROWS);
    reply.truncated = truncated;
    reply.partial |= truncated.is_some();
    reply.body = Body::Connections {
        rows,
        complete: true,
    };
}

/// Opens the process instance for query, quietly (a refusal is an answer).
fn open(pid: u32, create_time: i64) -> Result<OwnedHandle, Access> {
    open_with(pid, create_time, PROCESS_QUERY_INFORMATION)
}

/// Opens the process instance with `access`, quietly; a refusal is an answer.
pub(super) fn open_with(
    pid: u32,
    create_time: i64,
    access: PROCESS_ACCESS_RIGHTS,
) -> Result<OwnedHandle, Access> {
    // The Idle process is not a process that can be opened.
    if pid == 0 {
        return Err(Access::Protected);
    }
    match actions::open_instance_quiet(pid, create_time, access) {
        Ok(handle) if has_exited(handle.0) => Err(Access::Exited),
        Ok(handle) => Ok(handle),
        Err(ActionError::NotFound) => Err(Access::Exited),
        Err(ActionError::AccessDenied) if is_protected(pid) => Err(Access::Protected),
        Err(_) => Err(Access::Denied),
    }
}

/// Whether the process has ended while something still holds it open.
fn has_exited(process: HANDLE) -> bool {
    const STILL_ACTIVE: u32 = 259;
    let mut code = 0u32;
    unsafe { GetExitCodeProcess(process, &mut code) }.is_ok() && code != STILL_ACTIVE
}

/// Whether the process is a protected one (`PS_PROTECTION` type other than none),
/// which a limited-query handle can still tell.
fn is_protected(pid: u32) -> bool {
    let Ok(handle) = (unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }) else {
        return false;
    };
    let handle = OwnedHandle(handle);
    let mut level = 0u8;
    let status = unsafe {
        NtQueryInformationProcess(
            handle.0,
            ProcessProtectionInformation,
            (&mut level as *mut u8).cast(),
            1,
            std::ptr::null_mut(),
        )
    };
    // The low three bits are the protection type.
    status.0 >= 0 && level & 0x7 != 0
}

#[cfg(test)]
mod tests {
    use super::model::{MemoryKind, ThreadState};
    use super::{Access, Body, InspectKind, InspectReply, inspect};
    use windows::Win32::Foundation::HANDLE;
    use windows::Win32::System::Memory::{
        MEM_COMMIT, MEM_RELEASE, MEM_RESERVE, PAGE_READWRITE, VirtualAlloc, VirtualFree,
    };
    use windows::Win32::System::Threading::{
        GetCurrentProcessId, GetCurrentThread, GetCurrentThreadId, GetProcessTimes,
        SetThreadDescription,
    };
    use windows::core::HSTRING;

    fn own(kind: &str) -> InspectReply {
        inspect(unsafe { GetCurrentProcessId() }, 0, kind)
    }

    #[test]
    fn kinds_parse_by_their_keys_and_nothing_else() {
        for kind in [
            InspectKind::Threads,
            InspectKind::Handles,
            InspectKind::Modules,
            InspectKind::Memory,
            InspectKind::Environment,
            InspectKind::Connections,
        ] {
            assert_eq!(InspectKind::parse(kind.key()), Some(kind));
        }
        assert_eq!(InspectKind::parse(""), None);
        assert_eq!(InspectKind::parse("Threads"), None);
        assert_eq!(InspectKind::parse("wait-chain"), None);
        assert_eq!(
            inspect(unsafe { GetCurrentProcessId() }, 0, "wait-chain").access,
            Access::Unsupported
        );
    }

    #[test]
    fn replies_serialize_with_their_body_tagged_and_read_back() {
        let reply = own("threads");
        let json = serde_json::to_value(&reply).unwrap();
        assert_eq!(json["body"]["type"], "threads");
        assert_eq!(json["kind"], "threads");
        assert_eq!(json["access"], "ok");
        let back: InspectReply = serde_json::from_value(json).unwrap();
        assert_eq!(back, reply);
        let refused = InspectReply::new(1, 0, InspectKind::Handles).refused(Access::Protected);
        let json = serde_json::to_value(&refused).unwrap();
        assert_eq!(json["body"]["type"], "none");
        assert_eq!(json["access"], "protected");
    }

    #[test]
    fn own_threads_include_a_named_thread() {
        // Each worker names itself, reports its ID and then blocks on its own
        // channel, so that it is waiting when the threads are listed.
        let (tx, rx) = std::sync::mpsc::channel();
        let (release, workers): (Vec<_>, Vec<_>) = (0..3)
            .map(|n| {
                let tx = tx.clone();
                let (go, wait) = std::sync::mpsc::channel::<()>();
                let worker = std::thread::spawn(move || {
                    let name = HSTRING::from(format!("gg-inspect-{n}"));
                    unsafe { SetThreadDescription(GetCurrentThread(), &name) }.unwrap();
                    tx.send(unsafe { GetCurrentThreadId() }).unwrap();
                    let _ = wait.recv();
                });
                (go, worker)
            })
            .unzip();
        let mut ids: Vec<u32> = (0..3).map(|_| rx.recv().unwrap()).collect();
        // The ID is sent a moment before the worker blocks.
        std::thread::sleep(std::time::Duration::from_millis(100));
        let reply = own("threads");
        drop(release);
        for worker in workers {
            worker.join().unwrap();
        }
        assert_eq!(reply.access, Access::Ok);
        let Body::Threads { rows } = &reply.body else {
            panic!("a thread list");
        };
        ids.sort();
        for tid in &ids {
            let row = rows.iter().find(|row| row.tid == *tid).expect("listed");
            assert_eq!(row.state, ThreadState::Waiting);
            assert!(row.wait_reason.is_some());
            assert!(
                row.name
                    .as_deref()
                    .is_some_and(|name| name.starts_with("gg-inspect-"))
            );
            assert!(row.start_address.is_some());
        }
        assert!(
            rows.iter().any(|row| row.start_module.is_some()),
            "some start address lies in an image"
        );
    }

    #[test]
    fn own_handles_count_the_events_just_made() {
        use windows::Win32::System::Threading::CreateEventW;
        let before = handle_count("Event");
        let events: Vec<_> = (0..5)
            .map(|_| unsafe { CreateEventW(None, false, false, None) }.unwrap())
            .collect();
        let after = handle_count("Event");
        for event in events {
            unsafe { windows::Win32::Foundation::CloseHandle(event).unwrap() };
        }
        assert!(after >= before + 5, "{before} -> {after}");
    }

    fn handle_count(type_name: &str) -> u64 {
        let reply = own("handles");
        assert_eq!(reply.access, Access::Ok);
        let Body::Handles {
            total,
            by_type,
            rows,
        } = reply.body
        else {
            panic!("a handle list");
        };
        assert!(total >= rows.len() as u64);
        by_type
            .iter()
            .find(|entry| entry.type_name == type_name)
            .map_or(0, |entry| entry.count)
    }

    #[test]
    fn own_memory_shows_a_fresh_allocation_exactly() {
        let page = 4096usize;
        let base = unsafe { VirtualAlloc(None, 4 * page, MEM_RESERVE, PAGE_READWRITE) };
        assert!(!base.is_null());
        let committed = unsafe { VirtualAlloc(Some(base), 3 * page, MEM_COMMIT, PAGE_READWRITE) };
        assert_eq!(committed, base);
        let reply = own("memory");
        unsafe { VirtualFree(base, 0, MEM_RELEASE).unwrap() };
        assert_eq!(reply.access, Access::Ok);
        let Body::Memory {
            totals,
            allocations,
        } = &reply.body
        else {
            panic!("a memory map");
        };
        let found = allocations
            .iter()
            .find(|allocation| allocation.base == base as usize as u64)
            .expect("the allocation is listed");
        assert_eq!(found.kind, MemoryKind::Private);
        assert_eq!(found.committed, 3 * page as u64);
        assert_eq!(found.reserved, page as u64);
        assert_eq!(found.size, 4 * page as u64);
        assert_eq!(found.regions, 2);
        assert_eq!(found.protect, 0x04);
        assert!(totals.private.committed >= 3 * page as u64);
        assert!(totals.image.allocations > 0);
    }

    #[test]
    fn own_environment_block_lists_this_process_variables() {
        let reply = own("environment");
        assert_eq!(reply.access, Access::Ok);
        let Body::Environment { rows } = &reply.body else {
            panic!("an environment list");
        };
        let path = rows
            .iter()
            .find(|row| row.key.eq_ignore_ascii_case("Path"))
            .or_else(|| rows.iter().find(|row| row.key.eq_ignore_ascii_case("PATH")));
        let path = path.expect("PATH is listed");
        let expected = std::env::var_os("Path")
            .or_else(|| std::env::var_os("PATH"))
            .unwrap_or_default();
        assert_eq!(std::ffi::OsString::from(&path.value), expected);
        let serialized = serde_json::to_value(&reply).unwrap();
        assert_eq!(serialized["body"]["type"], "environment");
        assert_eq!(serialized["kind"], "environment");
    }

    #[test]
    fn own_connections_read_the_process_socket_table() {
        let reply = own("connections");
        assert_eq!(reply.access, Access::Ok);
        let Body::Connections { rows, complete } = reply.body else {
            panic!("a connection list");
        };
        assert!(complete);
        let me = unsafe { GetCurrentProcessId() };
        assert!(rows.iter().all(|row| row.pid == me));
        let serialized = serde_json::to_value(&InspectReply {
            pid: 1,
            create_time: 0,
            kind: InspectKind::Connections,
            access: Access::Ok,
            partial: false,
            truncated: None,
            elapsed_ms: 0,
            read_at: 0,
            body: Body::Connections {
                rows: Vec::new(),
                complete: false,
            },
        })
        .unwrap();
        assert_eq!(serialized["body"]["type"], "connections");
        assert_eq!(serialized["body"]["complete"], false);
    }

    #[test]
    fn own_modules_include_the_system_libraries_at_their_real_base() {
        use windows::Win32::System::LibraryLoader::GetModuleHandleW;
        let reply = own("modules");
        assert_eq!(reply.access, Access::Ok);
        let Body::Modules { rows } = &reply.body else {
            panic!("a module list");
        };
        for library in ["ntdll.dll", "kernel32.dll"] {
            let module = unsafe { GetModuleHandleW(&HSTRING::from(library)) }.unwrap();
            let row = rows
                .iter()
                .find(|row| {
                    row.name
                        .as_deref()
                        .is_some_and(|name| name.eq_ignore_ascii_case(library))
                })
                .unwrap_or_else(|| panic!("{library} is listed"));
            assert_eq!(row.base, module.0 as usize as u64);
            assert!(row.size > 0);
            assert!(row.path.as_deref().is_some_and(|path| path.contains('\\')));
        }
        let exe = std::env::current_exe().unwrap();
        let exe_name = exe.file_name().unwrap().to_string_lossy().to_lowercase();
        assert!(
            rows.iter().any(|row| row
                .name
                .as_deref()
                .is_some_and(|name| name.to_lowercase() == exe_name)),
            "the test program itself is listed"
        );
    }

    #[test]
    fn the_system_process_lists_threads_but_not_its_handles_or_memory() {
        let threads = inspect(4, 0, "threads");
        assert_eq!(threads.access, Access::Ok);
        let Body::Threads { rows } = &threads.body else {
            panic!("a thread list");
        };
        assert!(!rows.is_empty());
        for kind in ["handles", "modules", "memory"] {
            let reply = inspect(4, 0, kind);
            assert!(
                matches!(reply.access, Access::Protected | Access::Denied),
                "{kind}: {:?}",
                reply.access
            );
            assert_eq!(reply.body, Body::None);
        }
    }

    #[test]
    fn the_idle_process_is_not_openable() {
        assert_eq!(inspect(0, 0, "memory").access, Access::Protected);
        assert_eq!(inspect(0, 0, "handles").access, Access::Protected);
    }

    #[test]
    fn an_unidentified_or_reused_instance_is_exited() {
        let me = unsafe { GetCurrentProcessId() };
        // A negative start time is an identity still being resolved.
        for kind in [
            "threads",
            "handles",
            "modules",
            "memory",
            "environment",
            "connections",
        ] {
            assert_eq!(inspect(me, -1, kind).access, Access::Exited, "{kind}");
            // A start time that is not this process's: a reused PID.
            assert_eq!(inspect(me, 1, kind).access, Access::Exited, "{kind}");
        }
    }

    #[test]
    fn a_finished_child_is_exited() {
        use std::os::windows::process::CommandExt;
        let mut child = std::process::Command::new("cmd.exe")
            .args(["/c", "exit"])
            .creation_flags(0x0800_0000)
            .spawn()
            .unwrap();
        let pid = child.id();
        let created = {
            use std::os::windows::io::AsRawHandle;
            let (mut created, mut exited, mut kernel, mut user) = Default::default();
            unsafe {
                GetProcessTimes(
                    HANDLE(child.as_raw_handle()),
                    &mut created,
                    &mut exited,
                    &mut kernel,
                    &mut user,
                )
            }
            .unwrap();
            crate::util::ticks_to_unix_ms(crate::util::filetime_ticks(created))
        };
        child.wait().unwrap();
        // Give the process table a moment to drop the record of the child.
        for _ in 0..50 {
            if inspect(pid, created, "threads").access == Access::Exited {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        for kind in [
            "threads",
            "handles",
            "modules",
            "memory",
            "environment",
            "connections",
        ] {
            assert_eq!(inspect(pid, created, kind).access, Access::Exited, "{kind}");
        }
    }
}
