//! Windows services and drivers through the Service Control Manager.
//!
//! Status for every service is one `EnumServicesStatusExW` call; drivers are
//! enumerated separately only when asked for. Static configuration (start
//! type, binary path, description) costs three RPCs per service, so it is
//! cached and refreshed only occasionally. Drivers are read-only.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use windows::Win32::Foundation::{
    ERROR_ACCESS_DENIED, ERROR_FILE_NOT_FOUND, ERROR_MORE_DATA, ERROR_PATH_NOT_FOUND, ERROR_SUCCESS,
};
use windows::Win32::System::Registry::{
    HKEY, HKEY_LOCAL_MACHINE, KEY_READ, RegCloseKey, RegLoadMUIStringW, RegOpenKeyExW,
};
use windows::Win32::System::Services::{
    ChangeServiceConfig2W, ChangeServiceConfigW, CloseServiceHandle, ControlService,
    ENUM_SERVICE_STATUS_PROCESSW, ENUM_SERVICE_STATUSW, ENUM_SERVICE_TYPE, EnumDependentServicesW,
    EnumServicesStatusExW, OpenSCManagerW, OpenServiceW, QUERY_SERVICE_CONFIGW,
    QueryServiceConfig2W, QueryServiceConfigW, QueryServiceStatusEx, SC_ENUM_PROCESS_INFO,
    SC_HANDLE, SC_MANAGER_CONNECT, SC_MANAGER_ENUMERATE_SERVICE, SC_STATUS_PROCESS_INFO,
    SERVICE_CHANGE_CONFIG, SERVICE_CONFIG_DELAYED_AUTO_START_INFO, SERVICE_CONFIG_DESCRIPTION,
    SERVICE_CONTROL_STOP, SERVICE_DELAYED_AUTO_START_INFO, SERVICE_DESCRIPTIONW, SERVICE_DRIVER,
    SERVICE_ERROR, SERVICE_NO_CHANGE, SERVICE_QUERY_CONFIG, SERVICE_QUERY_STATUS, SERVICE_START,
    SERVICE_START_TYPE, SERVICE_STATE_ALL, SERVICE_STATUS, SERVICE_STATUS_PROCESS, SERVICE_STOP,
    SERVICE_WIN32, StartServiceW,
};
use windows::core::{PCWSTR, PWSTR};

use crate::actions::ActionError;
use crate::tr;
use crate::util::{AlignedBuf, from_wide, wide};

const CONFIG_TTL: Duration = Duration::from_secs(60);
const SERVICE_ACCEPT_STOP: u32 = 0x1;
const SERVICE_WIN32_SHARE_PROCESS: u32 = 0x20;
const SERVICE_STOPPED: u32 = 1;
const SERVICE_KERNEL_DRIVER: u32 = 0x1;
const SERVICE_FILE_SYSTEM_DRIVER: u32 = 0x2;
const SERVICE_ADAPTER: u32 = 0x4;
const SERVICE_RECOGNIZER_DRIVER: u32 = 0x8;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ServiceInfo {
    /// Key name, e.g. `Dnscache`.
    pub name: String,
    pub display_name: String,
    /// `service` | `kernelDriver` | `fileSystemDriver`.
    pub kind: &'static str,
    pub description: Option<Arc<str>>,
    /// `stopped` | `startPending` | `stopPending` | `running` | `continuePending` | `pausePending` | `paused`
    pub state: &'static str,
    /// `boot` | `system` | `auto` | `autoDelayed` | `manual` | `disabled`
    pub start_type: Option<&'static str>,
    /// Hosting process; 0 when not running.
    pub pid: u32,
    /// Command line of the service binary.
    pub path: Option<Arc<str>>,
    pub account: Option<Arc<str>>,
    pub can_stop: bool,
    /// Shares its process with other services (svchost).
    pub shared: bool,
}

/// One entry of a service's required dependencies: another service or a load
/// order group (`+Name` in the service configuration).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ServiceDependency {
    pub name: String,
    pub group: bool,
}

/// The dependency relation of one service, read from the SCM on demand.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ServiceDependencies {
    pub name: String,
    /// Services and load order groups this service needs before it can start.
    pub required: Vec<ServiceDependency>,
    /// `ok` | `denied` | `missing` | `unavailable`.
    pub required_state: &'static str,
    /// Services that depend on this service, directly or indirectly, in the
    /// order they must stop before it (dependents first).
    pub dependents: Vec<String>,
    /// `ok` | `denied` | `missing` | `unavailable`.
    pub dependents_state: &'static str,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DependencyState {
    Denied,
    Missing,
    Unavailable,
}

