use std::fs::{self, OpenOptions};
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::FromRawHandle;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use goodgood_core::tr;
use serde::Serialize;
use windows::Win32::Foundation::{ERROR_SERVICE_DOES_NOT_EXIST, HANDLE, WAIT_OBJECT_0};
use windows::Win32::Storage::FileSystem::{
    CREATE_NEW, CreateDirectoryW, CreateFileW, FILE_ATTRIBUTE_NORMAL, FILE_GENERIC_WRITE,
    FILE_SHARE_READ,
};
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::System::Services::*;
use windows::Win32::System::Threading::{
    GetExitCodeProcess, INFINITE, OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject,
};
use windows::Win32::UI::Shell::{
    FOLDERID_ProgramFiles, KF_FLAG_DEFAULT, SEE_MASK_NOASYNC, SEE_MASK_NOCLOSEPROCESS,
    SHELLEXECUTEINFOW, SHGetKnownFolderPath, ShellExecuteExW,
};
use windows::Win32::UI::WindowsAndMessaging::SW_HIDE;
use windows::core::{BOOL, PCWSTR, PWSTR};

use crate::security;
use crate::util::{
    FOREIGN_SERVICE, Handle, OTHER_OWNER, Result, TASK_MANAGER_FOLLOW, UNSAFE_PATH, io, message,
    wide, win,
};

static MANAGING: AtomicBool = AtomicBool::new(false);
const OWNER_FILE: &str = "owner.sid";
const LOCK_FILE: &str = "install.lock";

#[derive(Default)]
struct StoppedFailure(Option<(u32, u32)>);

impl StoppedFailure {
    fn observe(&mut self, status: Option<&SERVICE_STATUS_PROCESS>) -> Option<(u32, u32)> {
        // 1077 is the normal initial status of a service that has never run.
        let failure = status
            .filter(|s| {
                s.dwCurrentState == SERVICE_STOPPED && !matches!(s.dwWin32ExitCode, 0 | 1077)
            })
            .map(|s| (s.dwWin32ExitCode, s.dwServiceSpecificExitCode));
        let changed = std::mem::replace(&mut self.0, failure) != failure;
        failure.filter(|_| changed)
    }
}

fn note_state(status: Option<&SERVICE_STATUS_PROCESS>) {
    static STOPPED: Mutex<StoppedFailure> = Mutex::new(StoppedFailure(None));
    // SCM retains the last exit code until the next start. Polling that same
    // stopped state is not another failure; recovery re-arms the observation.
    let failure = STOPPED.lock().unwrap().observe(status);
    if let Some((code, specific)) = failure {
        goodgood_core::diagnostics::warn(
            "privileged service stopped",
            format!(
                "{}; service_specific_exit={specific}",
                goodgood_core::diagnostics::code(code),
            ),
        );
    }
}

struct Service(SC_HANDLE);
impl Drop for Service {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseServiceHandle(self.0);
        }
    }
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ServiceStatus {
    pub state: &'static str,
    pub authorized: bool,
    pub version: Option<String>,
    pub error: Option<String>,
    /// The running service speaks another protocol (`error` says so too):
    /// updating it is what reconnects, unlike a failure that may pass.
    pub incompatible: bool,
    #[serde(skip)]
    pub(crate) error_code: Option<u32>,
}

pub(crate) fn directory() -> Result<PathBuf> {
    let raw = unsafe { SHGetKnownFolderPath(&FOLDERID_ProgramFiles, KF_FLAG_DEFAULT, None) }
        .map_err(win)?;
    let base = unsafe { raw.to_string() }.map_err(|_| 87u32);
    unsafe {
        CoTaskMemFree(Some(raw.0.cast()));
    }
    Ok(PathBuf::from(base?).join(if cfg!(debug_assertions) {
        "GoodGood Privileged Dev"
    } else {
        "GoodGood Privileged"
    }))
}

pub(crate) fn owner(dir: &Path) -> Result<String> {
    let path = dir.join(OWNER_FILE);
    let _guard = security::protect_directory(&path)?;
    if fs::metadata(&path).map_err(io)?.len() > 184 {
        return Err(87);
    }
    let sid = fs::read_to_string(path).map_err(io)?;
    security::validate_sid(&sid)?;
    Ok(sid)
}

fn scm(access: u32) -> Result<Service> {
    crate::util::stage(
        "service OpenSCManagerW",
        unsafe { OpenSCManagerW(None, None, access) }
            .map(Service)
            .map_err(win),
    )
}

fn open(manager: &Service, access: u32) -> Result<Option<Service>> {
    match unsafe {
        OpenServiceW(
            manager.0,
            PCWSTR(wide(crate::SERVICE_NAME).as_ptr()),
            access,
        )
    } {
        Ok(h) => Ok(Some(Service(h))),
        Err(e) if e.code() == ERROR_SERVICE_DOES_NOT_EXIST.to_hresult() => {
            note_state(None);
            Ok(None)
        }
        Err(e) => crate::util::stage("service OpenServiceW", Err(win(e))),
    }
}

