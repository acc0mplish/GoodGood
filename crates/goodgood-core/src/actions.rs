//! Operations that change process state.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use std::sync::{Mutex, OnceLock};
use windows::Wdk::System::Threading::{NtQueryInformationProcess, ProcessIoPriority};
use windows::Win32::Foundation::{
    ERROR_ACCESS_DENIED, ERROR_INVALID_PARAMETER, FILETIME, HANDLE, STATUS_ACCESS_DENIED,
    WAIT_OBJECT_0,
};
use windows::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_CPU_RATE_CONTROL_ENABLE,
    JOB_OBJECT_CPU_RATE_CONTROL_HARD_CAP, JOBOBJECT_CPU_RATE_CONTROL_INFORMATION,
    JOBOBJECT_CPU_RATE_CONTROL_INFORMATION_0, JobObjectCpuRateControlInformation,
    SetInformationJobObject,
};
use windows::Win32::System::Threading::{
    ABOVE_NORMAL_PRIORITY_CLASS, BELOW_NORMAL_PRIORITY_CLASS, GetActiveProcessorGroupCount,
    GetCurrentProcessId, GetPriorityClass, GetProcessAffinityMask, GetProcessGroupAffinity,
    GetProcessInformation, GetProcessTimes, HIGH_PRIORITY_CLASS, IDLE_PRIORITY_CLASS,
    IsProcessCritical, MEMORY_PRIORITY, MEMORY_PRIORITY_INFORMATION, NORMAL_PRIORITY_CLASS,
    OpenProcess, PROCESS_ACCESS_RIGHTS, PROCESS_CREATION_FLAGS,
    PROCESS_POWER_THROTTLING_CURRENT_VERSION, PROCESS_POWER_THROTTLING_EXECUTION_SPEED,
    PROCESS_POWER_THROTTLING_STATE, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SET_INFORMATION,
    PROCESS_SET_QUOTA, PROCESS_SUSPEND_RESUME, PROCESS_SYNCHRONIZE, PROCESS_TERMINATE,
    ProcessMemoryPriority, ProcessPowerThrottling, REALTIME_PRIORITY_CLASS, SetPriorityClass,
    SetProcessAffinityMask, SetProcessInformation, TerminateProcess, WaitForSingleObject,
};
use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};

use crate::process::list_lineage;
use crate::util::{OwnedHandle, filetime_ticks, ticks_to_unix_ms};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", content = "message", rename_all = "camelCase")]
pub enum ActionError {
    /// Needs administrator rights (or the target is protected).
    AccessDenied,
    /// The process has already exited (or its PID was reused).
    NotFound,
    /// Terminating it would crash the system; requires explicit confirmation.
    Critical,
    /// The safety check failed; this never permits termination, including force.
    CriticalityUnknown,
    /// Refused: the System process, Idle, or GoodGood itself.
    Refused,
    /// Denied to GoodGood's own rights, which acted because the privileged
    /// service speaks another protocol and refused it: updating the service
    /// lets it act again. Only the host reports it; the service never sends it.
    ServiceOutdated,
    /// Resuming could not be confirmed: every thread is still suspended
    /// (another tool suspended the process more than once, so it needs
    /// another resume), or the thread states could not be read.
    StillSuspended,
    /// The process runs in a processor group other than the one the rule
    /// names, or the rule's processors do not exist on this CPU. Rules count
    /// it apart from failures; nothing is changed.
    Unsupported,
    Os(String),
}

impl From<windows::core::Error> for ActionError {
    fn from(e: windows::core::Error) -> Self {
        if e.code() == ERROR_ACCESS_DENIED.to_hresult() {
            ActionError::AccessDenied
        } else if e.code() == ERROR_INVALID_PARAMETER.to_hresult() {
            ActionError::NotFound
        } else {
            ActionError::Os(e.to_string())
        }
    }
}

impl ActionError {
    pub fn diagnostic(&self) -> std::borrow::Cow<'static, str> {
        match self {
            Self::AccessDenied => "access denied".into(),
            Self::NotFound => "target exited or identity changed".into(),
            Self::Critical => "critical process requires confirmation".into(),
            Self::CriticalityUnknown => "process criticality could not be checked".into(),
            Self::Refused => "operation refused by policy".into(),
            Self::ServiceOutdated => "privileged service protocol incompatible".into(),
            Self::StillSuspended => "threads remain suspended or unreadable after resume".into(),
            Self::Unsupported => "processor set not supported for this process".into(),
            Self::Os(message) => crate::diagnostics::failure(message),
        }
    }
}

/// Opens the process instance identified by `pid` + `create_time` (Unix ms;
/// 0 skips the identity check), so a reused PID is never acted on.
pub(crate) fn open_instance(
    pid: u32,
    create_time: i64,
    access: PROCESS_ACCESS_RIGHTS,
) -> Result<OwnedHandle, ActionError> {
    open_instance_with(pid, create_time, access, true)
}

/// `open_instance` for read-only inspection, where a refused open is an
/// ordinary answer (protected and elevated processes) and is not logged.
pub(crate) fn open_instance_quiet(
    pid: u32,
    create_time: i64,
    access: PROCESS_ACCESS_RIGHTS,
) -> Result<OwnedHandle, ActionError> {
    open_instance_with(pid, create_time, access, false)
}

fn open_instance_with(
    pid: u32,
    create_time: i64,
    access: PROCESS_ACCESS_RIGHTS,
    log: bool,
) -> Result<OwnedHandle, ActionError> {
    // Negative creation times represent identities still being resolved.
    if create_time < 0 {
        return Err(ActionError::NotFound);
    }
    let handle = unsafe { OpenProcess(access | PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }
        .inspect_err(|error| {
            if log {
                crate::diagnostics::warn(
                    "process action OpenProcess",
                    format!(
                        "{}; pid={pid}; access=0x{:08x}",
                        crate::diagnostics::code(error.code().0 as u32),
                        (access | PROCESS_QUERY_LIMITED_INFORMATION).0
                    ),
                )
            }
        })?;
    let handle = OwnedHandle(handle);
    if create_time != 0 {
        let (mut created, mut exited, mut kernel, mut user) = Default::default();
        unsafe { GetProcessTimes(handle.0, &mut created, &mut exited, &mut kernel, &mut user) }
            .inspect_err(|error| {
                if log {
                    crate::diagnostics::windows_failure("process action GetProcessTimes", error)
                }
            })?;
        let created: FILETIME = created;
        if ticks_to_unix_ms(filetime_ticks(created)) != create_time {
            return Err(ActionError::NotFound);
        }
    }
    Ok(handle)
}

/// The verified identity of one process instance: its path as Windows
/// reports it, and whether its token is elevated (None when the token could
/// not be read).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProcessIdentity {
    pub pid: u32,
    pub create_time: i64,
    pub path: String,
    pub elevated: Option<bool>,
}