impl DependencyState {
    fn key(self) -> &'static str {
        match self {
            Self::Denied => "denied",
            Self::Missing => "missing",
            Self::Unavailable => "unavailable",
        }
    }
}

impl From<DependencyState> for &'static str {
    fn from(state: DependencyState) -> Self {
        state.key()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum StartType {
    Auto,
    AutoDelayed,
    Manual,
    Disabled,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ServiceAction {
    Start,
    Stop,
    Restart,
}

#[derive(Debug, Default)]
struct Config {
    /// Display name in the user's UI language (the SCM resolves it in the system one).
    display_name: Option<String>,
    start_type: Option<&'static str>,
    path: Option<Arc<str>>,
    account: Option<Arc<str>>,
    description: Option<Arc<str>>,
}

#[derive(Default)]
struct ConfigCache {
    entries: HashMap<String, Arc<Config>>,
    loaded_at: Option<Instant>,
}

/// Service list with a cache for the per-service configuration.
#[derive(Default)]
pub struct ServiceCatalog {
    configs: Mutex<ConfigCache>,
    kinds: Mutex<HashMap<String, &'static str>>,
}

/// Closes a service or SCM handle on drop.
struct Handle(SC_HANDLE);

impl Drop for Handle {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseServiceHandle(self.0);
        }
    }
}

fn open_scm() -> Result<Handle, ActionError> {
    let h = unsafe {
        OpenSCManagerW(
            PCWSTR::null(),
            PCWSTR::null(),
            SC_MANAGER_CONNECT | SC_MANAGER_ENUMERATE_SERVICE,
        )
    }?;
    Ok(Handle(h))
}

fn open_service(scm: &Handle, name: &str, access: u32) -> Result<Handle, ActionError> {
    let w = wide(name);
    Ok(Handle(unsafe {
        OpenServiceW(scm.0, PCWSTR(w.as_ptr()), access)
    }?))
}

unsafe fn pwstr(p: PWSTR) -> Option<String> {
    if p.is_null() {
        return None;
    }
    let s = unsafe { p.to_string() }.ok()?;
    let s = s.trim();
    (!s.is_empty()).then(|| s.to_owned())
}

impl ServiceCatalog {
    /// Lists services only; drivers cost a second enumeration.
    pub fn list(&self) -> Result<Vec<ServiceInfo>, ActionError> {
        self.list_with(false)
    }

    /// Lists services, and drivers too when `include_drivers` is set. Drivers
    /// are not enumerated at all otherwise.
    pub fn list_with(&self, include_drivers: bool) -> Result<Vec<ServiceInfo>, ActionError> {
        let scm = open_scm()?;
        let mut out = Vec::new();
        self.append(&scm, SERVICE_WIN32, &mut out)?;
        if include_drivers && let Err(error) = self.append(&scm, SERVICE_DRIVER, &mut out) {
            crate::diagnostics::windows_failure("services EnumServicesStatusExW drivers", &error);
        }
        out.sort_by(|a, b| {
            a.display_name
                .to_lowercase()
                .cmp(&b.display_name.to_lowercase())
        });
        Ok(out)
    }

    fn append(
        &self,
        scm: &Handle,
        service_type: ENUM_SERVICE_TYPE,
        out: &mut Vec<ServiceInfo>,
    ) -> Result<(), windows::core::Error> {
        let mut buf = AlignedBuf::with_capacity(256 * 1024);
        let mut resume = 0u32;
        loop {
            let (mut needed, mut count) = (0u32, 0u32);
            let bytes =
                unsafe { std::slice::from_raw_parts_mut(buf.as_mut_ptr().cast::<u8>(), buf.len()) };
            let r = unsafe {
                EnumServicesStatusExW(
                    scm.0,
                    SC_ENUM_PROCESS_INFO,
                    service_type,
                    SERVICE_STATE_ALL,
                    Some(bytes),
                    &mut needed,
                    &mut count,
                    Some(&mut resume),
                    PCWSTR::null(),
                )
            };
            let entries = unsafe {
                std::slice::from_raw_parts(
                    buf.as_ptr() as *const ENUM_SERVICE_STATUS_PROCESSW,
                    count as usize,
                )
            };
            for e in entries {
                out.push(self.describe(scm, e));
            }
            match r {
                Ok(()) => break,
                // ERROR_MORE_DATA: the next call continues from `resume`.
                Err(err)
                    if err.code() == windows::Win32::Foundation::ERROR_MORE_DATA.to_hresult() =>
                {
                    buf.grow_to(needed as usize + 4096);
                }
                Err(err) => return Err(err),
            }
        }
        Ok(())
    }