fn query(service: &Service) -> Result<SERVICE_STATUS_PROCESS> {
    let mut status = SERVICE_STATUS_PROCESS::default();
    let mut needed = 0;
    unsafe {
        QueryServiceStatusEx(
            service.0,
            SC_STATUS_PROCESS_INFO,
            Some(std::slice::from_raw_parts_mut(
                (&mut status as *mut SERVICE_STATUS_PROCESS).cast(),
                std::mem::size_of::<SERVICE_STATUS_PROCESS>(),
            )),
            &mut needed,
        )
    }
    .map_err(win)
    .inspect_err(|code| {
        goodgood_core::diagnostics::warn(
            "service QueryServiceStatusEx",
            goodgood_core::diagnostics::code(*code),
        )
    })?;
    note_state(Some(&status));
    Ok(status)
}

/// Refuse an unrelated same-name service, even when an administrator invokes
/// the helper. Only versioned copies under our pinned protected folder qualify.
fn binary(service: &Service, dir: &Path) -> Result<PathBuf> {
    let mut needed = 0;
    unsafe {
        let _ = QueryServiceConfigW(service.0, None, 0, &mut needed);
    }
    if needed == 0 || needed > 64 * 1024 {
        return Err(FOREIGN_SERVICE);
    }
    let mut data = vec![0u64; (needed as usize).div_ceil(8)];
    let config = data.as_mut_ptr().cast::<QUERY_SERVICE_CONFIGW>();
    unsafe { QueryServiceConfigW(service.0, Some(config), needed, &mut needed) }.map_err(win)?;
    let config = unsafe { &*config };
    let command = unsafe { config.lpBinaryPathName.to_string() }.map_err(|_| FOREIGN_SERVICE)?;
    let account = unsafe { config.lpServiceStartName.to_string() }.map_err(|_| FOREIGN_SERVICE)?;
    if config.dwServiceType != SERVICE_WIN32_OWN_PROCESS
        || !account.eq_ignore_ascii_case("LocalSystem")
    {
        return Err(FOREIGN_SERVICE);
    }
    let path = command
        .strip_prefix('"')
        .and_then(|s| s.strip_suffix(&format!("\" {}", crate::SERVICE_ARG)))
        .ok_or(FOREIGN_SERVICE)?;
    let path = PathBuf::from(path);
    let filename = path
        .file_name()
        .and_then(|s| s.to_str())
        .ok_or(FOREIGN_SERVICE)?;
    if path.parent() != Some(dir)
        || !filename.starts_with("goodgood-service-")
        || !filename.ends_with(".exe")
    {
        return Err(FOREIGN_SERVICE);
    }
    Ok(path)
}

pub fn status() -> std::result::Result<ServiceStatus, String> {
    crate::util::stage("privileged service status", inspect()).map_err(message)
}

fn inspect() -> Result<ServiceStatus> {
    let manager = scm(SC_MANAGER_CONNECT)?;
    let Some(service) = open(&manager, SERVICE_QUERY_STATUS | SERVICE_QUERY_CONFIG)? else {
        return Ok(ServiceStatus {
            state: "notInstalled",
            authorized: false,
            version: None,
            error: None,
            incompatible: false,
            error_code: None,
        });
    };
    let dir = directory()?;
    binary(&service, &dir)?;
    let protected = (|| {
        let parent = security::protect_directory(dir.parent().ok_or(87u32)?)?;
        let guard = security::protect_directory(&dir)?;
        Ok((parent, guard))
    })();
    let _pins = match protected {
        Ok(pins) => pins,
        Err(code) => {
            return Ok(ServiceStatus {
                state: "unavailable",
                authorized: false,
                version: None,
                error: Some(message(code)),
                incompatible: false,
                error_code: Some(code),
            });
        }
    };
    let authorized = owner(&dir)? == security::current_sid()?;
    let s = query(&service)?;
    let mut status = ServiceStatus {
        state: match s.dwCurrentState {
            SERVICE_RUNNING => "running",
            SERVICE_STOPPED => "stopped",
            SERVICE_START_PENDING => "startPending",
            SERVICE_STOP_PENDING => "stopPending",
            _ => "unavailable",
        },
        authorized,
        version: None,
        error: None,
        incompatible: false,
        error_code: None,
    };
    if s.dwCurrentState == SERVICE_RUNNING && authorized {
        note_ping(
            &mut status,
            crate::pipe::request(crate::PIPE_NAME, s.dwProcessId, crate::Operation::Ping),
        );
    } else if !authorized {
        status.error_code = Some(OTHER_OWNER);
        status.error = Some(message(OTHER_OWNER));
    } else if s.dwCurrentState == SERVICE_STOPPED && !matches!(s.dwWin32ExitCode, 0 | 1077) {
        status.error_code = Some(s.dwWin32ExitCode);
        status.error = Some(message(s.dwWin32ExitCode));
    }
    Ok(status)
}

