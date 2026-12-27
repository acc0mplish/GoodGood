use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
use std::sync::{Arc, OnceLock};
use windows::Win32::System::Services::*;
use windows::Win32::System::Threading::SetEvent;
use windows::core::{PCWSTR, PWSTR};

use crate::util::{Handle, Result, wide, win};

static STOP: OnceLock<Arc<Handle>> = OnceLock::new();
static STOP_REQUESTED: AtomicBool = AtomicBool::new(false);
static STATUS: AtomicIsize = AtomicIsize::new(0);

pub fn dispatch() -> Result<()> {
    let mut name = wide(crate::SERVICE_NAME);
    let table = [
        SERVICE_TABLE_ENTRYW {
            lpServiceName: PWSTR(name.as_mut_ptr()),
            lpServiceProc: Some(main),
        },
        SERVICE_TABLE_ENTRYW::default(),
    ];
    unsafe { StartServiceCtrlDispatcherW(table.as_ptr()) }.map_err(win)
}

unsafe extern "system" fn control(
    code: u32,
    _: u32,
    _: *mut std::ffi::c_void,
    _: *mut std::ffi::c_void,
) -> u32 {
    match code {
        SERVICE_CONTROL_STOP | SERVICE_CONTROL_SHUTDOWN => {
            STOP_REQUESTED.store(true, Ordering::Release);
            let handle = SERVICE_STATUS_HANDLE(STATUS.load(Ordering::Acquire) as *mut _);
            report(handle, SERVICE_STOP_PENDING, 0);
            if let Some(event) = STOP.get() {
                unsafe {
                    let _ = SetEvent(event.0);
                }
            }
            0
        }
        SERVICE_CONTROL_INTERROGATE => 0,
        _ => 120,
    }
}

fn report(handle: SERVICE_STATUS_HANDLE, state: SERVICE_STATUS_CURRENT_STATE, error: u32) {
    let status = SERVICE_STATUS {
        dwServiceType: SERVICE_WIN32_OWN_PROCESS,
        dwCurrentState: state,
        dwControlsAccepted: if state == SERVICE_RUNNING {
            SERVICE_ACCEPT_STOP | SERVICE_ACCEPT_SHUTDOWN
        } else {
            0
        },
        dwWin32ExitCode: error,
        dwCheckPoint: u32::from(state == SERVICE_START_PENDING || state == SERVICE_STOP_PENDING),
        dwWaitHint: if state == SERVICE_START_PENDING || state == SERVICE_STOP_PENDING {
            30_000
        } else {
            0
        },
        ..Default::default()
    };
    unsafe {
        let _ = SetServiceStatus(handle, &status);
    }
}

unsafe extern "system" fn main(_: u32, _: *mut PWSTR) {
    let Ok(handle) = (unsafe {
        RegisterServiceCtrlHandlerExW(
            PCWSTR(wide(crate::SERVICE_NAME).as_ptr()),
            Some(control),
            None,
        )
    }) else {
        return;
    };
    report(handle, SERVICE_START_PENDING, 0);
    STATUS.store(handle.0 as isize, Ordering::Release);
    let result = (|| {
        let stop = Arc::new(crate::pipe::event()?);
        let _ = STOP.set(stop.clone());
        let dir = crate::install::directory()?;
        let _parent = crate::security::protect_directory(dir.parent().ok_or(87u32)?)?;
        let _guard = crate::security::protect_directory(&dir)?;
        let owner = crate::install::owner(&dir)?;
        // A recovery conflict must not take the unrelated broker offline.
        let _ = crate::taskmgr::reconcile(&dir);
        crate::security::allow_process_query(&owner)?;
        goodgood_core::privilege::raise_self_priority();
        goodgood_core::privilege::enable_debug_privilege();
        // ETW sessions survive crashes; this build owns only this service name.
        goodgood_core::net_process::stop_session(crate::network::SESSION);
        let serve_result = crate::pipe::serve(crate::PIPE_NAME, owner, stop, || {
            report(handle, SERVICE_RUNNING, 0)
        });
        // A stop, also at shutdown, clears the hardware probes still settling.
        crate::sensors::guard::stopped();
        // Ensure the kernel ETW session is stopped even if a detached IPC worker
        // still holds a context when reporting SERVICE_STOPPED.
        goodgood_core::net_process::stop_session(crate::network::SESSION);
        serve_result
    })();
    let stop_requested = STOP_REQUESTED.load(Ordering::Acquire);
    if let Err(code) = &result
        && stop_requested
    {
        goodgood_core::diagnostics::warn("service stop", goodgood_core::diagnostics::code(*code));
    }
    report(
        handle,
        SERVICE_STOPPED,
        service_exit_code(&result, stop_requested),
    );
}

/// After a requested stop (including shutdown) a failure is reported as zero
/// so the SCM does not run the failure actions and restart the service.
fn service_exit_code(result: &Result<()>, stop_requested: bool) -> u32 {
    match result {
        Ok(()) => 0,
        Err(_) if stop_requested => 0,
        Err(code) => *code,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_clean_stop_reports_zero_and_a_failed_start_reports_its_error() {
        assert_eq!(service_exit_code(&Ok(()), false), 0);
        assert_eq!(service_exit_code(&Err(5), false), 5);
    }

    #[test]
    fn a_requested_stop_reports_zero_even_after_a_failure() {
        assert_eq!(service_exit_code(&Err(5), true), 0);
        assert_eq!(service_exit_code(&Ok(()), true), 0);
    }
}