    fn describe(&self, scm: &Handle, e: &ENUM_SERVICE_STATUS_PROCESSW) -> ServiceInfo {
        let name = unsafe { pwstr(e.lpServiceName) }.unwrap_or_default();
        let st = &e.ServiceStatusProcess;
        let kind = service_kind(st.dwServiceType.0);
        self.kinds.lock().unwrap().insert(name.to_lowercase(), kind);
        let config = self.config(scm, &name);
        ServiceInfo {
            display_name: config
                .display_name
                .clone()
                .or_else(|| unsafe { pwstr(e.lpDisplayName) }.and_then(readable))
                .unwrap_or_else(|| name.clone()),
            kind,
            description: config.description.clone(),
            state: state_name(st.dwCurrentState.0),
            start_type: config.start_type,
            pid: st.dwProcessId,
            path: config.path.clone(),
            account: config.account.clone(),
            can_stop: st.dwControlsAccepted & SERVICE_ACCEPT_STOP != 0,
            shared: st.dwServiceType.0 & SERVICE_WIN32_SHARE_PROCESS != 0,
            name,
        }
    }

    /// The kind this catalog last listed for `name`, if it has listed it.
    pub fn known_kind(&self, name: &str) -> Option<&'static str> {
        self.kinds
            .lock()
            .unwrap()
            .get(&name.to_lowercase())
            .copied()
    }

    fn config(&self, scm: &Handle, name: &str) -> Arc<Config> {
        {
            let mut guard = self.configs.lock().unwrap();
            if guard.loaded_at.is_none_or(|t| t.elapsed() > CONFIG_TTL) {
                guard.entries.clear();
                guard.loaded_at = Some(Instant::now());
            }
            if let Some(c) = guard.entries.get(name) {
                return c.clone();
            }
        }
        let c = Arc::new(query_config(scm, name).unwrap_or_default());
        self.configs
            .lock()
            .unwrap()
            .entries
            .insert(name.to_owned(), c.clone());
        c
    }

    /// Forgets cached configuration, e.g. after changing a start type.
    pub fn invalidate(&self, name: &str) {
        self.configs.lock().unwrap().entries.remove(name);
        self.kinds.lock().unwrap().remove(&name.to_lowercase());
    }

    pub fn control(&self, name: &str, action: ServiceAction) -> Result<(), ActionError> {
        let scm = open_scm()?;
        match action {
            ServiceAction::Start => start(&scm, name),
            ServiceAction::Stop => stop(&scm, name, false),
            ServiceAction::Restart => {
                stop(&scm, name, true)?;
                start(&scm, name)
            }
        }
    }

    /// Waits until a service that was told to stop reports stopped.
    pub fn wait_stopped(&self, name: &str, timeout: Duration) -> Result<(), ActionError> {
        let scm = open_scm()?;
        let svc = open_service(&scm, name, SERVICE_QUERY_STATUS)?;
        wait_until_stopped(&svc, timeout)
    }

    /// Whether the service currently reports stopped, for skipping a stop
    /// request to a dependent that is already stopped.
    pub fn is_stopped(&self, name: &str) -> Result<bool, ActionError> {
        let scm = open_scm()?;
        let svc = open_service(&scm, name, SERVICE_QUERY_STATUS)?;
        let mut buf = vec![0u8; std::mem::size_of::<SERVICE_STATUS_PROCESS>()];
        let mut needed = 0u32;
        unsafe {
            QueryServiceStatusEx(svc.0, SC_STATUS_PROCESS_INFO, Some(&mut buf), &mut needed)
        }?;
        let st = unsafe { std::ptr::read_unaligned(buf.as_ptr() as *const SERVICE_STATUS_PROCESS) };
        Ok(st.dwCurrentState.0 == SERVICE_STOPPED)
    }

    /// What this service needs to start and which services depend on it,
    /// read on demand. Failures are reported as states rather than errors.
    pub fn dependencies(&self, name: &str) -> ServiceDependencies {
        let scm = match open_scm() {
            Ok(scm) => scm,
            Err(_) => {
                return ServiceDependencies {
                    name: name.to_owned(),
                    required: Vec::new(),
                    required_state: "unavailable",
                    dependents: Vec::new(),
                    dependents_state: "unavailable",
                };
            }
        };
        let (required, required_state) = match query_required(&scm, name) {
            Ok(required) => (required, "ok"),
            Err(state) => (Vec::new(), state.key()),
        };
        let (dependents, dependents_state) = dependent_services(&scm, name);
        ServiceDependencies {
            name: name.to_owned(),
            required,
            required_state,
            dependents,
            dependents_state,
        }
    }

    pub fn set_start_type(&self, name: &str, start: StartType) -> Result<(), ActionError> {
        let scm = open_scm()?;
        let svc = open_service(&scm, name, SERVICE_CHANGE_CONFIG | SERVICE_QUERY_STATUS)?;
        ensure_mutable(&svc)?;
        let code = match start {
            StartType::Auto | StartType::AutoDelayed => 2,
            StartType::Manual => 3,
            StartType::Disabled => 4,
        };
        unsafe {
            ChangeServiceConfigW(
                svc.0,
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
        }?;
        if matches!(start, StartType::Auto | StartType::AutoDelayed) {
            let info = SERVICE_DELAYED_AUTO_START_INFO {
                fDelayedAutostart: (start == StartType::AutoDelayed).into(),
            };
            unsafe {
                ChangeServiceConfig2W(
                    svc.0,
                    SERVICE_CONFIG_DELAYED_AUTO_START_INFO,
                    Some((&info as *const SERVICE_DELAYED_AUTO_START_INFO).cast()),
                )
            }?;
        }
        self.invalidate(name);
        Ok(())
    }
}