/// Records what a Ping of the running service of this account answered.
fn note_ping(status: &mut ServiceStatus, ping: Result<crate::Reply>) {
    let code = match ping {
        Ok(crate::Reply::Pong { version, .. }) => {
            status.version = Some(version);
            return;
        }
        // Only a service of another protocol answers a Ping otherwise.
        Ok(_) => crate::util::INCOMPATIBLE,
        Err(e) => e,
    };
    status.incompatible = matches!(
        code,
        crate::util::INCOMPATIBLE | crate::util::CLIENT_MISMATCH
    );
    status.error_code = Some(code);
    status.error = Some(message(code));
}

pub(crate) fn running_pid() -> Result<Option<u32>> {
    let manager = scm(SC_MANAGER_CONNECT)?;
    let Some(service) = open(&manager, SERVICE_QUERY_STATUS | SERVICE_QUERY_CONFIG)? else {
        return Ok(None);
    };
    let s = query(&service)?;
    if s.dwCurrentState != SERVICE_RUNNING {
        return Ok(None);
    }
    let dir = directory()?;
    let _parent = security::protect_directory(dir.parent().ok_or(87u32)?)?;
    let _guard = security::protect_directory(&dir)?;
    binary(&service, &dir)?;
    if owner(&dir)? != security::current_sid()? {
        return Ok(None);
    }
    Ok(Some(s.dwProcessId))
}

