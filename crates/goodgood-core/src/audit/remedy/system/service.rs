//! The start type and running state of one service. `crate::services` answers
//! in translated text; a remedy needs the Win32 code and the dependents.

use std::time::{Duration, Instant};

use windows::Win32::System::Services::{
    ChangeServiceConfig2W, ChangeServiceConfigW, CloseServiceHandle, ControlService,
    ENUM_SERVICE_TYPE, EnumDependentServicesW, OpenSCManagerW, OpenServiceW, QUERY_SERVICE_CONFIGW,
    QueryServiceConfig2W, QueryServiceConfigW, QueryServiceStatus, SC_HANDLE, SC_MANAGER_CONNECT,
    SERVICE_ACTIVE, SERVICE_CHANGE_CONFIG, SERVICE_CONFIG_DELAYED_AUTO_START_INFO,
    SERVICE_CONTROL_STOP, SERVICE_DELAYED_AUTO_START_INFO, SERVICE_ENUMERATE_DEPENDENTS,
    SERVICE_ERROR, SERVICE_NO_CHANGE, SERVICE_QUERY_CONFIG, SERVICE_QUERY_STATUS, SERVICE_START,
    SERVICE_START_TYPE, SERVICE_STATUS, SERVICE_STOP, StartServiceW,
};
use windows::core::PCWSTR;

use super::super::{Error, ServiceSetting, Setting, Start};
use super::{ERROR_INVALID_DATA, ERROR_INVALID_PARAMETER, win32};
use crate::util::{AlignedBuf, wide};

const TIMEOUT: Duration = Duration::from_secs(30);

const ERROR_DEPENDENT_SERVICES_RUNNING: u32 = 1051;
const ERROR_SERVICE_REQUEST_TIMEOUT: u32 = 1053;
const ERROR_SERVICE_ALREADY_RUNNING: u32 = 1056;
const ERROR_SERVICE_DOES_NOT_EXIST: u32 = 1060;
const ERROR_SERVICE_CANNOT_ACCEPT_CTRL: u32 = 1061;
const ERROR_SERVICE_NOT_ACTIVE: u32 = 1062;
const ERROR_MORE_DATA: u32 = 234;

const STOPPED: u32 = 1;
const RUNNING: u32 = 4;
const ACCEPTS_STOP: u32 = 0x1;

struct Handle(SC_HANDLE);

impl Drop for Handle {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseServiceHandle(self.0);
        }
    }
}

fn failed(operation: &'static str) -> impl Fn(windows::core::Error) -> Error {
    move |error| Error::new(operation, win32(&error))
}

/// `None` when the service is not installed.
fn open(name: &str, access: u32) -> Result<Option<Handle>, Error> {
    let manager = Handle(
        unsafe { OpenSCManagerW(PCWSTR::null(), PCWSTR::null(), SC_MANAGER_CONNECT) }
            .map_err(failed("service.open"))?,
    );
    let name = wide(name);
    match unsafe { OpenServiceW(manager.0, PCWSTR(name.as_ptr()), access) } {
        Ok(service) => Ok(Some(Handle(service))),
        Err(error) if win32(&error) == ERROR_SERVICE_DOES_NOT_EXIST => Ok(None),
        Err(error) => Err(failed("service.open")(error)),
    }
}

fn installed(name: &str, access: u32) -> Result<Handle, Error> {
    open(name, access)?.ok_or(Error::new("service.open", ERROR_SERVICE_DOES_NOT_EXIST))
}

fn status(service: &Handle) -> Result<SERVICE_STATUS, Error> {
    let mut status = SERVICE_STATUS::default();
    unsafe { QueryServiceStatus(service.0, &mut status) }.map_err(failed("service.query"))?;
    Ok(status)
}

fn start_type(service: &Handle) -> Result<Start, Error> {
    let query = failed("service.query");
    let mut needed = 0u32;
    let _ = unsafe { QueryServiceConfigW(service.0, None, 0, &mut needed) };
    let mut buffer = AlignedBuf::with_capacity(needed.max(1) as usize);
    let config = buffer.as_mut_ptr().cast::<QUERY_SERVICE_CONFIGW>();
    unsafe { QueryServiceConfigW(service.0, Some(config), needed, &mut needed) }.map_err(&query)?;
    match unsafe { (*config).dwStartType.0 } {
        2 => {
            // Not knowing the delay would lose it on the way back.
            let mut info = SERVICE_DELAYED_AUTO_START_INFO::default();
            let bytes = unsafe {
                std::slice::from_raw_parts_mut(
                    (&raw mut info).cast::<u8>(),
                    size_of::<SERVICE_DELAYED_AUTO_START_INFO>(),
                )
            };
            unsafe {
                QueryServiceConfig2W(
                    service.0,
                    SERVICE_CONFIG_DELAYED_AUTO_START_INFO,
                    Some(bytes),
                    &mut needed,
                )
            }
            .map_err(&query)?;
            Ok(if info.fDelayedAutostart.as_bool() {
                Start::AutoDelayed
            } else {
                Start::Auto
            })
        }
        3 => Ok(Start::Manual),
        4 => Ok(Start::Disabled),
        // Boot and system drivers are not services a remedy switches.
        _ => Err(Error::new("service.query", ERROR_INVALID_DATA)),
    }
}