/// Opens an instance by `pid` + `create_time` (Unix ms; 0 skips the identity
/// check) for query rights only and reports its executable path and elevation.
/// Used by the AI bridge to check a target again before acting on it.
pub fn process_identity(pid: u32, create_time: i64) -> Result<ProcessIdentity, ActionError> {
    use windows::Win32::System::Threading::{PROCESS_NAME_WIN32, QueryFullProcessImageNameW};
    use windows::core::PWSTR;
    let handle = open_instance_quiet(pid, create_time, PROCESS_QUERY_LIMITED_INFORMATION)?;
    let mut buffer = vec![0u16; 32768];
    let mut length = buffer.len() as u32;
    unsafe {
        QueryFullProcessImageNameW(
            handle.0,
            PROCESS_NAME_WIN32,
            PWSTR(buffer.as_mut_ptr()),
            &mut length,
        )
    }?;
    let path = String::from_utf16_lossy(&buffer[..length as usize]);
    Ok(ProcessIdentity {
        pid,
        create_time,
        path,
        elevated: crate::details::elevated(handle.0),
    })
}

/// Terminates the process instance identified by `pid` + `create_time`
/// (Unix ms; 0 skips the identity check).
pub fn terminate(pid: u32, create_time: i64, allow_critical: bool) -> Result<(), ActionError> {
    if pid == 0 || pid == 4 || pid == unsafe { GetCurrentProcessId() } {
        return Err(ActionError::Refused);
    }
    let handle = open_instance(pid, create_time, PROCESS_TERMINATE)?;
    permit_termination(criticality(&handle), allow_critical)?;
    unsafe { TerminateProcess(handle.0, 1) }?;
    Ok(())
}

/// Image names the foreground-kill hotkey never terminates: Windows' core
/// processes, the Windows shell and desktop compositor, and GoodGood itself.
pub fn protected_image(name: &str) -> bool {
    let name = name.to_lowercase();
    matches!(
        name.as_str(),
        "system"
            | "system idle process"
            | "idle"
            | "registry"
            | "memory compression"
            | "secure system"
            | "smss.exe"
            | "csrss.exe"
            | "wininit.exe"
            | "winlogon.exe"
            | "services.exe"
            | "lsass.exe"
            | "lsaiso.exe"
            | "lsm.exe"
            | "fontdrvhost.exe"
            | "dwm.exe"
            | "explorer.exe"
    ) || name.starts_with("goodgood")
}

/// The outcome of forcing the foreground window's process to exit.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "outcome", rename_all = "camelCase")]
pub enum ForegroundKill {
    Killed {
        name: String,
    },
    /// A protected image, a critical process or GoodGood itself.
    Protected {
        name: String,
    },
    AccessDenied {
        name: String,
    },
    NotFound {
        name: String,
    },
    Failed {
        name: String,
    },
    NoWindow,
}

fn creation_time(handle: &OwnedHandle) -> Option<i64> {
    let (mut created, mut exited, mut kernel, mut user) = Default::default();
    unsafe { GetProcessTimes(handle.0, &mut created, &mut exited, &mut kernel, &mut user) }.ok()?;
    let created: FILETIME = created;
    Some(ticks_to_unix_ms(filetime_ticks(created)))
}

fn foreground_pid() -> Option<u32> {
    let hwnd = unsafe { GetForegroundWindow() };
    if hwnd.0.is_null() {
        return None;
    }
    let mut pid = 0u32;
    unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
    (pid != 0).then_some(pid)
}

/// Terminates the process owning the foreground window, unless it is on the
/// protected list, critical to Windows, or GoodGood itself.
pub fn kill_foreground_process() -> ForegroundKill {
    let Some(pid) = foreground_pid() else {
        return ForegroundKill::NoWindow;
    };
    let current = unsafe { GetCurrentProcessId() };
    let handle = match open_instance_quiet(pid, 0, PROCESS_QUERY_LIMITED_INFORMATION) {
        Ok(handle) => handle,
        Err(ActionError::AccessDenied) => {
            return ForegroundKill::AccessDenied {
                name: process_name_for(pid),
            };
        }
        Err(ActionError::NotFound) => {
            return ForegroundKill::NotFound {
                name: process_name_for(pid),
            };
        }
        Err(_) => {
            return ForegroundKill::Failed {
                name: process_name_for(pid),
            };
        }
    };
    let name = image_name(handle.0).unwrap_or_else(|_| process_name_for(pid));
    let created = creation_time(&handle).unwrap_or(0);
    if pid == current || pid == 4 || protected_image(&name) {
        return ForegroundKill::Protected { name };
    }
    match terminate(pid, created, false) {
        Ok(()) => ForegroundKill::Killed { name },
        Err(ActionError::AccessDenied) => ForegroundKill::AccessDenied { name },
        Err(ActionError::Critical | ActionError::CriticalityUnknown | ActionError::Refused) => {
            ForegroundKill::Protected { name }
        }
        Err(ActionError::NotFound) => ForegroundKill::NotFound { name },
        Err(_) => ForegroundKill::Failed { name },
    }
}

/// Best-effort name for a process we could not open (such as an elevated app
/// when GoodGood is standard); empty when the sampled list does not know it.
fn process_name_for(pid: u32) -> String {
    open_instance_quiet(pid, 0, PROCESS_QUERY_LIMITED_INFORMATION)
        .ok()
        .and_then(|handle| image_name(handle.0).ok())
        .unwrap_or_default()
}

/// Ends process instances (`pid`, `create_time`) and waits up to `wait` for
/// them to be gone; returns how many were ended. Each is raised to high
/// priority first: a process ended while starved of CPU (an idle-priority
/// WebView2 renderer on a busy machine, say) took half a minute to finish
/// exiting, keeping its files open all along; raised, about 0.1 s.
pub fn end_and_wait(targets: &[(u32, i64)], wait: Duration) -> usize {
    let me = unsafe { GetCurrentProcessId() };
    let access = PROCESS_TERMINATE | PROCESS_SET_INFORMATION | PROCESS_SYNCHRONIZE;
    let ended: Vec<OwnedHandle> = targets
        .iter()
        .filter(|&&(pid, _)| pid != 0 && pid != 4 && pid != me)
        .filter_map(|&(pid, create_time)| {
            let handle = open_instance(pid, create_time, access).ok()?;
            permit_termination(criticality(&handle), false).ok()?;
            let _ = unsafe { SetPriorityClass(handle.0, HIGH_PRIORITY_CLASS) };
            unsafe { TerminateProcess(handle.0, 1) }.ok()?;
            Some(handle)
        })
        .collect();
    let deadline = Instant::now() + wait;
    for handle in &ended {
        let left = deadline.saturating_duration_since(Instant::now());
        unsafe { WaitForSingleObject(handle.0, left.as_millis() as u32) };
    }
    ended.len()
}

/// Query the same instance handle used for termination. IsProcessCritical
/// requires only QUERY_LIMITED_INFORMATION, which open_instance already has.
/// A denied or failed check is distinct from a successful negative answer.
pub(crate) fn criticality(handle: &OwnedHandle) -> Result<bool, ActionError> {
    let mut critical = windows::core::BOOL::default();
    unsafe { IsProcessCritical(handle.0, &mut critical) }
        .inspect_err(|error| {
            crate::diagnostics::windows_failure("process action IsProcessCritical", error)
        })
        .map_err(|_| ActionError::CriticalityUnknown)?;
    Ok(critical.as_bool())
}