fn wait(service: &Service, wanted: SERVICE_STATUS_CURRENT_STATE) -> Result<()> {
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        let s = query(service)?;
        if s.dwCurrentState == wanted {
            return Ok(());
        }
        if wanted == SERVICE_RUNNING && s.dwCurrentState == SERVICE_STOPPED {
            goodgood_core::diagnostics::warn(
                "service stopped while starting",
                format!(
                    "state={}; win32_exit={}; service_specific_exit={}; checkpoint={}; wait_hint={}",
                    s.dwCurrentState.0,
                    s.dwWin32ExitCode,
                    s.dwServiceSpecificExitCode,
                    s.dwCheckPoint,
                    s.dwWaitHint
                ),
            );
            return Err(if s.dwWin32ExitCode == 0 {
                1067
            } else {
                s.dwWin32ExitCode
            });
        }
        if Instant::now() >= deadline {
            goodgood_core::diagnostics::warn(
                "service state transition timed out",
                format!(
                    "wanted={}; actual={}; win32_exit={}; service_specific_exit={}; checkpoint={}; wait_hint={}",
                    wanted.0,
                    s.dwCurrentState.0,
                    s.dwWin32ExitCode,
                    s.dwServiceSpecificExitCode,
                    s.dwCheckPoint,
                    s.dwWaitHint
                ),
            );
            return Err(1460);
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

fn start(service: &Service) -> Result<()> {
    if query(service)?.dwCurrentState == SERVICE_RUNNING {
        return Ok(());
    }
    crate::util::stage(
        "service StartServiceW",
        unsafe { StartServiceW(service.0, None) }.map_err(win),
    )?;
    wait(service, SERVICE_RUNNING)
}

fn stop(service: &Service) -> Result<()> {
    let status = query(service)?;
    // SERVICE_STOPPED is reported before ServiceMain returns. Keep the process
    // handle and wait for exit as well before replacing/deleting its image.
    let process = if status.dwProcessId != 0 {
        match unsafe { OpenProcess(PROCESS_SYNCHRONIZE, false, status.dwProcessId) } {
            Ok(h) => Some(Handle(h)),
            Err(e)
                if e.code() == windows::Win32::Foundation::ERROR_INVALID_PARAMETER.to_hresult() =>
            {
                None
            }
            Err(e) => return Err(win(e)),
        }
    } else {
        None
    };
    match query(service)?.dwCurrentState {
        SERVICE_STOPPED => {}
        SERVICE_STOP_PENDING => {}
        _ => {
            let mut s = SERVICE_STATUS::default();
            crate::util::stage(
                "service ControlService STOP",
                unsafe { ControlService(service.0, SERVICE_CONTROL_STOP, &mut s) }.map_err(win),
            )?;
        }
    }
    wait(service, SERVICE_STOPPED)?;
    if let Some(process) = process
        && unsafe { WaitForSingleObject(process.0, 30_000) } != WAIT_OBJECT_0
    {
        return Err(1460);
    }
    Ok(())
}

fn command(path: &Path) -> Vec<u16> {
    wide(&format!("\"{}\" {}", path.display(), crate::SERVICE_ARG))
}

fn set_binary(service: &Service, path: &Path) -> Result<()> {
    crate::util::file_stage(
        "service ChangeServiceConfigW",
        path,
        unsafe {
            ChangeServiceConfigW(
                service.0,
                SERVICE_WIN32_OWN_PROCESS,
                SERVICE_START_TYPE(SERVICE_NO_CHANGE),
                SERVICE_ERROR(SERVICE_NO_CHANGE),
                PCWSTR(command(path).as_ptr()),
                None,
                None,
                None,
                None,
                None,
                None,
            )
        }
        .map_err(win),
    )
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FailureStep {
    Restart { delay_ms: u32 },
    NoAction,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct FailurePolicy {
    pub reset_period_secs: u32,
    pub steps: [FailureStep; 4],
    pub on_non_crash: bool,
}

/// Restart after an unexpected exit three times with growing pauses, then do
/// nothing until the daily reset period passes. The trailing no-action step
/// ends the sequence because the SCM repeats the last action forever. Clean
/// stops exit with zero and are not counted as failures.
pub(crate) fn failure_policy() -> FailurePolicy {
    FailurePolicy {
        reset_period_secs: 86_400,
        steps: [
            FailureStep::Restart { delay_ms: 5_000 },
            FailureStep::Restart { delay_ms: 15_000 },
            FailureStep::Restart { delay_ms: 60_000 },
            FailureStep::NoAction,
        ],
        on_non_crash: true,
    }
}

/// Writes the failure actions to the registration. A refused policy leaves
/// the service running without it, so it is only recorded.
fn write_failure_actions(service: &Service) {
    let policy = failure_policy();
    let mut actions: Vec<SC_ACTION> = policy
        .steps
        .iter()
        .map(|step| match step {
            FailureStep::Restart { delay_ms } => SC_ACTION {
                Type: SC_ACTION_RESTART,
                Delay: *delay_ms,
            },
            FailureStep::NoAction => SC_ACTION {
                Type: SC_ACTION_NONE,
                Delay: 0,
            },
        })
        .collect();
    let failure = SERVICE_FAILURE_ACTIONSW {
        dwResetPeriod: policy.reset_period_secs,
        lpRebootMsg: PWSTR(std::ptr::null_mut()),
        lpCommand: PWSTR(std::ptr::null_mut()),
        cActions: actions.len() as u32,
        lpsaActions: actions.as_mut_ptr(),
    };
    let result = unsafe {
        ChangeServiceConfig2W(
            service.0,
            SERVICE_CONFIG_FAILURE_ACTIONS,
            Some((&failure as *const SERVICE_FAILURE_ACTIONSW).cast()),
        )
    };
    if let Err(error) = result {
        goodgood_core::diagnostics::warn(
            "service ChangeServiceConfig2W",
            goodgood_core::diagnostics::code(win(error)),
        );
    }
    let flag = SERVICE_FAILURE_ACTIONS_FLAG {
        fFailureActionsOnNonCrashFailures: BOOL::from(policy.on_non_crash),
    };
    let result = unsafe {
        ChangeServiceConfig2W(
            service.0,
            SERVICE_CONFIG_FAILURE_ACTIONS_FLAG,
            Some((&flag as *const SERVICE_FAILURE_ACTIONS_FLAG).cast()),
        )
    };
    if let Err(error) = result {
        goodgood_core::diagnostics::warn(
            "service ChangeServiceConfig2W",
            goodgood_core::diagnostics::code(win(error)),
        );
    }
}

/// Removes the failure actions before an update or removal stops the previous
/// service, so it cannot be restarted while its image is being replaced or
/// deleted. Zero actions with a pointer removes the array and reset period;
/// a null pointer would leave both in place.
fn clear_failure_actions(service: &Service) -> Result<()> {
    let mut none = [SC_ACTION {
        Type: SC_ACTION_NONE,
        Delay: 0,
    }];
    let failure = SERVICE_FAILURE_ACTIONSW {
        dwResetPeriod: 0,
        lpRebootMsg: PWSTR(std::ptr::null_mut()),
        lpCommand: PWSTR(std::ptr::null_mut()),
        cActions: 0,
        lpsaActions: none.as_mut_ptr(),
    };
    let result = unsafe {
        ChangeServiceConfig2W(
            service.0,
            SERVICE_CONFIG_FAILURE_ACTIONS,
            Some((&failure as *const SERVICE_FAILURE_ACTIONSW).cast()),
        )
    }
    .map_err(win);
    crate::util::stage("service ChangeServiceConfig2W", result)
}

fn copy_binary(dir: &Path) -> Result<PathBuf> {
    crate::util::file_stage("service executable copy", dir, copy_binary_inner(dir))
}

fn copy_binary_inner(dir: &Path) -> Result<PathBuf> {
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| 87u32)?
        .as_nanos();
    let path = dir.join(format!(
        "goodgood-service-{}-{stamp}.exe",
        std::process::id()
    ));
    let source_path = std::env::current_exe().map_err(io)?;
    let mut source = crate::util::file_stage(
        "service source executable open",
        &source_path,
        fs::File::open(&source_path).map_err(io),
    )?;
    let mut dest = new_protected_file(&path)?;
    let result = std::io::copy(&mut source, &mut dest).and_then(|_| dest.sync_all());
    drop(dest);
    if let Err(e) = result {
        goodgood_core::diagnostics::file_failure("service executable copy and flush", &path, &e);
        let _ = fs::remove_file(&path);
        return Err(io(e));
    }
    Ok(path)
}

pub(crate) fn new_protected_file(path: &Path) -> Result<fs::File> {
    let sd = security::directory_descriptor()?;
    let h = unsafe {
        CreateFileW(
            PCWSTR(wide(&path.to_string_lossy()).as_ptr()),
            FILE_GENERIC_WRITE.0,
            FILE_SHARE_READ,
            Some(&sd.attributes()),
            CREATE_NEW,
            FILE_ATTRIBUTE_NORMAL,
            None,
        )
    }
    .map_err(win)
    .inspect_err(|code| {
        goodgood_core::diagnostics::warn(
            "protected file CreateFileW",
            format!(
                "{}; path={}",
                goodgood_core::diagnostics::code(*code),
                goodgood_core::diagnostics::path(path)
            ),
        )
    })?;
    Ok(unsafe { fs::File::from_raw_handle(h.0) })
}

fn install_or_update(
    manager: &Service,
    existing: Option<&Service>,
    dir: &Path,
    sid: &str,
) -> Result<()> {
    let old = existing.map(|s| binary(s, dir)).transpose()?;
    let was_running = existing
        .map(|s| query(s).map(|q| q.dwCurrentState == SERVICE_RUNNING))
        .transpose()?
        .unwrap_or(false);
    if dir.join(OWNER_FILE).exists() && owner(dir)? != sid {
        return Err(OTHER_OWNER);
    }
    let new = copy_binary(dir)?;
    let result = (|| {
        if let Some(service) = existing {
            clear_failure_actions(service)?;
            let updated = stop(service)
                .and_then(|_| set_binary(service, &new))
                .and_then(|_| start(service));
            if let Err(e) = updated {
                // Do not delete the new binary unless rollback actually succeeds.
                let rolled_back = (|| -> Result<()> {
                    stop(service)?;
                    set_binary(service, old.as_ref().ok_or(FOREIGN_SERVICE)?)?;
                    Ok(())
                })();
                rolled_back?;
                // Re-enable failure actions only after the previous binary is
                // back in place; otherwise a failed rollback could restart the
                // failed new binary.
                write_failure_actions(service);
                if was_running {
                    start(service)?;
                }
                return Err(e);
            }
            write_failure_actions(service);
        } else {
            if !dir.join(OWNER_FILE).exists() {
                use std::io::Write;
                let mut file = new_protected_file(&dir.join(OWNER_FILE))?;
                file.write_all(sid.as_bytes())
                    .and_then(|_| file.sync_all())
                    .map_err(io)?;
            }
            let service = Service(
                unsafe {
                    CreateServiceW(
                        manager.0,
                        PCWSTR(wide(crate::SERVICE_NAME).as_ptr()),
                        PCWSTR(
                            wide(&if cfg!(debug_assertions) {
                                tr!("service.displayNameDev")
                            } else {
                                tr!("service.displayName")
                            })
                            .as_ptr(),
                        ),
                        SERVICE_ALL_ACCESS,
                        SERVICE_WIN32_OWN_PROCESS,
                        SERVICE_AUTO_START,
                        SERVICE_ERROR_NORMAL,
                        PCWSTR(command(&new).as_ptr()),
                        None,
                        None,
                        None,
                        None,
                        None,
                    )
                }
                .map_err(win)
                .inspect_err(|code| {
                    goodgood_core::diagnostics::warn(
                        "service CreateServiceW",
                        goodgood_core::diagnostics::code(*code),
                    )
                })?,
            );
            let mut desc_text = wide(&tr!("service.description"));
            let desc = SERVICE_DESCRIPTIONW {
                lpDescription: PWSTR(desc_text.as_mut_ptr()),
            };
            unsafe {
                let _ = ChangeServiceConfig2W(
                    service.0,
                    SERVICE_CONFIG_DESCRIPTION,
                    Some((&desc as *const SERVICE_DESCRIPTIONW).cast()),
                );
            }
            write_failure_actions(&service);
            if let Err(e) = start(&service) {
                stop(&service)?;
                unsafe { DeleteService(service.0) }.map_err(win)?;
                return Err(e);
            }
        }
        Ok(())
    })();
    if result.is_ok() {
        if let Some(old) = old {
            let _ = fs::remove_file(old);
        }
    } else {
        // Preserve whichever binary the SCM still references after a failed
        // rollback. A failed repair must not make the service unbootable.
        let referenced = open(manager, SERVICE_QUERY_CONFIG)?.and_then(|s| binary(&s, dir).ok());
        if referenced.as_ref() != Some(&new) {
            let _ = fs::remove_file(new);
        }
        if referenced.is_none() {
            let _ = fs::remove_file(dir.join(OWNER_FILE));
        }
    }
    result
}

pub(crate) fn run_helper(action: &str, sid: &str) -> Result<()> {
    if !matches!(action, "install" | "update" | "start" | "uninstall") {
        return Err(87);
    }
    // Uninstalling authorizes nobody, and an uninstaller may run as SYSTEM
    // (deployment tools do), whose SID is not a user account's.
    if action != "uninstall" {
        security::validate_sid(sid)?;
    }
    if !goodgood_core::privilege::is_elevated() {
        return Err(5);
    }
    if action == "uninstall" {
        return uninstall();
    }
    let manager = scm(SC_MANAGER_CONNECT | SC_MANAGER_CREATE_SERVICE)?;
    let existing = open(&manager, SERVICE_ALL_ACCESS)?;
    let dir = directory()?;
    let _parent = security::protect_directory(dir.parent().ok_or(87u32)?)?;
    if action == "install" {
        if existing.is_some() {
            return Err(1073);
        }
        let sd = security::directory_descriptor()?;
        if let Err(e) = unsafe {
            CreateDirectoryW(
                PCWSTR(wide(&dir.to_string_lossy()).as_ptr()),
                Some(&sd.attributes()),
            )
        } {
            let code = win(e);
            if code != 183 {
                return Err(code);
            }
        }
    }
    let guard = security::protect_directory(&dir)?;
    let lock = management_lock(&dir)?;
    let result = match action {
        "install" | "update" => {
            if action == "update" && existing.is_none() {
                return Err(1060);
            }
            // An enabled replacement comes along and stays on: its files are
            // apart from the service's and its launcher does not need it.
            // Anything else is restored first: never retire service/recovery
            // files while IFEO still owns them.
            let followed = action == "update"
                && crate::taskmgr::follow_update(&dir).map_err(|_| TASK_MANAGER_FOLLOW)?;
            if !followed {
                restore_task_manager(&dir)?;
            }
            install_or_update(&manager, existing.as_ref(), &dir, sid)
        }
        "start" => {
            let s = existing.as_ref().ok_or(1060u32)?;
            binary(s, &dir)?;
            if owner(&dir)? != sid {
                return Err(OTHER_OWNER);
            }
            start(s)
        }
        _ => unreachable!(),
    };
    drop(lock);
    drop(guard);
    result
}

fn management_lock(dir: &Path) -> Result<fs::File> {
    OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .share_mode(0)
        .open(dir.join(LOCK_FILE))
        .map_err(io)
        .inspect_err(|code| {
            goodgood_core::diagnostics::warn(
                "service management lock",
                format!(
                    "{}; path={}",
                    goodgood_core::diagnostics::code(*code),
                    goodgood_core::diagnostics::path(&dir.join(LOCK_FILE))
                ),
            )
        })
}

fn uninstall() -> Result<()> {
    let manager = scm(SC_MANAGER_CONNECT)?;
    let existing = open(&manager, SERVICE_ALL_ACCESS)?;
    let dir = directory()?;
    let protected = (|| {
        let parent = security::protect_directory(dir.parent().ok_or(87u32)?)?;
        let directory = security::protect_directory(&dir)?;
        Ok((parent, directory))
    })();
    let pins = match protected {
        Ok(pins) => Some(pins),
        Err(UNSAFE_PATH | 2 | 3 | 5) => None,
        Err(code) => return Err(code),
    };
    // Healthy installations retain the same lock as install/update. A
    // damaged path cannot authorize those operations, but can still revoke.
    let lock = pins.as_ref().map(|_| management_lock(&dir)).transpose()?;
    // SCM owns this configuration. Do not read authorization records from a
    // damaged directory or execute any program stored there while removing it.
    let image = existing
        .as_ref()
        .map(|service| binary(service, &dir))
        .transpose()?;
    if lock.is_some() {
        if restore_task_manager(&dir).is_err() {
            crate::taskmgr::restore_registration(&dir)
                .map_err(|_| crate::taskmgr::maintenance_error(&dir))?;
        }
    } else {
        crate::taskmgr::restore().map_err(|_| crate::taskmgr::maintenance_error(&dir))?;
    }
    if let Some(service) = existing {
        // Clearing failures is logged by clear_failure_actions; removal
        // continues because the registration is deleted anyway.
        let _ = clear_failure_actions(&service);
        stop(&service)?;
        unsafe { DeleteService(service.0) }.map_err(win)?;
    }
    if let Some(directory) = crate::cleanup::Directory::open(&dir)? {
        remove_service_files(&directory, image.as_deref())?;
        drop(lock);
        drop(pins);
        directory.remove_file(LOCK_FILE)?;
        directory.remove_empty()?;
    }
    Ok(())
}

/// Removes every known file in the service folder except the lock, which the
/// caller still holds open. Sensor probe records go with the service so a
/// later installation starts with a clean folder and no stale skip state.
fn remove_service_files(directory: &crate::cleanup::Directory, image: Option<&Path>) -> Result<()> {
    if let Some(image) = image {
        directory.remove_file(
            image
                .file_name()
                .and_then(|name| name.to_str())
                .ok_or(87u32)?,
        )?;
    }
    directory.remove_file(OWNER_FILE)?;
    for name in crate::sensors::guard::FILES {
        directory.remove_file(name)?;
    }
    Ok(())
}

/// Restores the system task manager before the service changes, then deletes
/// the interface copies nothing names any more (older versions left them).
/// The caller holds install.lock.
fn restore_task_manager(dir: &Path) -> Result<()> {
    crate::taskmgr::restore_for_maintenance(dir)
        .map_err(|_| crate::taskmgr::maintenance_error(dir))?;
    crate::taskmgr::sweep(dir);
    Ok(())
}

/// Brings an installed service to this executable, for the installer: it
/// already runs elevated after replacing goodgood.exe, so an update asks for
/// administrator rights once. The service stays with the account that
/// installed it, and an enabled task manager replacement follows along and
/// stays on. When this fails, GoodGood offers the service update when it starts.
pub(crate) fn refresh() -> Result<()> {
    if !goodgood_core::privilege::is_elevated() {
        return Err(5);
    }
    if open(&scm(SC_MANAGER_CONNECT)?, SERVICE_QUERY_STATUS)?.is_none() {
        return Ok(());
    }
    let dir = directory()?;
    let owner = {
        let _parent = security::protect_directory(dir.parent().ok_or(87u32)?)?;
        let _dir = security::protect_directory(&dir)?;
        owner(&dir)?
    };
    run_helper("update", &owner)
}

/// UAC belongs to this explicit settings action, never a background retry.
pub fn manage(action: &str) -> std::result::Result<ServiceStatus, String> {
    if !matches!(action, "install" | "update" | "start" | "uninstall") {
        return Err(message(87));
    }
    if MANAGING.swap(true, Ordering::AcqRel) {
        return Err(tr!("service.busy"));
    }
    struct Busy;
    impl Drop for Busy {
        fn drop(&mut self) {
            MANAGING.store(false, Ordering::Release);
        }
    }
    let _busy = Busy;
    let sid = crate::util::stage(
        "service management current account",
        security::current_sid(),
    )
    .map_err(message)?;
    if goodgood_core::privilege::is_elevated() {
        crate::util::stage("service management helper", run_helper(action, &sid))
            .map_err(message)?;
    } else {
        let executable = std::env::current_exe().map_err(|error| {
            goodgood_core::diagnostics::warn(
                "service helper executable",
                goodgood_core::diagnostics::io(&error),
            );
            error.to_string()
        })?;
        let exe = wide(&executable.to_string_lossy());
        let parameters = wide(&format!("{} {action} {sid}", crate::INSTALL_ARG));
        let verb = wide("runas");
        let working = directory()
            .map_err(message)?
            .parent()
            .ok_or_else(|| message(87))?
            .to_path_buf();
        let working = wide(&working.to_string_lossy());
        let mut info = SHELLEXECUTEINFOW {
            cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
            fMask: SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC,
            lpVerb: PCWSTR(verb.as_ptr()),
            lpFile: PCWSTR(exe.as_ptr()),
            lpParameters: PCWSTR(parameters.as_ptr()),
            lpDirectory: PCWSTR(working.as_ptr()),
            nShow: SW_HIDE.0,
            ..Default::default()
        };
        crate::util::file_stage(
            "service ShellExecuteExW (UAC)",
            &executable,
            unsafe { ShellExecuteExW(&mut info) }.map_err(win),
        )
        .map_err(message)?;
        if info.hProcess == HANDLE::default() {
            return Err(message(6));
        }
        let process = Handle(info.hProcess);
        if unsafe { WaitForSingleObject(process.0, INFINITE) } != WAIT_OBJECT_0 {
            return Err(message(6));
        }
        let mut exit = 0;
        crate::util::stage(
            "service GetExitCodeProcess",
            unsafe { GetExitCodeProcess(process.0, &mut exit) }.map_err(win),
        )
        .map_err(message)?;
        crate::diagnostics::collect("privileged service elevated operation", process.0, exit);
        if exit != 0 {
            return Err(message(exit));
        }
    }
    status()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::util::INCOMPATIBLE;

    #[test]
    fn stopped_state_logs_changes_and_rearms_after_recovery_or_removal() {
        let mut observed = StoppedFailure::default();
        let newly_registered = SERVICE_STATUS_PROCESS {
            dwCurrentState: SERVICE_STOPPED,
            dwWin32ExitCode: 1077,
            ..Default::default()
        };
        assert_eq!(observed.observe(Some(&newly_registered)), None);
        let mut failed = SERVICE_STATUS_PROCESS {
            dwCurrentState: SERVICE_STOPPED,
            dwWin32ExitCode: 232,
            ..Default::default()
        };
        assert_eq!(observed.observe(Some(&failed)), Some((232, 0)));
        for _ in 0..5000 {
            assert_eq!(observed.observe(Some(&failed)), None);
        }
        failed.dwWin32ExitCode = 1066;
        failed.dwServiceSpecificExitCode = 1;
        assert_eq!(observed.observe(Some(&failed)), Some((1066, 1)));
        failed.dwServiceSpecificExitCode = 2;
        assert_eq!(observed.observe(Some(&failed)), Some((1066, 2)));
        for state in [SERVICE_RUNNING, SERVICE_START_PENDING, SERVICE_STOPPED] {
            let healthy = SERVICE_STATUS_PROCESS {
                dwCurrentState: state,
                ..Default::default()
            };
            assert_eq!(observed.observe(Some(&healthy)), None);
            assert_eq!(observed.observe(Some(&failed)), Some((1066, 2)));
            assert_eq!(observed.observe(Some(&failed)), None);
        }
        assert_eq!(observed.observe(None), None);
        assert_eq!(observed.observe(Some(&failed)), Some((1066, 2)));
    }

    fn pinged(ping: Result<crate::Reply>) -> ServiceStatus {
        let mut status = ServiceStatus {
            state: "running",
            authorized: true,
            version: None,
            error: None,
            incompatible: false,
            error_code: None,
        };
        note_ping(&mut status, ping);
        status
    }

    #[test]
    fn a_ping_tells_an_incompatible_service_from_a_failed_one() {
        let connected = pinged(Ok(crate::Reply::Pong {
            version: "0.2.0".into(),
            protocol: crate::PROTOCOL,
            diagnostics: None,
            sensor_driver_version: None,
        }));
        assert_eq!(connected.version.as_deref(), Some("0.2.0"));
        assert!(connected.error.is_none() && !connected.incompatible);

        // Another protocol, refused by the pipe or answered with something else.
        for ping in [Err(INCOMPATIBLE), Ok(crate::Reply::Done)] {
            let status = pinged(ping);
            assert!(status.incompatible);
            assert_eq!(status.error, Some(message(INCOMPATIBLE)));
            assert!(status.version.is_none());
        }

        // The protocol matches but the client executable does not: the same
        // update flow applies.
        let denied = pinged(Err(crate::util::CLIENT_MISMATCH));
        assert!(denied.incompatible);
        assert_eq!(denied.error, Some(message(crate::util::CLIENT_MISMATCH)));
        assert!(denied.version.is_none());

        // A broken pipe or a timeout may pass: still an error, not incompatible.
        for code in [109, 1460] {
            let status = pinged(Err(code));
            assert!(!status.incompatible);
            assert_eq!(status.error, Some(message(code)));
        }
    }

    #[test]
    fn uninstall_removes_sensor_probe_records_and_leaves_the_folder_empty() {
        let root = std::env::temp_dir().join(format!(
            "goodgood-uninstall-{}",
            crate::taskmgr::id().unwrap()
        ));
        let dir = root.join("runtime");
        fs::create_dir(&root).unwrap();
        fs::create_dir(&dir).unwrap();
        let image = "goodgood-service-123-456.exe";
        for name in [image, OWNER_FILE, LOCK_FILE] {
            fs::write(dir.join(name), b"service").unwrap();
        }
        for name in crate::sensors::guard::FILES {
            fs::write(dir.join(name), b"{}").unwrap();
        }
        let pinned = crate::cleanup::Directory::open(&dir).unwrap().unwrap();
        remove_service_files(&pinned, Some(Path::new(image))).unwrap();
        pinned.remove_file(LOCK_FILE).unwrap();
        assert!(pinned.names(|_| true).unwrap().is_empty());
        pinned.remove_empty().unwrap();
        assert!(!dir.exists());
        fs::remove_dir(&root).unwrap();
    }

    #[test]
    fn failure_policy_restarts_three_times_then_stops_and_resets_daily() {
        let policy = failure_policy();
        assert_eq!(policy.reset_period_secs, 86_400);
        assert_eq!(
            policy.steps,
            [
                FailureStep::Restart { delay_ms: 5_000 },
                FailureStep::Restart { delay_ms: 15_000 },
                FailureStep::Restart { delay_ms: 60_000 },
                FailureStep::NoAction,
            ]
        );
        assert!(policy.on_non_crash);
    }
}