/// A paused or changing service is neither, and could not be put back.
fn running(state: u32) -> Result<bool, Error> {
    match state {
        RUNNING => Ok(true),
        STOPPED => Ok(false),
        _ => Err(Error::new(
            "service.query",
            ERROR_SERVICE_CANNOT_ACCEPT_CTRL,
        )),
    }
}

pub(super) fn read(name: &str) -> Result<Setting, Error> {
    let Some(service) = open(name, SERVICE_QUERY_CONFIG | SERVICE_QUERY_STATUS)? else {
        return Ok(Setting::Missing);
    };
    Ok(Setting::Service(ServiceSetting {
        start: start_type(&service)?,
        running: running(status(&service)?.dwCurrentState.0)?,
    }))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Step {
    SetStart(Start),
    Run,
    Stop,
}

fn steps(now: ServiceSetting, wanted: ServiceSetting) -> Vec<Step> {
    let mut steps = Vec::new();
    let mut start = now.start;
    let mut set = |steps: &mut Vec<Step>, to| {
        if start != to {
            steps.push(Step::SetStart(to));
            start = to;
        }
    };
    if wanted.running && !now.running {
        // A disabled service cannot be started, though one may still be
        // running: start it as manual and disable it afterwards.
        let first = if wanted.start == Start::Disabled {
            Start::Manual
        } else {
            wanted.start
        };
        set(&mut steps, first);
        steps.push(Step::Run);
        set(&mut steps, wanted.start);
    } else {
        // The start type first: a stopped service must not come back.
        set(&mut steps, wanted.start);
        if now.running && !wanted.running {
            steps.push(Step::Stop);
        }
    }
    steps
}

fn set_start(name: &str, start: Start) -> Result<(), Error> {
    let change = failed("service.config");
    let service = installed(name, SERVICE_CHANGE_CONFIG)?;
    let code = match start {
        Start::Auto | Start::AutoDelayed => 2,
        Start::Manual => 3,
        Start::Disabled => 4,
    };
    unsafe {
        ChangeServiceConfigW(
            service.0,
            ENUM_SERVICE_TYPE(SERVICE_NO_CHANGE),
            SERVICE_START_TYPE(code),
            SERVICE_ERROR(SERVICE_NO_CHANGE),
            PCWSTR::null(),
            PCWSTR::null(),
            None,
            PCWSTR::null(),
            PCWSTR::null(),
            PCWSTR::null(),
            PCWSTR::null(),
        )
    }
    .map_err(&change)?;
    if matches!(start, Start::Auto | Start::AutoDelayed) {
        let info = SERVICE_DELAYED_AUTO_START_INFO {
            fDelayedAutostart: (start == Start::AutoDelayed).into(),
        };
        unsafe {
            ChangeServiceConfig2W(
                service.0,
                SERVICE_CONFIG_DELAYED_AUTO_START_INFO,
                Some((&raw const info).cast()),
            )
        }
        .map_err(&change)?;
    }
    Ok(())
}

/// Refuses, before anything is written, a stop that would fail or take other
/// services with it.
fn may_stop(name: &str) -> Result<(), Error> {
    let service = installed(name, SERVICE_QUERY_STATUS | SERVICE_ENUMERATE_DEPENDENTS)?;
    let (mut needed, mut count) = (0u32, 0u32);
    // Without a buffer this succeeds only when no dependent is active.
    let dependents = unsafe {
        EnumDependentServicesW(service.0, SERVICE_ACTIVE, None, 0, &mut needed, &mut count)
    };
    match dependents {
        Ok(()) => {}
        Err(error) if win32(&error) == ERROR_MORE_DATA => {
            return Err(Error::new("service.stop", ERROR_DEPENDENT_SERVICES_RUNNING));
        }
        Err(error) => return Err(failed("service.query")(error)),
    }
    if status(&service)?.dwControlsAccepted & ACCEPTS_STOP == 0 {
        return Err(Error::new("service.stop", ERROR_SERVICE_CANNOT_ACCEPT_CTRL));
    }
    Ok(())
}

fn wait_for(service: &Handle, wanted: u32, operation: &'static str) -> Result<(), Error> {
    let deadline = Instant::now() + TIMEOUT;
    loop {
        let now = status(service)?;
        if now.dwCurrentState.0 == wanted {
            return Ok(());
        }
        // A service that gave up starting is not going to run.
        if wanted == RUNNING && now.dwCurrentState.0 == STOPPED {
            return Err(Error::new(operation, now.dwWin32ExitCode));
        }
        if Instant::now() >= deadline {
            return Err(Error::new(operation, ERROR_SERVICE_REQUEST_TIMEOUT));
        }
        std::thread::sleep(Duration::from_millis(200));
    }
}

fn run(name: &str) -> Result<(), Error> {
    let service = installed(name, SERVICE_START | SERVICE_QUERY_STATUS)?;
    match unsafe { StartServiceW(service.0, None) } {
        Err(error) if win32(&error) != ERROR_SERVICE_ALREADY_RUNNING => {
            Err(failed("service.start")(error))
        }
        _ => wait_for(&service, RUNNING, "service.start"),
    }
}

fn stop(name: &str) -> Result<(), Error> {
    let service = installed(name, SERVICE_STOP | SERVICE_QUERY_STATUS)?;
    let mut status = SERVICE_STATUS::default();
    match unsafe { ControlService(service.0, SERVICE_CONTROL_STOP, &mut status) } {
        Err(error) if win32(&error) != ERROR_SERVICE_NOT_ACTIVE => {
            Err(failed("service.stop")(error))
        }
        _ => wait_for(&service, STOPPED, "service.stop"),
    }
}

pub(super) fn write(name: &str, setting: &Setting) -> Result<(), Error> {
    let now = read(name)?;
    let (now, wanted) = match (now, setting) {
        // A service that is not installed stays so; one that is stays too.
        (Setting::Missing, Setting::Missing) => return Ok(()),
        (Setting::Missing, _) => {
            return Err(Error::new("service.open", ERROR_SERVICE_DOES_NOT_EXIST));
        }
        (Setting::Service(now), Setting::Service(wanted)) => (now, *wanted),
        _ => return Err(Error::new("service.config", ERROR_INVALID_PARAMETER)),
    };
    let steps = steps(now, wanted);
    if steps.contains(&Step::Stop) {
        may_stop(name)?;
    }
    steps.into_iter().try_for_each(|step| match step {
        Step::SetStart(start) => set_start(name, start),
        Step::Run => run(name),
        Step::Stop => stop(name),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn setting(start: Start, running: bool) -> ServiceSetting {
        ServiceSetting { start, running }
    }

    #[test]
    fn a_service_is_disabled_before_it_is_stopped() {
        assert_eq!(
            steps(setting(Start::Auto, true), setting(Start::Disabled, false)),
            [Step::SetStart(Start::Disabled), Step::Stop]
        );
        assert_eq!(
            steps(
                setting(Start::Disabled, false),
                setting(Start::Disabled, false)
            ),
            []
        );
    }

    #[test]
    fn what_ran_is_started_again_even_if_it_was_disabled() {
        assert_eq!(
            steps(
                setting(Start::Disabled, false),
                setting(Start::AutoDelayed, true)
            ),
            [Step::SetStart(Start::AutoDelayed), Step::Run]
        );
        assert_eq!(
            steps(
                setting(Start::Disabled, false),
                setting(Start::Disabled, true)
            ),
            [
                Step::SetStart(Start::Manual),
                Step::Run,
                Step::SetStart(Start::Disabled)
            ]
        );
        assert_eq!(
            steps(setting(Start::Manual, false), setting(Start::Manual, true)),
            [Step::Run]
        );
    }

    #[test]
    fn a_paused_service_is_not_taken_for_running_or_stopped() {
        for state in [2, 3, 5, 6, 7] {
            assert!(running(state).is_err(), "{state}");
        }
    }

    #[test]
    fn an_absent_service_is_missing_and_a_present_one_is_read() {
        assert_eq!(read("GoodGoodTestNotThere"), Ok(Setting::Missing));
        assert!(matches!(
            read("EventLog"),
            Ok(Setting::Service(ServiceSetting { running: true, .. }))
        ));
    }
}