fn permit_termination(critical: Result<bool, ActionError>, allow: bool) -> Result<(), ActionError> {
    match critical? {
        true if !allow => Err(ActionError::Critical),
        _ => Ok(()),
    }
}

/// A process priority class.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Priority {
    Idle,
    BelowNormal,
    Normal,
    AboveNormal,
    High,
    Realtime,
}

impl Priority {
    fn class(self) -> PROCESS_CREATION_FLAGS {
        match self {
            Priority::Idle => IDLE_PRIORITY_CLASS,
            Priority::BelowNormal => BELOW_NORMAL_PRIORITY_CLASS,
            Priority::Normal => NORMAL_PRIORITY_CLASS,
            Priority::AboveNormal => ABOVE_NORMAL_PRIORITY_CLASS,
            Priority::High => HIGH_PRIORITY_CLASS,
            Priority::Realtime => REALTIME_PRIORITY_CLASS,
        }
    }

    fn from_class(class: u32) -> Option<Self> {
        [
            Priority::Idle,
            Priority::BelowNormal,
            Priority::Normal,
            Priority::AboveNormal,
            Priority::High,
            Priority::Realtime,
        ]
        .into_iter()
        .find(|p| p.class().0 == class)
    }
}

/// Sets the priority class of a process instance and returns the class it
/// ended up with: without the privilege to raise base priority (elevation),
/// Windows quietly turns "realtime" into "high".
pub fn set_priority(
    pid: u32,
    create_time: i64,
    priority: Priority,
) -> Result<Priority, ActionError> {
    let handle = open_instance(pid, create_time, PROCESS_SET_INFORMATION)?;
    unsafe { SetPriorityClass(handle.0, priority.class()) }?;
    Ok(Priority::from_class(unsafe { GetPriorityClass(handle.0) }).unwrap_or(priority))
}

/// A process's I/O priority hint, which the I/O manager and storage stack use
/// to order its requests. Windows reserves `High` for processes with the
/// privilege to raise priority and `Critical` for the memory manager, so they
/// can be read but not set.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum IoPriority {
    VeryLow,
    Low,
    Normal,
    High,
    Critical,
}

impl IoPriority {
    const ALL: [Self; 5] = [
        Self::VeryLow,
        Self::Low,
        Self::Normal,
        Self::High,
        Self::Critical,
    ];

    /// The `IO_PRIORITY_HINT` value.
    fn hint(self) -> u32 {
        Self::ALL.iter().position(|p| *p == self).unwrap() as u32
    }

    fn from_hint(hint: u32) -> Option<Self> {
        Self::ALL.get(hint as usize).copied()
    }

    /// Whether a user may set it.
    pub fn settable(self) -> bool {
        matches!(self, Self::VeryLow | Self::Low | Self::Normal)
    }
}

/// A process's memory priority: the lower it is, the sooner its pages leave
/// the working set and standby list under memory pressure.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum MemoryPriority {
    VeryLow,
    Low,
    Medium,
    BelowNormal,
    Normal,
}

impl MemoryPriority {
    const ALL: [Self; 5] = [
        Self::VeryLow,
        Self::Low,
        Self::Medium,
        Self::BelowNormal,
        Self::Normal,
    ];

    /// The `MEMORY_PRIORITY` value, 1 to 5.
    fn level(self) -> u32 {
        Self::ALL.iter().position(|p| *p == self).unwrap() as u32 + 1
    }

    fn from_level(level: u32) -> Option<Self> {
        Self::ALL.get((level as usize).checked_sub(1)?).copied()
    }
}

/// The I/O priority of a process, through a handle with limited query
/// rights; None when it can't be read.
pub(crate) fn io_priority(process: windows::Win32::Foundation::HANDLE) -> Option<IoPriority> {
    let mut hint = 0u32;
    let status = unsafe {
        NtQueryInformationProcess(
            process,
            ProcessIoPriority,
            (&mut hint as *mut u32).cast(),
            size_of::<u32>() as u32,
            std::ptr::null_mut(),
        )
    };
    status
        .is_ok()
        .then(|| IoPriority::from_hint(hint))
        .flatten()
}

/// The memory priority of a process, like `io_priority`.
pub(crate) fn memory_priority(
    process: windows::Win32::Foundation::HANDLE,
) -> Option<MemoryPriority> {
    let mut info = MEMORY_PRIORITY_INFORMATION::default();
    unsafe {
        GetProcessInformation(
            process,
            ProcessMemoryPriority,
            (&mut info as *mut MEMORY_PRIORITY_INFORMATION).cast(),
            size_of::<MEMORY_PRIORITY_INFORMATION>() as u32,
        )
    }
    .ok()?;
    MemoryPriority::from_level(info.MemoryPriority.0)
}

/// Sets the I/O priority of a process instance and returns the one it ended
/// up with.
pub fn set_io_priority(
    pid: u32,
    create_time: i64,
    priority: IoPriority,
) -> Result<IoPriority, ActionError> {
    if !priority.settable() {
        return Err(ActionError::Refused);
    }
    let handle = open_instance(pid, create_time, PROCESS_SET_INFORMATION)?;
    let hint = priority.hint();
    let status = unsafe {
        crate::nt::NtSetInformationProcess(
            handle.0,
            ProcessIoPriority,
            (&hint as *const u32).cast(),
            size_of::<u32>() as u32,
        )
    };
    if status == STATUS_ACCESS_DENIED {
        return Err(ActionError::AccessDenied);
    }
    status.ok()?;
    Ok(io_priority(handle.0).unwrap_or(priority))
}

/// Sets the memory priority of a process instance and returns the one it
/// ended up with.
pub fn set_memory_priority(
    pid: u32,
    create_time: i64,
    priority: MemoryPriority,
) -> Result<MemoryPriority, ActionError> {
    let handle = open_instance(pid, create_time, PROCESS_SET_INFORMATION)?;
    let info = MEMORY_PRIORITY_INFORMATION {
        MemoryPriority: MEMORY_PRIORITY(priority.level()),
    };
    unsafe {
        SetProcessInformation(
            handle.0,
            ProcessMemoryPriority,
            (&info as *const MEMORY_PRIORITY_INFORMATION).cast(),
            size_of::<MEMORY_PRIORITY_INFORMATION>() as u32,
        )
    }?;
    Ok(memory_priority(handle.0).unwrap_or(priority))
}

/// Turns efficiency mode on or off the way Task Manager does: EcoQoS (the
/// scheduler prefers efficient cores and low clocks) plus the idle priority
/// class; turning it off hands QoS back to Windows and restores normal
/// priority if it is still idle.
pub fn set_efficiency_mode(pid: u32, create_time: i64, on: bool) -> Result<(), ActionError> {
    let handle = open_instance(pid, create_time, PROCESS_SET_INFORMATION)?;
    let mask = if on {
        PROCESS_POWER_THROTTLING_EXECUTION_SPEED
    } else {
        0
    };
    let state = PROCESS_POWER_THROTTLING_STATE {
        Version: PROCESS_POWER_THROTTLING_CURRENT_VERSION,
        ControlMask: mask,
        StateMask: mask,
    };
    unsafe {
        SetProcessInformation(
            handle.0,
            ProcessPowerThrottling,
            (&state as *const PROCESS_POWER_THROTTLING_STATE).cast(),
            size_of::<PROCESS_POWER_THROTTLING_STATE>() as u32,
        )
    }?;
    if on {
        unsafe { SetPriorityClass(handle.0, IDLE_PRIORITY_CLASS) }?;
    } else if unsafe { GetPriorityClass(handle.0) } == IDLE_PRIORITY_CLASS.0 {
        unsafe { SetPriorityClass(handle.0, NORMAL_PRIORITY_CLASS) }?;
    }
    Ok(())
}