fn start(scm: &Handle, name: &str) -> Result<(), ActionError> {
    let svc = open_service(scm, name, SERVICE_START | SERVICE_QUERY_STATUS)?;
    ensure_mutable(&svc)?;
    unsafe { StartServiceW(svc.0, None) }?;
    Ok(())
}

/// Sends a stop request; with `wait`, blocks until the service has stopped
/// (needed before starting it again on restart).
fn stop(scm: &Handle, name: &str, wait: bool) -> Result<(), ActionError> {
    let svc = open_service(scm, name, SERVICE_STOP | SERVICE_QUERY_STATUS)?;
    ensure_mutable(&svc)?;
    let mut status = SERVICE_STATUS::default();
    unsafe { ControlService(svc.0, SERVICE_CONTROL_STOP, &mut status) }?;
    if !wait {
        return Ok(());
    }
    wait_until_stopped(&svc, Duration::from_secs(20))
}

fn wait_until_stopped(svc: &Handle, timeout: Duration) -> Result<(), ActionError> {
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        let mut buf = vec![0u8; std::mem::size_of::<SERVICE_STATUS_PROCESS>()];
        let mut needed = 0u32;
        unsafe {
            QueryServiceStatusEx(svc.0, SC_STATUS_PROCESS_INFO, Some(&mut buf), &mut needed)
        }?;
        let st = unsafe { std::ptr::read_unaligned(buf.as_ptr() as *const SERVICE_STATUS_PROCESS) };
        if st.dwCurrentState.0 == SERVICE_STOPPED {
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    Err(ActionError::Os(tr!("core.services.stopTimeout")))
}

fn error_code(error: &windows::core::Error) -> u32 {
    (error.code().0 as u32) & 0xffff
}

fn state_from_code(code: u32) -> DependencyState {
    if code == ERROR_ACCESS_DENIED.0 {
        DependencyState::Denied
    } else if code == ERROR_FILE_NOT_FOUND.0 || code == ERROR_PATH_NOT_FOUND.0 {
        DependencyState::Missing
    } else {
        DependencyState::Unavailable
    }
}

fn error_state(error: &windows::core::Error) -> DependencyState {
    state_from_code(error_code(error))
}

fn action_state(error: &ActionError) -> DependencyState {
    match error {
        ActionError::AccessDenied => DependencyState::Denied,
        ActionError::NotFound => DependencyState::Missing,
        _ => DependencyState::Unavailable,
    }
}

/// The strings of a double-null-terminated service dependency list.
unsafe fn dependency_names(ptr: PWSTR) -> Vec<String> {
    if ptr.is_null() {
        return Vec::new();
    }
    let mut units = Vec::new();
    let mut zeros = 0usize;
    for index in 0..65_536usize {
        let unit = unsafe { *ptr.0.add(index) };
        if unit == 0 {
            zeros += 1;
            if zeros == 2 {
                break;
            }
        } else {
            zeros = 0;
        }
        units.push(unit);
    }
    String::from_utf16_lossy(&units)
        .split('\0')
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .map(str::to_owned)
        .collect()
}

fn query_required(scm: &Handle, name: &str) -> Result<Vec<ServiceDependency>, DependencyState> {
    let svc =
        open_service(scm, name, SERVICE_QUERY_CONFIG).map_err(|error| action_state(&error))?;
    let mut needed = 0u32;
    if let Err(error) = unsafe { QueryServiceConfigW(svc.0, None, 0, &mut needed) } {
        let code = error_code(&error);
        // ERROR_INSUFFICIENT_BUFFER is the expected first answer with the size.
        if code != 122 && needed == 0 {
            return Err(state_from_code(code));
        }
    }
    if needed == 0 {
        return Ok(Vec::new());
    }
    let mut buf = AlignedBuf::with_capacity(needed as usize);
    unsafe { QueryServiceConfigW(svc.0, Some(buf.as_mut_ptr().cast()), needed, &mut needed) }
        .map_err(|error| error_state(&error))?;
    let config = unsafe { &*(buf.as_ptr() as *const QUERY_SERVICE_CONFIGW) };
    let names = unsafe { dependency_names(config.lpDependencies) };
    Ok(names
        .into_iter()
        .map(|raw| match raw.strip_prefix('+') {
            Some(group) => ServiceDependency {
                name: group.to_owned(),
                group: true,
            },
            None => ServiceDependency {
                name: raw,
                group: false,
            },
        })
        .collect())
}

fn direct_dependents(scm: &Handle, name: &str) -> Result<Vec<String>, DependencyState> {
    let svc =
        open_service(scm, name, SERVICE_QUERY_STATUS).map_err(|error| action_state(&error))?;
    let mut needed = 0u32;
    let mut count = 0u32;
    if let Err(error) = unsafe {
        EnumDependentServicesW(svc.0, SERVICE_STATE_ALL, None, 0, &mut needed, &mut count)
    } {
        let code = error_code(&error);
        if code != ERROR_MORE_DATA.0 && needed == 0 {
            return Err(state_from_code(code));
        }
    }
    if needed == 0 || count == 0 {
        return Ok(Vec::new());
    }
    let mut buf = AlignedBuf::with_capacity(needed as usize + 4096);
    unsafe {
        EnumDependentServicesW(
            svc.0,
            SERVICE_STATE_ALL,
            Some(buf.as_mut_ptr().cast::<ENUM_SERVICE_STATUSW>()),
            buf.len() as u32,
            &mut needed,
            &mut count,
        )
    }
    .map_err(|error| error_state(&error))?;
    let entries = unsafe {
        std::slice::from_raw_parts(buf.as_ptr() as *const ENUM_SERVICE_STATUSW, count as usize)
    };
    let mut out: Vec<String> = entries
        .iter()
        .filter_map(|entry| unsafe { pwstr(entry.lpServiceName) })
        .collect();
    out.sort_by_key(|name| name.to_lowercase());
    out.dedup_by(|a, b| a.eq_ignore_ascii_case(b));
    Ok(out)
}

fn dependent_services(scm: &Handle, target: &str) -> (Vec<String>, &'static str) {
    fn visit(
        scm: &Handle,
        name: &str,
        visited: &mut HashSet<String>,
        order: &mut Vec<String>,
        failed: &mut Option<DependencyState>,
    ) {
        if !visited.insert(name.to_lowercase()) {
            return;
        }
        match direct_dependents(scm, name) {
            Ok(children) => {
                for child in children {
                    visit(scm, &child, visited, order, failed);
                }
            }
            Err(state) => {
                if failed.is_none() {
                    *failed = Some(state);
                }
            }
        }
        order.push(name.to_owned());
    }

    let mut visited = HashSet::new();
    let mut order = Vec::new();
    let mut failed = None;
    visit(scm, target, &mut visited, &mut order, &mut failed);
    if let Some(index) = order
        .iter()
        .position(|name| name.eq_ignore_ascii_case(target))
    {
        order.remove(index);
    }
    // When a node could not be read, the order is still returned so the
    // interface can show what was found with the unknown state.
    (order, failed.map_or("ok", DependencyState::key))
}

fn query_config(scm: &Handle, name: &str) -> Option<Config> {
    let svc = open_service(scm, name, SERVICE_QUERY_CONFIG).ok()?;
    let mut config = Config::default();

    let mut needed = 0u32;
    let _ = unsafe { QueryServiceConfigW(svc.0, None, 0, &mut needed) };
    if needed > 0 {
        let mut buf = AlignedBuf::with_capacity(needed as usize);
        if unsafe { QueryServiceConfigW(svc.0, Some(buf.as_mut_ptr().cast()), needed, &mut needed) }
            .is_ok()
        {
            let c = unsafe { &*(buf.as_ptr() as *const QUERY_SERVICE_CONFIGW) };
            config.start_type = match c.dwStartType.0 {
                0 => Some("boot"),
                1 => Some("system"),
                2 => Some("auto"),
                3 => Some("manual"),
                4 => Some("disabled"),
                _ => None,
            };
            config.path = unsafe { pwstr(c.lpBinaryPathName) }
                .map(|path| resolve_image_path(&path, &system_root()).into());
            config.account = unsafe { pwstr(c.lpServiceStartName) }.map(Into::into);
        }
    }

    if let Some(buf) = query_config2(&svc, SERVICE_CONFIG_DESCRIPTION) {
        let d = unsafe { &*(buf.as_ptr() as *const SERVICE_DESCRIPTIONW) };
        config.description = unsafe { pwstr(d.lpDescription) }
            .and_then(readable)
            .map(Into::into);
    }
    if let Some(key) = registry_key(name) {
        config.display_name = mui_string(&key, "DisplayName").and_then(readable);
        if let Some(d) = mui_string(&key, "Description").and_then(readable) {
            config.description = Some(d.into());
        }
    }
    if config.start_type == Some("auto")
        && let Some(buf) = query_config2(&svc, SERVICE_CONFIG_DELAYED_AUTO_START_INFO)
    {
        let info = unsafe { &*(buf.as_ptr() as *const SERVICE_DELAYED_AUTO_START_INFO) };
        if info.fDelayedAutostart.as_bool() {
            config.start_type = Some("autoDelayed");
        }
    }
    Some(config)
}

/// Closes a registry key on drop.
struct RegKey(HKEY);

impl Drop for RegKey {
    fn drop(&mut self) {
        unsafe {
            let _ = RegCloseKey(self.0);
        }
    }
}

fn registry_key(name: &str) -> Option<RegKey> {
    let path = wide(&format!(r"SYSTEM\CurrentControlSet\Services\{name}"));
    let mut key = HKEY::default();
    let r = unsafe {
        RegOpenKeyExW(
            HKEY_LOCAL_MACHINE,
            PCWSTR(path.as_ptr()),
            None,
            KEY_READ,
            &mut key,
        )
    };
    (r == ERROR_SUCCESS).then_some(RegKey(key))
}

/// Reads a registry string, resolving `@file.dll,-id` references in the
/// caller's UI language.
/// An indirect string (`@file,-id;fallback`) that Windows could not load
/// leaves only its fallback worth showing, when it has one.
fn readable(text: String) -> Option<String> {
    let indirect = text.strip_prefix('@').filter(|rest| rest.contains(",-"));
    match indirect {
        Some(rest) => rest
            .split_once(';')
            .map(|(_, fallback)| fallback.trim().to_owned())
            .filter(|fallback| !fallback.is_empty()),
        None => Some(text),
    }
}

fn mui_string(key: &RegKey, value: &str) -> Option<String> {
    let v = wide(value);
    let mut buf = vec![0u16; 2048];
    let mut len = 0u32;
    let r = unsafe {
        RegLoadMUIStringW(
            key.0,
            PCWSTR(v.as_ptr()),
            Some(PWSTR(buf.as_mut_ptr())),
            (buf.len() * 2) as u32,
            Some(&mut len),
            0,
            PCWSTR::null(),
        )
    };
    let s = from_wide(&buf);
    (r == ERROR_SUCCESS && !s.trim().is_empty()).then(|| s.trim().to_owned())
}

fn query_config2(
    svc: &Handle,
    level: windows::Win32::System::Services::SERVICE_CONFIG,
) -> Option<AlignedBuf> {
    let mut needed = 0u32;
    let _ = unsafe { QueryServiceConfig2W(svc.0, level, None, &mut needed) };
    if needed == 0 {
        return None;
    }
    let mut buf = AlignedBuf::with_capacity(needed as usize);
    let bytes = unsafe { std::slice::from_raw_parts_mut(buf.as_mut_ptr().cast::<u8>(), buf.len()) };
    unsafe { QueryServiceConfig2W(svc.0, level, Some(bytes), &mut needed) }.ok()?;
    Some(buf)
}

fn state_name(state: u32) -> &'static str {
    match state {
        1 => "stopped",
        2 => "startPending",
        3 => "stopPending",
        4 => "running",
        5 => "continuePending",
        6 => "pausePending",
        7 => "paused",
        _ => "stopped",
    }
}