/// Processors of one processor group: bit `n` of `mask` is processor `n`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct AffinityMask {
    pub group: u16,
    pub mask: u64,
}

/// How many processor groups the machine has (one per 64 logical processors).
pub fn processor_groups() -> u16 {
    unsafe { GetActiveProcessorGroupCount() }
}

/// Pins a process instance to processors of one processor group. On a machine
/// with several groups a mask is read against the process's primary group, so
/// the process must run only in the rule's group; any other case is
/// `Unsupported` and nothing changes.
pub fn set_affinity(pid: u32, create_time: i64, target: AffinityMask) -> Result<(), ActionError> {
    let mask = usize::try_from(target.mask)
        .ok()
        .filter(|mask| *mask != 0)
        .ok_or(ActionError::Refused)?;
    let handle = open_instance(pid, create_time, PROCESS_SET_INFORMATION)?;
    let groups = processor_groups();
    if groups > 1 {
        let mut count = groups;
        let mut list = vec![0u16; usize::from(groups)];
        unsafe { GetProcessGroupAffinity(handle.0, &mut count, list.as_mut_ptr()) }
            .ok()
            .map_err(affinity_error)?;
        if count != 1 || list.first() != Some(&target.group) {
            return Err(ActionError::Unsupported);
        }
    } else if target.group != 0 {
        return Err(ActionError::Unsupported);
    }
    let (mut process, mut system) = (0usize, 0usize);
    unsafe { GetProcessAffinityMask(handle.0, &mut process, &mut system) }
        .map_err(affinity_error)?;
    if mask & !system != 0 {
        return Err(ActionError::Os(
            "affinity mask outside the processors the process may use".into(),
        ));
    }
    unsafe { SetProcessAffinityMask(handle.0, mask) }.map_err(affinity_error)
}

/// The processors a process instance may run on now, and all it could be
/// given: what `set_affinity` compares a rule's set against.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AffinityRead {
    pub current: AffinityMask,
    /// Processors of that group the process may be pinned to.
    pub allowed: u64,
}

/// Reads a process instance's processor set without changing anything, and
/// with the same group rule `set_affinity` applies: a process that spans
/// several processor groups answers `Unsupported`. A refused open is an
/// ordinary answer here and is not logged.
pub fn read_affinity(pid: u32, create_time: i64) -> Result<AffinityRead, ActionError> {
    let handle = open_instance_quiet(pid, create_time, PROCESS_ACCESS_RIGHTS(0))?;
    let groups = processor_groups();
    let mut group = 0u16;
    if groups > 1 {
        let mut count = groups;
        let mut list = vec![0u16; usize::from(groups)];
        unsafe { GetProcessGroupAffinity(handle.0, &mut count, list.as_mut_ptr()) }
            .ok()
            .map_err(affinity_error)?;
        match (count, list.first()) {
            (1, Some(&only)) => group = only,
            _ => return Err(ActionError::Unsupported),
        }
    }
    let (mut process, mut system) = (0usize, 0usize);
    unsafe { GetProcessAffinityMask(handle.0, &mut process, &mut system) }
        .map_err(affinity_error)?;
    Ok(AffinityRead {
        current: AffinityMask {
            group,
            mask: process as u64,
        },
        allowed: system as u64,
    })
}

/// Windows answers `ERROR_INVALID_PARAMETER` to a mask it refuses, which the
/// generic conversion reports as a vanished process (`NotFound`). It stays a
/// failure here so rule statistics show it.
fn affinity_error(error: windows::core::Error) -> ActionError {
    if error.code() == ERROR_INVALID_PARAMETER.to_hresult() {
        ActionError::Os(error.to_string())
    } else {
        error.into()
    }
}

/// The CPU-rate value a Job Object takes: percent in hundredths (10000 is
/// 100%).
pub fn cpu_rate_value(percent: u8) -> Option<u32> {
    (percent > 0 && percent <= 100).then(|| u32::from(percent) * 100)
}

struct CpuCapJob {
    job: OwnedHandle,
    process: OwnedHandle,
    percent: u8,
}

fn cpu_caps() -> &'static Mutex<HashMap<(u32, i64), CpuCapJob>> {
    static CAPS: OnceLock<Mutex<HashMap<(u32, i64), CpuCapJob>>> = OnceLock::new();
    CAPS.get_or_init(|| Mutex::new(HashMap::new()))
}

fn cpu_cap_info(percent: u8) -> Result<JOBOBJECT_CPU_RATE_CONTROL_INFORMATION, ActionError> {
    let cpu_rate = cpu_rate_value(percent).ok_or(ActionError::Refused)?;
    Ok(JOBOBJECT_CPU_RATE_CONTROL_INFORMATION {
        ControlFlags: JOB_OBJECT_CPU_RATE_CONTROL_ENABLE | JOB_OBJECT_CPU_RATE_CONTROL_HARD_CAP,
        Anonymous: JOBOBJECT_CPU_RATE_CONTROL_INFORMATION_0 { CpuRate: cpu_rate },
    })
}

fn apply_cpu_rate(job: HANDLE, percent: u8) -> Result<(), ActionError> {
    let info = cpu_cap_info(percent)?;
    unsafe {
        SetInformationJobObject(
            job,
            JobObjectCpuRateControlInformation,
            (&info as *const JOBOBJECT_CPU_RATE_CONTROL_INFORMATION).cast(),
            size_of::<JOBOBJECT_CPU_RATE_CONTROL_INFORMATION>() as u32,
        )
    }?;
    Ok(())
}

/// Drops jobs whose process has exited. Called whenever CPU caps are applied
/// or released, and by the rules worker on its rounds.
pub fn prune_cpu_caps() {
    let mut caps = cpu_caps().lock().unwrap_or_else(|e| e.into_inner());
    caps.retain(|_, job| {
        let event = unsafe { WaitForSingleObject(job.process.0, 0) };
        event != WAIT_OBJECT_0
    });
}

/// Closes every job handing out a CPU cap; the limits end with the handles.
pub fn release_all_cpu_caps() {
    cpu_caps().lock().unwrap_or_else(|e| e.into_inner()).clear();
}

/// Limits a process instance's CPU use to `percent` of one processor's full
/// speed (that is, to `percent` percent of the machine's total CPU) with a
/// Windows Job Object hard cap. A process already capped by GoodGood has its
/// limit updated in place; a process that cannot be placed in a job (another
/// job forbids nesting, or the process is protected) is reported as
/// `AccessDenied` or `Unsupported` without changing anything else.
pub fn set_cpu_cap(pid: u32, create_time: i64, percent: u8) -> Result<(), ActionError> {
    if cpu_rate_value(percent).is_none() {
        return Err(ActionError::Refused);
    }
    let mut caps = cpu_caps().lock().unwrap_or_else(|e| e.into_inner());
    caps.retain(|_, job| {
        let event = unsafe { WaitForSingleObject(job.process.0, 0) };
        event != WAIT_OBJECT_0
    });
    let key = (pid, create_time);
    if let Some(existing) = caps.get_mut(&key) {
        if existing.percent != percent {
            apply_cpu_rate(existing.job.0, percent)?;
            existing.percent = percent;
        }
        return Ok(());
    }
    let process = open_instance(
        pid,
        create_time,
        PROCESS_SET_QUOTA | PROCESS_TERMINATE | PROCESS_SYNCHRONIZE,
    )?;
    let job = OwnedHandle(unsafe { CreateJobObjectW(None, None) }?);
    apply_cpu_rate(job.0, percent)?;
    if let Err(error) = unsafe { AssignProcessToJobObject(job.0, process.0) } {
        let code = error.code().0 as u32;
        return Err(match code {
            5 => ActionError::AccessDenied,
            50 | 87 => ActionError::Unsupported,
            _ => ActionError::from(error),
        });
    }
    caps.insert(
        key,
        CpuCapJob {
            job,
            process,
            percent,
        },
    );
    Ok(())
}

/// How long a suspend or resume waits for the live thread states to show it:
/// the native calls return before every thread has stopped or started again,
/// and the refresh that follows an action would read the old state.
const SETTLE: Duration = Duration::from_millis(250);

/// Image names whose stall cannot be undone from GoodGood, though Windows does
/// not mark them critical: the Desktop Window Manager (the whole screen,
/// GoodGood's window included, stops updating) and GoodGood's own privileged
/// service (`goodgood-service-<pid>-<stamp>.exe`, which every GoodGood waits on).
fn essential_image(name: &str) -> bool {
    let name = name.to_lowercase();
    name == "dwm.exe" || (name.starts_with("goodgood-service-") && name.ends_with(".exe"))
}

/// The file name of the process's image, from a handle with limited query rights.
pub(crate) fn image_name(
    handle: windows::Win32::Foundation::HANDLE,
) -> Result<String, ActionError> {
    use windows::Win32::System::Threading::{PROCESS_NAME_WIN32, QueryFullProcessImageNameW};
    let mut buffer = [0u16; 1024];
    let mut length = buffer.len() as u32;
    unsafe {
        QueryFullProcessImageNameW(
            handle,
            PROCESS_NAME_WIN32,
            windows::core::PWSTR(buffer.as_mut_ptr()),
            &mut length,
        )
    }?;
    let path = String::from_utf16_lossy(&buffer[..length as usize]);
    Ok(path.rsplit('\\').next().unwrap_or_default().to_owned())
}

fn require_suspendable(handle: windows::Win32::Foundation::HANDLE) -> Result<(), ActionError> {
    // Query the already verified instance with limited query rights. A failed
    // query must stop the operation before any suspension.
    let mut critical = windows::core::BOOL::default();
    unsafe { windows::Win32::System::Threading::IsProcessCritical(handle, &mut critical) }?;
    if critical.as_bool() {
        return Err(ActionError::Critical);
    }
    if essential_image(&image_name(handle)?) {
        return Err(ActionError::Refused);
    }
    Ok(())
}