fn service_kind(service_type: u32) -> &'static str {
    if service_type & SERVICE_FILE_SYSTEM_DRIVER != 0 {
        "fileSystemDriver"
    } else if service_type & (SERVICE_KERNEL_DRIVER | SERVICE_ADAPTER | SERVICE_RECOGNIZER_DRIVER)
        != 0
    {
        "kernelDriver"
    } else {
        "service"
    }
}

fn is_driver_type(service_type: u32) -> bool {
    service_kind(service_type) != "service"
}

/// Drivers are read-only: starting, stopping and changing their start type
/// are refused before any change reaches the SCM. The kind is read from the
/// open service, so a request that skipped the list cannot slip past.
fn mutable_for(service_type: u32) -> Result<(), ActionError> {
    if is_driver_type(service_type) {
        Err(ActionError::Refused)
    } else {
        Ok(())
    }
}

fn ensure_mutable(svc: &Handle) -> Result<(), ActionError> {
    let mut buf = vec![0u8; std::mem::size_of::<SERVICE_STATUS_PROCESS>()];
    let mut needed = 0u32;
    unsafe { QueryServiceStatusEx(svc.0, SC_STATUS_PROCESS_INFO, Some(&mut buf), &mut needed) }?;
    let st = unsafe { std::ptr::read_unaligned(buf.as_ptr() as *const SERVICE_STATUS_PROCESS) };
    mutable_for(st.dwServiceType.0)
}