/// Waits up to `SETTLE` for the instance's suspension to satisfy `done`;
/// `None` is an instance that left the process list.
fn settles(
    pid: u32,
    create_time: i64,
    done: impl Fn(Option<crate::process::Suspension>) -> bool,
) -> bool {
    let start = Instant::now();
    loop {
        if crate::process::suspension(pid, create_time).is_ok_and(&done) {
            return true;
        }
        if start.elapsed() >= SETTLE {
            return false;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// Suspends or resumes every thread of a process instance, the way Resource
/// Monitor's "Suspend process" does. Suspending is refused for the System
/// process, GoodGood itself, critical processes, whose stall hangs Windows, and
/// the images `essential_image` names. Processes Windows froze are left to
/// Windows in both directions: resuming does not thaw them.
///
/// Each native call moves every thread's suspend count by one, so a resume
/// undoes exactly one suspend: threads the program or a debugger suspended
/// on purpose stay suspended. A fully suspended process is not suspended
/// again, so suspending twice never needs two resumes. When another tool
/// suspended the process more than once, it stays suspended after a resume
/// (`StillSuspended`) and each further resume takes one more off.
pub fn set_suspended(pid: u32, create_time: i64, suspend: bool) -> Result<(), ActionError> {
    use crate::process::{Suspension, suspension};
    if pid == 0 || pid == 4 || pid == unsafe { GetCurrentProcessId() } {
        return Err(ActionError::Refused);
    }
    if create_time <= 0 {
        return Err(ActionError::NotFound);
    }
    let handle = open_instance(pid, create_time, PROCESS_SUSPEND_RESUME)?;
    if crate::process::frozen(handle.0) {
        return Err(ActionError::Refused);
    }
    let check = |status: windows::Win32::Foundation::NTSTATUS| {
        if status == STATUS_ACCESS_DENIED {
            return Err(ActionError::AccessDenied);
        }
        Ok(status.ok()?)
    };
    if suspend {
        require_suspendable(handle.0)?;
        // An unreadable state suspends anyway: skipping would leave the
        // process running unasked.
        if suspension(pid, create_time) == Ok(Some(Suspension::All)) {
            return Ok(());
        }
        check(unsafe { crate::nt::NtSuspendProcess(handle.0) })?;
        // Best effort: the suspension holds either way, only the next
        // refresh might still list the process as running.
        settles(pid, create_time, |state| {
            matches!(state, None | Some(Suspension::All))
        });
        return Ok(());
    }
    check(unsafe { crate::nt::NtResumeProcess(handle.0) })?;
    // Running, partly suspended by its own choice, or gone: resumed. Still
    // fully suspended, or unreadable throughout: not confirmed.
    if settles(pid, create_time, |state| state != Some(Suspension::All)) {
        Ok(())
    } else {
        Err(ActionError::StillSuspended)
    }
}

#[derive(Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TreeKillReport {
    pub terminated: u32,
    pub failed: u32,
    pub criticality_unknown: u32,
    /// A descendant was denied while the privileged service needs an update
    /// (`ActionError::ServiceOutdated`), so the UI offers it. The count alone
    /// would lose that; a denied root fails the whole call with the error.
    pub service_outdated: bool,
}

impl TreeKillReport {
    /// Counts how ending one descendant went.
    fn note(&mut self, result: Result<(), ActionError>) {
        match result {
            Ok(()) => self.terminated += 1,
            Err(e) => {
                self.failed += 1;
                self.criticality_unknown += u32::from(matches!(e, ActionError::CriticalityUnknown));
                self.service_outdated |= matches!(e, ActionError::ServiceOutdated);
            }
        }
    }
}

/// Terminates a process and all of its descendants, deepest first.
/// Enumerates locally while allowing the host to route individual operations
/// through its privileged service. Every target retains its creation time.
pub fn terminate_tree_with(
    pid: u32,
    create_time: i64,
    mut terminate_one: impl FnMut(u32, i64) -> Result<(), ActionError>,
) -> Result<TreeKillReport, ActionError> {
    let procs = list_lineage();
    let mut children: HashMap<u32, Vec<(u32, i64)>> = HashMap::new();
    let created: HashMap<u32, i64> = procs.iter().map(|&(p, _, c)| (p, c)).collect();
    for &(p, parent, c) in &procs {
        // A child must start after its parent; otherwise the parent PID was reused.
        if let Some(&pc) = created.get(&parent)
            && pc <= c
            && p != parent
        {
            children.entry(parent).or_default().push((p, c));
        }
    }
    if create_time != 0 && created.get(&pid) != Some(&create_time) {
        return Err(ActionError::NotFound);
    }

    // Post-order: collect descendants, then reverse so leaves go first.
    let mut order = Vec::new();
    let mut stack = vec![(pid, create_time)];
    while let Some((p, c)) = stack.pop() {
        order.push((p, c));
        if let Some(kids) = children.get(&p) {
            stack.extend(kids.iter().copied());
        }
    }
    let root = order.remove(0);

    let mut report = TreeKillReport::default();
    for (p, c) in order.into_iter().rev() {
        report.note(terminate_one(p, c));
    }
    terminate_one(root.0, root.1)?;
    report.terminated += 1;
    Ok(report)
}

#[cfg(test)]
mod tests {
    /// Waits up to two seconds for the suspend APCs to reach every thread.
    fn settles(pid: u32, created: i64, want: bool) -> bool {
        use crate::process::{Suspension, suspension};
        let want = if want {
            Suspension::All
        } else {
            Suspension::None
        };
        (0..40).any(|_| {
            let now = suspension(pid, created) == Ok(Some(want));
            if !now {
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
            now
        })
    }

    /// Ends the child however the test ends: `Child` doesn't on drop, and a
    /// suspended one would never finish on its own.
    struct KillOnDrop(std::process::Child);

    impl Drop for KillOnDrop {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    #[test]
    fn io_and_memory_priorities_are_set_on_the_instance_and_read_back() {
        use super::{IoPriority, MemoryPriority};
        use std::os::windows::process::CommandExt;
        let child = KillOnDrop(
            std::process::Command::new("ping")
                .args(["-n", "30", "127.0.0.1"])
                .stdout(std::process::Stdio::null())
                .creation_flags(windows::Win32::System::Threading::CREATE_NO_WINDOW.0)
                .spawn()
                .unwrap(),
        );
        let pid = child.0.id();
        let created = crate::process::list_lineage()
            .into_iter()
            .find(|&(p, ..)| p == pid)
            .unwrap()
            .2;
        let handle =
            super::open_instance(pid, created, super::PROCESS_QUERY_LIMITED_INFORMATION).unwrap();
        // The child inherits its levels from whatever runs the tests (a CI
        // runner starts it at low I/O priority), so only readability is given.
        assert!(super::io_priority(handle.0).is_some());
        assert!(super::memory_priority(handle.0).is_some());
        for priority in [IoPriority::VeryLow, IoPriority::Low, IoPriority::Normal] {
            assert_eq!(
                super::set_io_priority(pid, created, priority).unwrap(),
                priority
            );
            assert_eq!(super::io_priority(handle.0), Some(priority));
        }
        for priority in [IoPriority::High, IoPriority::Critical] {
            assert!(matches!(
                super::set_io_priority(pid, created, priority),
                Err(super::ActionError::Refused)
            ));
        }
        for priority in [
            MemoryPriority::VeryLow,
            MemoryPriority::Low,
            MemoryPriority::Medium,
            MemoryPriority::BelowNormal,
            MemoryPriority::Normal,
        ] {
            assert_eq!(
                super::set_memory_priority(pid, created, priority).unwrap(),
                priority
            );
            assert_eq!(super::memory_priority(handle.0), Some(priority));
        }
        // Another instance under the same PID is never touched.
        assert!(matches!(
            super::set_io_priority(pid, created + 1, IoPriority::Low),
            Err(super::ActionError::NotFound)
        ));
        assert!(matches!(
            super::set_memory_priority(pid, created + 1, MemoryPriority::Low),
            Err(super::ActionError::NotFound)
        ));
    }

    #[test]
    fn affinity_is_set_on_the_instance_and_refusals_are_not_taken_for_exits() {
        use super::AffinityMask;
        use std::os::windows::process::CommandExt;
        let child = KillOnDrop(
            std::process::Command::new("ping")
                .args(["-n", "30", "127.0.0.1"])
                .stdout(std::process::Stdio::null())
                .creation_flags(windows::Win32::System::Threading::CREATE_NO_WINDOW.0)
                .spawn()
                .unwrap(),
        );
        let pid = child.0.id();
        let created = crate::process::list_lineage()
            .into_iter()
            .find(|&(p, ..)| p == pid)
            .unwrap()
            .2;
        let handle =
            super::open_instance(pid, created, super::PROCESS_QUERY_LIMITED_INFORMATION).unwrap();
        let (mut process, mut system) = (0usize, 0usize);
        unsafe { super::GetProcessAffinityMask(handle.0, &mut process, &mut system) }.unwrap();
        // The lowest processor the system offers keeps the child on one core.
        let first = 1u64 << system.trailing_zeros();
        super::set_affinity(
            pid,
            created,
            AffinityMask {
                group: 0,
                mask: first,
            },
        )
        .unwrap();
        let (mut now, mut ignored) = (0usize, 0usize);
        unsafe { super::GetProcessAffinityMask(handle.0, &mut now, &mut ignored) }.unwrap();
        assert_eq!(now as u64, first);
        // A processor the system does not have is refused before the call, as a
        // failure rather than a vanished process.
        let outside = (!system).trailing_zeros();
        if outside < 64 {
            let refused = super::set_affinity(
                pid,
                created,
                AffinityMask {
                    group: 0,
                    mask: 1u64 << outside,
                },
            );
            assert!(
                matches!(refused, Err(super::ActionError::Os(_))),
                "{refused:?}"
            );
        }
        assert!(matches!(
            super::set_affinity(pid, created, AffinityMask { group: 0, mask: 0 }),
            Err(super::ActionError::Refused)
        ));
        if super::processor_groups() == 1 {
            assert!(matches!(
                super::set_affinity(pid, created, AffinityMask { group: 1, mask: 1 }),
                Err(super::ActionError::Unsupported)
            ));
        }
        // Another instance under the same PID is never touched.
        assert!(matches!(
            super::set_affinity(
                pid,
                created + 1,
                AffinityMask {
                    group: 0,
                    mask: first
                }
            ),
            Err(super::ActionError::NotFound)
        ));
    }

    #[test]
    fn a_mask_the_call_refuses_is_a_failure_and_a_denial_stays_a_denial() {
        use windows::Win32::Foundation::{ERROR_ACCESS_DENIED, ERROR_INVALID_PARAMETER};
        // The refusal branch of the native call, fed the error code directly: the
        // pre-check in `set_affinity` answers real out-of-system masks before the call.
        let refused = super::affinity_error(windows::core::Error::from(
            ERROR_INVALID_PARAMETER.to_hresult(),
        ));
        assert!(matches!(refused, super::ActionError::Os(_)), "{refused:?}");
        let denied =
            super::affinity_error(windows::core::Error::from(ERROR_ACCESS_DENIED.to_hresult()));
        assert!(
            matches!(denied, super::ActionError::AccessDenied),
            "{denied:?}"
        );
    }

    #[test]
    fn a_resume_undoes_one_suspend_and_keeps_the_programs_own() {
        use std::os::windows::process::CommandExt;
        let child = KillOnDrop(
            std::process::Command::new("ping")
                .args(["-n", "30", "127.0.0.1"])
                .stdout(std::process::Stdio::null())
                .creation_flags(windows::Win32::System::Threading::CREATE_NO_WINDOW.0)
                .spawn()
                .unwrap(),
        );
        let pid = child.0.id();
        let created = crate::process::list_lineage()
            .into_iter()
            .find(|&(p, ..)| p == pid)
            .unwrap()
            .2;
        for stale in [0, -1, created + 1] {
            assert!(matches!(
                super::set_suspended(pid, stale, true),
                Err(super::ActionError::NotFound)
            ));
        }
        // A running process is not frozen, and a suspended one only suspended.
        let handle = super::open_instance(pid, created, super::PROCESS_SUSPEND_RESUME).unwrap();
        assert!(!crate::process::frozen(handle.0));
        super::set_suspended(pid, created, true).unwrap();
        // The call returns once the threads show it.
        assert_eq!(
            crate::process::suspension(pid, created).unwrap(),
            Some(crate::process::Suspension::All)
        );
        assert!(!crate::process::frozen(handle.0));
        // Suspending an already suspended process leaves its count alone, so
        // one resume undoes both calls.
        super::set_suspended(pid, created, true).unwrap();
        super::set_suspended(pid, created, false).unwrap();
        assert!(settles(pid, created, false));

        // Another tool's extra suspend survives one resume, and the next one clears it.
        super::set_suspended(pid, created, true).unwrap();
        assert!(unsafe { crate::nt::NtSuspendProcess(handle.0) }.is_ok());
        assert!(matches!(
            super::set_suspended(pid, created, false),
            Err(super::ActionError::StillSuspended)
        ));
        super::set_suspended(pid, created, false).unwrap();
        assert!(settles(pid, created, false));

        // A thread the program suspended itself stays suspended after a
        // suspend and resume, while the rest run again.
        let mut buf = crate::util::AlignedBuf::with_capacity(512 * 1024);
        crate::nt::query_system_information(
            windows::Wdk::System::SystemInformation::SystemProcessInformation,
            &mut buf,
        )
        .unwrap();
        let threads: Vec<u32> = crate::nt::ProcessIter::new(&buf)
            .find(|e| e.info.unique_process_id.0 as usize as u32 == pid)
            .map(|e| {
                e.threads
                    .iter()
                    .map(|t| t.unique_thread.0 as usize as u32)
                    .collect()
            })
            .unwrap();
        if threads.len() < 2 {
            return; // Nothing would be left running to tell the cases apart.
        }
        use windows::Win32::System::Threading::{OpenThread, SuspendThread, THREAD_SUSPEND_RESUME};
        let own = super::OwnedHandle(
            unsafe { OpenThread(THREAD_SUSPEND_RESUME, false, threads[0]) }.unwrap(),
        );
        assert_ne!(unsafe { SuspendThread(own.0) }, u32::MAX);
        super::set_suspended(pid, created, true).unwrap();
        super::set_suspended(pid, created, false).unwrap();
        assert_eq!(
            crate::process::suspension(pid, created).unwrap(),
            Some(crate::process::Suspension::Partial)
        );
    }

    #[test]
    fn the_desktop_window_manager_and_goodgood_service_are_essential() {
        for name in ["dwm.exe", "DWM.EXE", "goodgood-service-123-456.exe"] {
            assert!(super::essential_image(name), "{name}");
        }
        for name in [
            "explorer.exe",
            "goodgood.exe",
            "goodgood-service.txt",
            "notdwm.exe",
        ] {
            assert!(!super::essential_image(name), "{name}");
        }
        use windows::Win32::System::Threading::GetCurrentProcess;
        let own = super::image_name(unsafe { GetCurrentProcess() }).unwrap();
        assert!(own.to_lowercase().ends_with(".exe") && !own.contains('\\'));
    }

    #[test]
    fn suspension_requires_a_successful_critical_process_query() {
        use windows::Win32::Foundation::HANDLE;
        use windows::Win32::System::Threading::GetCurrentProcess;
        assert!(super::require_suspendable(HANDLE::default()).is_err());
        assert!(super::require_suspendable(unsafe { GetCurrentProcess() }).is_ok());
    }

    #[test]
    fn unresolved_identity_never_uses_the_legacy_pid_only_action_path() {
        assert!(matches!(
            super::open_instance(
                std::process::id(),
                -1,
                super::PROCESS_QUERY_LIMITED_INFORMATION
            ),
            Err(super::ActionError::NotFound)
        ));
    }

    #[test]
    fn process_identity_checks_the_instance_and_reports_path_and_elevation() {
        let pid = std::process::id();
        let created = crate::process::list_lineage()
            .into_iter()
            .find(|&(p, ..)| p == pid)
            .unwrap()
            .2;
        let identity = super::process_identity(pid, created).unwrap();
        let exe = std::env::current_exe().unwrap();
        let name = exe.file_name().unwrap().to_string_lossy().to_lowercase();
        assert_eq!(identity.pid, pid);
        assert_eq!(identity.create_time, created);
        assert!(
            identity.path.to_lowercase().ends_with(&name),
            "{}",
            identity.path
        );
        assert!(identity.path.contains('\\'), "{}", identity.path);
        assert!(identity.elevated.is_some());
        // Another instance under the same PID is not mistaken for it.
        assert!(matches!(
            super::process_identity(pid, created + 1),
            Err(super::ActionError::NotFound)
        ));
        assert!(matches!(
            super::process_identity(pid, -1),
            Err(super::ActionError::NotFound)
        ));
    }
    use super::*;

    #[test]
    fn criticality_unknown_never_authorizes_an_operation_even_when_forced() {
        for allow in [false, true] {
            let mut called = false;
            let result = permit_termination(Err(ActionError::CriticalityUnknown), allow)
                .map(|()| called = true);
            assert!(matches!(result, Err(ActionError::CriticalityUnknown)));
            assert!(!called);
            assert!(permit_termination(Ok(false), allow).is_ok());
        }
        assert!(matches!(
            permit_termination(Ok(true), false),
            Err(ActionError::Critical)
        ));
        assert!(permit_termination(Ok(true), true).is_ok());
        let mut report = TreeKillReport::default();
        report.note(Err(ActionError::CriticalityUnknown));
        assert_eq!((report.failed, report.criticality_unknown), (1, 1));
    }

    #[test]
    fn criticality_uses_limited_query_on_the_owned_dacl_fixture() {
        use std::ffi::c_void;
        use std::os::windows::{io::AsRawHandle, process::CommandExt};
        use std::process::{Command, Stdio};
        type Handle = *mut c_void;
        #[link(name = "advapi32")]
        unsafe extern "system" {
            fn ConvertStringSecurityDescriptorToSecurityDescriptorW(
                s: *const u16,
                revision: u32,
                sd: *mut Handle,
                len: *mut u32,
            ) -> i32;
            fn SetKernelObjectSecurity(h: Handle, info: u32, sd: Handle) -> i32;
        }
        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn LocalFree(h: Handle) -> Handle;
        }
        let mut child = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "actions::tests::criticality_child", "--ignored"])
            .creation_flags(0x08000000)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .spawn()
            .unwrap();
        let sddl: Vec<u16> = "D:P(D;;0x0400;;;WD)(A;;0x00121001;;;WD)"
            .encode_utf16()
            .chain([0])
            .collect();
        let mut sd = std::ptr::null_mut();
        unsafe {
            assert_ne!(
                ConvertStringSecurityDescriptorToSecurityDescriptorW(
                    sddl.as_ptr(),
                    1,
                    &mut sd,
                    std::ptr::null_mut()
                ),
                0
            );
            let result = SetKernelObjectSecurity(child.as_raw_handle(), 4, sd);
            LocalFree(sd);
            assert_ne!(result, 0);
        }
        // CI may enable SeDebugPrivilege on the process token. Limit only this
        // thread's access checks so parallel tests keep their original rights.
        use windows::Win32::Security::{
            CreateRestrictedToken, DISABLE_MAX_PRIVILEGE, ImpersonateLoggedOnUser, RevertToSelf,
            TOKEN_DUPLICATE, TOKEN_QUERY,
        };
        use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
        let mut token = windows::Win32::Foundation::HANDLE::default();
        unsafe {
            OpenProcessToken(
                GetCurrentProcess(),
                TOKEN_QUERY | TOKEN_DUPLICATE,
                &mut token,
            )
        }
        .unwrap();
        let token = OwnedHandle(token);
        let mut restricted = windows::Win32::Foundation::HANDLE::default();
        unsafe {
            CreateRestrictedToken(
                token.0,
                DISABLE_MAX_PRIVILEGE,
                None,
                None,
                None,
                &mut restricted,
            )
        }
        .unwrap();
        let restricted = OwnedHandle(restricted);
        struct Revert;
        impl Drop for Revert {
            fn drop(&mut self) {
                if unsafe { RevertToSelf() }.is_err() {
                    std::process::abort();
                }
            }
        }
        unsafe { ImpersonateLoggedOnUser(restricted.0) }.unwrap();
        let revert = Revert;
        let full = unsafe {
            OpenProcess(
                windows::Win32::System::Threading::PROCESS_QUERY_INFORMATION,
                false,
                child.id(),
            )
        };
        if let Ok(handle) = full {
            drop(OwnedHandle(handle));
            panic!("fixture must deny full query");
        }
        let handle = open_instance(child.id(), 0, PROCESS_TERMINATE).unwrap();
        assert!(matches!(criticality(&handle), Ok(false)));
        assert!(permit_termination(criticality(&handle), false).is_ok());
        drop(handle);
        drop(revert);
        // No termination request is issued. EOF lets only this helper exit itself.
        drop(child.stdin.take());
        assert!(child.wait().unwrap().success());
    }

    #[test]
    #[ignore = "owned subprocess fixture, called by the parent regression"]
    fn criticality_child() {
        use std::io::Read;
        let mut byte = [0u8];
        let _ = std::io::stdin().read(&mut byte);
    }

    #[test]
    fn foreground_kill_protects_system_shell_and_goodgood_images() {
        for name in [
            "System",
            "System Idle Process",
            "Registry",
            "smss.exe",
            "csrss.exe",
            "wininit.exe",
            "winlogon.exe",
            "services.exe",
            "lsass.exe",
            "fontdrvhost.exe",
            "dwm.exe",
            "EXPLORER.EXE",
            "GoodGood.exe",
            "goodgood-service-123.exe",
        ] {
            assert!(protected_image(name), "{name}");
        }
        for name in ["notepad.exe", "game.exe", "chrome.exe", "Code.exe"] {
            assert!(!protected_image(name), "{name}");
        }
    }

    #[test]
    fn errors_keep_their_wire_form() {
        // The UI (`actions.error.<kind>`) and the service protocol read these tags.
        let json = |e: ActionError| serde_json::to_string(&e).unwrap();
        assert_eq!(
            json(ActionError::AccessDenied),
            r#"{"kind":"accessDenied"}"#
        );
        assert_eq!(json(ActionError::NotFound), r#"{"kind":"notFound"}"#);
        assert_eq!(json(ActionError::Critical), r#"{"kind":"critical"}"#);
        assert_eq!(
            json(ActionError::CriticalityUnknown),
            r#"{"kind":"criticalityUnknown"}"#
        );
        assert_eq!(json(ActionError::Refused), r#"{"kind":"refused"}"#);
        assert_eq!(json(ActionError::Unsupported), r#"{"kind":"unsupported"}"#);
        assert_eq!(
            json(ActionError::ServiceOutdated),
            r#"{"kind":"serviceOutdated"}"#
        );
        assert_eq!(
            json(ActionError::StillSuspended),
            r#"{"kind":"stillSuspended"}"#
        );
        assert_eq!(
            json(ActionError::Os("x".into())),
            r#"{"kind":"os","message":"x"}"#
        );
        assert!(matches!(
            serde_json::from_str(r#"{"kind":"serviceOutdated"}"#),
            Ok(ActionError::ServiceOutdated)
        ));
    }

    #[test]
    fn a_tree_report_keeps_whether_updating_the_service_would_help() {
        let mut report = TreeKillReport::default();
        report.note(Ok(()));
        report.note(Err(ActionError::NotFound));
        report.note(Err(ActionError::AccessDenied));
        // Gone or denied for good: an update would not help.
        assert!(!report.service_outdated);
        report.note(Err(ActionError::ServiceOutdated));
        report.note(Ok(()));
        assert_eq!((report.terminated, report.failed), (2, 3));
        assert!(report.service_outdated);
        // As the UI and the service protocol read it.
        assert_eq!(
            serde_json::to_string(&report).unwrap(),
            r#"{"terminated":2,"failed":3,"criticalityUnknown":0,"serviceOutdated":true}"#
        );
    }

    #[test]
    fn cpu_cap_rate_is_hundredths_of_a_percent_in_range() {
        use super::cpu_rate_value;
        assert_eq!(cpu_rate_value(10), Some(1000));
        assert_eq!(cpu_rate_value(50), Some(5000));
        assert_eq!(cpu_rate_value(95), Some(9500));
        assert_eq!(cpu_rate_value(100), Some(10000));
        assert_eq!(cpu_rate_value(0), None);
        assert_eq!(cpu_rate_value(101), None);
    }
}