fn system_root() -> String {
    std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into())
}

fn strip_prefix_ci<'a>(text: &'a str, prefix: &str) -> Option<&'a str> {
    let head = text.get(..prefix.len())?;
    head.eq_ignore_ascii_case(prefix)
        .then(|| &text[prefix.len()..])
}

/// Driver image paths are stored relative to the Windows root or behind the
/// NT `\??\` object prefix; show a path a person can open.
fn resolve_image_path(raw: &str, system_root: &str) -> String {
    let (prefix, path) = match raw.strip_prefix('"') {
        Some(rest) => ("\"", rest),
        None => ("", raw),
    };
    let root = system_root.trim_end_matches(['\\', '/']);
    if let Some(rest) = strip_prefix_ci(path, r"\??\") {
        let rest = if let Some(unc) = strip_prefix_ci(rest, r"UNC\") {
            format!(r"\\{unc}")
        } else {
            rest.to_owned()
        };
        return format!("{prefix}{rest}");
    }
    if let Some(rest) = strip_prefix_ci(path, r"\SystemRoot\") {
        return format!("{prefix}{root}\\{rest}");
    }
    if let Some(rest) = strip_prefix_ci(path, r"SystemRoot\") {
        return format!("{prefix}{root}\\{rest}");
    }
    if let Some(rest) = strip_prefix_ci(path, r"System32\") {
        return format!("{prefix}{root}\\System32\\{rest}");
    }
    raw.to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unloaded_indirect_strings_fall_back_to_their_text_or_nothing() {
        let read = |text: &str| readable(text.to_owned());
        assert_eq!(read("Print Spooler").as_deref(), Some("Print Spooler"));
        assert_eq!(
            read("@todo.dll,-100;Example Protocol").as_deref(),
            Some("Example Protocol")
        );
        assert_eq!(read(r"@%SystemRoot%\System32\drivers\x.sys,-1"), None);
        assert_eq!(read("@todo.dll,-100; "), None);
        assert_eq!(read("@home sync").as_deref(), Some("@home sync"));
    }

    #[test]
    fn drivers_are_told_from_services_and_kernel_from_file_system() {
        assert_eq!(service_kind(0x10), "service");
        assert_eq!(service_kind(0x20), "service");
        assert_eq!(service_kind(0x110), "service");
        assert_eq!(service_kind(0x1), "kernelDriver");
        assert_eq!(service_kind(0x2), "fileSystemDriver");
        assert_eq!(service_kind(0x4), "kernelDriver");
        assert_eq!(service_kind(0x8), "kernelDriver");
        assert!(is_driver_type(0x1) && is_driver_type(0x2));
        assert!(!is_driver_type(0x10) && !is_driver_type(0x20));
    }

    #[test]
    fn image_paths_are_resolved_from_the_windows_prefixes() {
        let root = r"C:\Windows";
        for (raw, expected) in [
            (
                r"\SystemRoot\System32\drivers\disk.sys",
                r"C:\Windows\System32\drivers\disk.sys",
            ),
            (
                r"System32\drivers\disk.sys",
                r"C:\Windows\System32\drivers\disk.sys",
            ),
            (
                r"\??\C:\Windows\System32\drivers\disk.sys",
                r"C:\Windows\System32\drivers\disk.sys",
            ),
            (r"\??\UNC\server\share\disk.sys", r"\\server\share\disk.sys"),
            (
                r#""\SystemRoot\System32\svchost.exe" -k netsvcs"#,
                r#""C:\Windows\System32\svchost.exe" -k netsvcs"#,
            ),
            (
                r"C:\Windows\System32\drivers\disk.sys",
                r"C:\Windows\System32\drivers\disk.sys",
            ),
        ] {
            assert_eq!(resolve_image_path(raw, root), expected, "{raw}");
        }
        assert_eq!(
            resolve_image_path(r"\SYSTEMROOT\System32\drivers\x.sys", r"D:\Win"),
            r"D:\Win\System32\drivers\x.sys"
        );
    }

    /// The guard runs before any SCM change, and both the local catalog and
    /// the privileged service call it.
    #[test]
    fn drivers_are_refused_for_control_and_start_type_changes() {
        for driver in [0x1, 0x2, 0x4, 0x8] {
            assert!(matches!(mutable_for(driver), Err(ActionError::Refused)));
        }
        for service in [0x10, 0x20, 0x30, 0x110] {
            assert!(mutable_for(service).is_ok());
        }
    }
    #[test]
    fn dependency_states_map_common_win32_errors() {
        assert_eq!(state_from_code(5), DependencyState::Denied);
        assert_eq!(state_from_code(2), DependencyState::Missing);
        assert_eq!(state_from_code(3), DependencyState::Missing);
        assert_eq!(state_from_code(87), DependencyState::Unavailable);
        assert_eq!(
            error_state(&windows::core::Error::from_hresult(
                ERROR_ACCESS_DENIED.to_hresult()
            )),
            DependencyState::Denied
        );
    }

    #[test]
    fn dependency_results_serialize_their_states() {
        let value = serde_json::to_value(ServiceDependencies {
            name: "Example".into(),
            required: vec![
                ServiceDependency {
                    name: "Tcpip".into(),
                    group: false,
                },
                ServiceDependency {
                    name: "NetworkProvider".into(),
                    group: true,
                },
            ],
            required_state: "ok",
            dependents: vec!["Other".into()],
            dependents_state: "denied",
        })
        .unwrap();
        assert_eq!(value["name"], "Example");
        assert_eq!(value["required"][0]["name"], "Tcpip");
        assert_eq!(value["required"][1]["group"], true);
        assert_eq!(value["requiredState"], "ok");
        assert_eq!(value["dependents"], serde_json::json!(["Other"]));
        assert_eq!(value["dependentsState"], "denied");
    }

    #[test]
    fn standard_rights_read_a_system_service_without_panicking() {
        let deps = ServiceCatalog::default().dependencies("Dnscache");
        assert_eq!(deps.name, "Dnscache");
        for state in [deps.required_state, deps.dependents_state] {
            assert!(
                matches!(state, "ok" | "denied" | "missing" | "unavailable"),
                "{state}"
            );
        }
    }
}
