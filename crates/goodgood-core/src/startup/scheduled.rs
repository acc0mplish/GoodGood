//! Non-system scheduled tasks with logon, boot, or time triggers, enumerated
//! through the Task Scheduler COM API (`ITaskService`) so the Startup page
//! covers persistence entries like a streamlined Autoruns.

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{CloseHandle, HANDLE, HLOCAL, LocalFree, VARIANT_BOOL};
use windows::Win32::Security::Authorization::ConvertSidToStringSidW;
use windows::Win32::Security::{
    GetTokenInformation, LookupAccountNameW, PSID, SID_NAME_USE, TOKEN_QUERY, TOKEN_USER, TokenUser,
};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
use windows::Win32::System::TaskScheduler::{
    IActionCollection, IExecAction, ILogonTrigger, IPrincipal, IRegisteredTask, ITaskDefinition,
    ITaskService, ITrigger, ITriggerCollection, TASK_ACTION_EXEC, TASK_ACTION_TYPE,
    TASK_ENUM_HIDDEN, TASK_RUNLEVEL_HIGHEST, TASK_RUNLEVEL_TYPE, TASK_TRIGGER_BOOT,
    TASK_TRIGGER_DAILY, TASK_TRIGGER_LOGON, TASK_TRIGGER_MONTHLY, TASK_TRIGGER_MONTHLYDOW,
    TASK_TRIGGER_TIME, TASK_TRIGGER_TYPE2, TASK_TRIGGER_WEEKLY, TaskScheduler,
};
use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
use windows::Win32::System::Variant::VARIANT;
use windows::core::{BSTR, Interface, PCWSTR, PWSTR};

use super::{Apartment, PathLookup, StartupItem, TriggerInfo};
use crate::actions::ActionError;
use crate::meta::{MetaStore, VersionInfo, version_info};
use crate::util::wide;

const MAX_FOLDER_DEPTH: usize = 16;
const MAX_FOLDERS_VISITED: usize = 512;
const MAX_TASKS: usize = 2048;
const MAX_DISPLAY_TRIGGERS: usize = 6;
/// Reading stops starting new tasks or folders after this long, leaving the
/// entries already gathered on the page.
const TIME_LIMIT: Duration = Duration::from_secs(3);

const SCRIPT_HOSTS: &[&str] = &[
    "cmd.exe",
    "powershell.exe",
    "pwsh.exe",
    "wscript.exe",
    "cscript.exe",
    "mshta.exe",
    "rundll32.exe",
    "regsvr32.exe",
    "conhost.exe",
    "schtasks.exe",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Subject {
    CurrentUser,
    /// `SYSTEM`, `LOCAL SERVICE`, or `NETWORK SERVICE`.
    SystemService,
    /// `Everyone`, `Interactive`, `Authenticated Users`, `Users`, or `Administrators`.
    BroadGroup,
    /// Another specific user account.
    OtherUser,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TriggerKind {
    Boot,
    Logon,
    Time,
    Daily,
    Weekly,
    Monthly,
}

impl TriggerKind {
    const BOOT: u8 = 1;
    const LOGON: u8 = 2;
    const TIME: u8 = 4;
    const DAILY: u8 = 8;
    const WEEKLY: u8 = 16;
    const MONTHLY: u8 = 32;

    fn from_type(kind: TASK_TRIGGER_TYPE2) -> Option<Self> {
        if kind == TASK_TRIGGER_BOOT {
            Some(Self::Boot)
        } else if kind == TASK_TRIGGER_LOGON {
            Some(Self::Logon)
        } else if kind == TASK_TRIGGER_TIME {
            Some(Self::Time)
        } else if kind == TASK_TRIGGER_DAILY {
            Some(Self::Daily)
        } else if kind == TASK_TRIGGER_WEEKLY {
            Some(Self::Weekly)
        } else if kind == TASK_TRIGGER_MONTHLY || kind == TASK_TRIGGER_MONTHLYDOW {
            Some(Self::Monthly)
        } else {
            None
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::Boot => "boot",
            Self::Logon => "logon",
            Self::Time => "time",
            Self::Daily => "daily",
            Self::Weekly => "weekly",
            Self::Monthly => "monthly",
        }
    }

    fn bit(self) -> u8 {
        match self {
            Self::Boot => Self::BOOT,
            Self::Logon => Self::LOGON,
            Self::Time => Self::TIME,
            Self::Daily => Self::DAILY,
            Self::Weekly => Self::WEEKLY,
            Self::Monthly => Self::MONTHLY,
        }
    }

    fn has_time_of_day(self) -> bool {
        matches!(
            self,
            Self::Time | Self::Daily | Self::Weekly | Self::Monthly
        )
    }
}

#[derive(Debug, Clone)]
struct TriggerInput {
    kind: TriggerKind,
    start_boundary: Option<String>,
    enabled: bool,
}

/// The wall-clock `HH:MM` part of a task's local ISO 8601 start boundary.
fn time_of_day(start_boundary: &str) -> Option<String> {
    let (_, clock) = start_boundary.trim().split_once(['T', ' '])?;
    let mut parts = clock.split(':');
    let hour = parts.next()?;
    let minute = parts.next()?;
    if hour.len() != 2
        || minute.len() != 2
        || !hour.bytes().all(|byte| byte.is_ascii_digit())
        || !minute.bytes().all(|byte| byte.is_ascii_digit())
    {
        return None;
    }
    let hour_value: u8 = hour.parse().ok()?;
    let minute_value: u8 = minute.parse().ok()?;
    (hour_value <= 23 && minute_value <= 59).then(|| format!("{hour}:{minute}"))
}

/// Short descriptions of the enabled triggers, without duplicates.
fn summarize_triggers(inputs: &[TriggerInput]) -> Vec<TriggerInfo> {
    let mut out: Vec<TriggerInfo> = Vec::new();
    for input in inputs.iter().filter(|input| input.enabled) {
        let time = input
            .kind
            .has_time_of_day()
            .then(|| input.start_boundary.as_deref().and_then(time_of_day))
            .flatten();
        let trigger = TriggerInfo {
            kind: input.kind.name(),
            time,
        };
        if !out.contains(&trigger) && out.len() < MAX_DISPLAY_TRIGGERS {
            out.push(trigger);
        }
    }
    out
}

#[derive(Debug, Default, Clone)]
struct TriggerSummary {
    kinds: u8,
    any_user_logon: bool,
    current_user_logon: bool,
    other_user_logon: bool,
    triggers: Vec<TriggerInfo>,
}

impl TriggerSummary {
    fn matches_startup(&self) -> bool {
        self.kinds != 0
    }

    fn has_boot(&self) -> bool {
        self.kinds & TriggerKind::BOOT != 0
    }
}

#[derive(Debug, Default, Clone, Copy)]
struct PrincipalSummary {
    subject: Option<Subject>,
    highest_run_level: bool,
}

pub(super) fn is_task_location(loc_id: &str) -> bool {
    super::TASK_LOCATIONS.contains(&loc_id)
}

fn connect() -> Result<(Apartment, ITaskService), windows::core::Error> {
    let apartment = Apartment::new();
    let service: ITaskService =
        unsafe { CoCreateInstance(&TaskScheduler, None, CLSCTX_INPROC_SERVER) }?;
    let empty = VARIANT::default();
    unsafe { service.Connect(&empty, &empty, &empty, &empty) }?;
    Ok((apartment, service))
}

pub(super) fn list(meta: &MetaStore) -> Vec<StartupItem> {
    let (_apartment, service) = match connect() {
        Ok(pair) => pair,
        Err(error) => {
            crate::diagnostics::windows_failure("startup TaskScheduler connect", &error);
            return Vec::new();
        }
    };
    let Ok(root) = (unsafe { service.GetFolder(&BSTR::from("\\")) }).inspect_err(|error| {
        crate::diagnostics::windows_failure("startup TaskScheduler root folder", error);
    }) else {
        return Vec::new();
    };

    let current_sid = current_user_sid();
    let system_root = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into());
    let deadline = Instant::now() + TIME_LIMIT;
    let paths = super::PathContext::new(deadline);
    let mut visited = HashSet::new();
    let mut stack = vec![(root, 0usize)];
    let mut out = Vec::new();
    let mut inspected = 0usize;

    while let Some((folder, depth)) = stack.pop() {
        if out.len() >= MAX_TASKS
            || inspected >= MAX_TASKS
            || visited.len() >= MAX_FOLDERS_VISITED
            || Instant::now() >= deadline
        {
            break;
        }
        let folder_path = unsafe { folder.Path() }
            .map(|p| normalize_folder_path(&p.to_string()))
            .unwrap_or_else(|_| "\\".into());
        if is_microsoft_folder(&folder_path) || !visited.insert(folder_path.to_ascii_lowercase()) {
            continue;
        }

        if let Ok(tasks) = unsafe { folder.GetTasks(TASK_ENUM_HIDDEN.0) }
            && let Ok(count) = unsafe { tasks.Count() }
        {
            for index in 1..=count {
                if inspected >= MAX_TASKS || out.len() >= MAX_TASKS || Instant::now() >= deadline {
                    break;
                }
                inspected += 1;
                let Ok(task) = (unsafe { tasks.get_Item(&VARIANT::from(index)) }) else {
                    continue;
                };
                if let Some(item) = inspect_task(
                    &folder_path,
                    &task,
                    current_sid.as_deref(),
                    &system_root,
                    meta,
                    &paths,
                ) {
                    out.push(item);
                }
            }
        }

        if depth >= MAX_FOLDER_DEPTH || Instant::now() >= deadline {
            continue;
        }
        if let Ok(subfolders) = unsafe { folder.GetFolders(0) }
            && let Ok(count) = unsafe { subfolders.Count() }
        {
            for index in (1..=count).rev() {
                if let Ok(sub) = unsafe { subfolders.get_Item(&VARIANT::from(index)) } {
                    stack.push((sub, depth + 1));
                }
            }
        }
    }

    distinguish_task_names(&mut out);
    out
}

/// Several tasks can run the same executable and then share its file
/// description as a display name. Keep those names apart with the task's own
/// name, falling back to its full task path when two folders use one name.
fn distinguish_task_names(items: &mut [StartupItem]) {
    let mut counts: HashMap<String, usize> = HashMap::new();
    for item in items.iter() {
        *counts.entry(item.name.to_lowercase()).or_default() += 1;
    }
    let mut leaves: HashMap<String, usize> = HashMap::new();
    for item in items.iter().filter(|item| {
        counts
            .get(&item.name.to_lowercase())
            .is_some_and(|n| *n > 1)
    }) {
        let leaf = task_leaf(&item.entry).to_lowercase();
        *leaves.entry(leaf).or_default() += 1;
    }
    for item in items.iter_mut() {
        let key = item.name.to_lowercase();
        if counts.get(&key).is_some_and(|n| *n <= 1) {
            continue;
        }
        let leaf = task_leaf(&item.entry);
        item.name = if leaves.get(&leaf.to_lowercase()) == Some(&1) {
            leaf.to_owned()
        } else {
            item.entry.trim_start_matches('\\').to_owned()
        };
    }
}

fn task_leaf(entry: &str) -> &str {
    entry
        .trim_end_matches('\\')
        .rsplit('\\')
        .next()
        .filter(|leaf| !leaf.is_empty())
        .unwrap_or(entry)
}

pub(super) fn set_enabled(entry: &str, enabled: bool) -> Result<(), ActionError> {
    let (folder_path, task_name) = split_task_path(entry)?;
    let (_apartment, service) = connect().map_err(|e| task_error("startup task connect", e))?;
    let folder = unsafe { service.GetFolder(&BSTR::from(folder_path)) }
        .map_err(|e| task_error("startup task GetFolder", e))?;
    let task = unsafe { folder.GetTask(&BSTR::from(task_name)) }
        .map_err(|e| task_error("startup task GetTask", e))?;
    unsafe { task.SetEnabled(VARIANT_BOOL::from(enabled)) }
        .map_err(|e| task_error("startup task SetEnabled", e))
}

pub(super) fn delete(entry: &str) -> Result<(), ActionError> {
    let (folder_path, task_name) = split_task_path(entry)?;
    let (_apartment, service) =
        connect().map_err(|e| task_error("startup task delete connect", e))?;
    let folder = unsafe { service.GetFolder(&BSTR::from(folder_path)) }
        .map_err(|e| task_error("startup task delete GetFolder", e))?;
    unsafe { folder.DeleteTask(&BSTR::from(task_name), 0) }
        .map_err(|e| task_error("startup task DeleteTask", e))
}

fn task_error(event: &'static str, error: windows::core::Error) -> ActionError {
    match error.code().0 as u32 {
        0x80070002 | 0x80070003 => ActionError::NotFound,
        0x80070005 => {
            crate::diagnostics::windows_failure(event, &error);
            ActionError::AccessDenied
        }
        _ => {
            crate::diagnostics::windows_failure(event, &error);
            error.into()
        }
    }
}

fn normalize_folder_path(raw: &str) -> String {
    let replaced = raw.trim().replace('/', "\\");
    if replaced.is_empty() || replaced == "\\" {
        "\\".into()
    } else {
        let trimmed = replaced.trim_end_matches('\\');
        if trimmed.starts_with('\\') {
            trimmed.to_owned()
        } else {
            format!("\\{trimmed}")
        }
    }
}

fn is_microsoft_folder(folder_path: &str) -> bool {
    let normalized = normalize_folder_path(folder_path).to_ascii_lowercase();
    normalized == "\\microsoft" || normalized.starts_with("\\microsoft\\")
}

/// A task is excluded when it lives under `\Microsoft\` or is a hidden task
/// running a built-in Windows component.
fn excluded_task(folder_path: &str, hidden: bool, os_component: bool) -> bool {
    is_microsoft_folder(folder_path) || (hidden && os_component)
}

fn split_task_path(entry: &str) -> Result<(&str, &str), ActionError> {
    if entry.len() < 2
        || !entry.starts_with('\\')
        || entry.ends_with('\\')
        || entry.contains('/')
        || entry.chars().any(char::is_control)
    {
        return Err(ActionError::NotFound);
    }
    if entry[1..]
        .split('\\')
        .any(|part| part.is_empty() || part == "." || part == "..")
    {
        return Err(ActionError::Refused);
    }
    let (parent, name) = entry.rsplit_once('\\').ok_or(ActionError::NotFound)?;
    let folder = if parent.is_empty() { "\\" } else { parent };
    if is_microsoft_folder(folder) {
        return Err(ActionError::Refused);
    }
    Ok((folder, name))
}

fn inspect_task(
    folder_path: &str,
    task: &IRegisteredTask,
    current_sid: Option<&str>,
    system_root: &str,
    meta: &MetaStore,
    paths: &dyn PathLookup,
) -> Option<StartupItem> {
    let task_name = unsafe { task.Name() }.ok()?.to_string();
    if task_name.is_empty() {
        return None;
    }
    let full_path = unsafe { task.Path() }
        .ok()
        .map(|p| p.to_string())
        .filter(|p| p.starts_with('\\'))
        .unwrap_or_else(|| {
            if folder_path == "\\" {
                format!("\\{task_name}")
            } else {
                format!("{folder_path}\\{task_name}")
            }
        });
    if split_task_path(&full_path).is_err() {
        return None;
    }

    let definition: ITaskDefinition = unsafe { task.Definition() }.ok()?;
    let triggers = read_triggers(&definition, current_sid, paths)?;
    if !triggers.matches_startup() {
        return None;
    }

    let (command, path, extra_actions) = read_exec_action(&definition, paths)?;
    let (exists, publisher, description, icon, is_os_binary) =
        inspect_target(path.as_deref(), paths, system_root, &version_info, &|exe| {
            meta.get_or_request(exe).and_then(|m| m.icon)
        });
    if excluded_task(folder_path, task_hidden(&definition), is_os_binary) {
        return None;
    }

    let principal = read_principal(&definition, current_sid, paths);
    let (location, machine) = classify_scope(&triggers, principal);
    let (enabled, blocked) = match unsafe { task.Enabled() } {
        Ok(flag) => (flag.as_bool(), None),
        Err(_) => (false, Some("unavailable")),
    };

    Some(StartupItem {
        id: format!("{location}|{full_path}"),
        name: task_display_name(&task_name, description.as_deref(), path.as_deref()),
        entry: full_path,
        command,
        path,
        location,
        triggers: triggers.triggers,
        extra_actions,
        machine,
        enabled,
        blocked,
        exists,
        publisher,
        description,
        icon,
        advanced: false,
        is_default: None,
    })
}

/// A task target's existence and metadata, skipping remote paths and checks
/// past the deadline without reporting an unchecked target as missing.
#[allow(clippy::type_complexity)]
fn inspect_target(
    path: Option<&str>,
    lookup: &dyn PathLookup,
    system_root: &str,
    version: &dyn Fn(&str) -> VersionInfo,
    icon: &dyn Fn(&str) -> Option<u32>,
) -> (bool, Option<String>, Option<String>, Option<u32>, bool) {
    let Some(exe) = path else {
        return (false, None, None, None, false);
    };
    let target = Path::new(exe);
    if !lookup.checkable(target) {
        return (true, None, None, None, false);
    }
    if !lookup.file_exists(target) {
        return (false, None, None, None, false);
    }
    if lookup.expired() {
        return (true, None, None, None, false);
    }
    let v = version(exe);
    let is_os_binary = is_os_component(exe, &v, system_root);
    let icon = if lookup.expired() { None } else { icon(exe) };
    (true, v.company, v.description, icon, is_os_binary)
}

/// Whether the task's settings hide it from Task Scheduler's own views.
fn task_hidden(definition: &ITaskDefinition) -> bool {
    let Ok(settings) = (unsafe { definition.Settings() }) else {
        return false;
    };
    let mut hidden = VARIANT_BOOL::from(false);
    unsafe { settings.Hidden(&mut hidden) }.is_ok() && hidden.as_bool()
}

/// The display category for a path: OS components live in the Windows
/// directory under component folders and carry Microsoft Windows version
/// metadata.
fn is_os_component(path: &str, version: &VersionInfo, system_root: &str) -> bool {
    if system_root.is_empty()
        || !version
            .company
            .as_deref()
            .is_some_and(|v| v.eq_ignore_ascii_case("Microsoft Corporation"))
        || !version.product_name.as_deref().is_some_and(|v| {
            v.replace('®', "")
                .eq_ignore_ascii_case("Microsoft Windows Operating System")
        })
    {
        return false;
    }
    let path = path.replace('/', "\\").to_lowercase();
    let root = format!("{}\\", system_root.trim_end_matches('\\').to_lowercase());
    let Some(relative) = path.strip_prefix(&root) else {
        return false;
    };
    match relative.split_once('\\') {
        None => !relative.is_empty(),
        Some((dir, _)) => matches!(
            dir,
            "system32" | "syswow64" | "systemapps" | "winsxs" | "servicing"
        ),
    }
}

fn read_triggers(
    definition: &ITaskDefinition,
    current_sid: Option<&str>,
    paths: &dyn PathLookup,
) -> Option<TriggerSummary> {
    let collection: ITriggerCollection = unsafe { definition.Triggers() }.ok()?;
    let mut count = 0i32;
    unsafe { collection.Count(&mut count) }.ok()?;
    let mut summary = TriggerSummary::default();
    let mut inputs = Vec::new();
    for index in 1..=count {
        let Ok(trigger) = (unsafe { collection.get_Item(index) }) else {
            continue;
        };
        let mut enabled = VARIANT_BOOL::from(true);
        let _ = unsafe { trigger.Enabled(&mut enabled) };
        let enabled = enabled.as_bool();
        let mut kind = TASK_TRIGGER_TYPE2::default();
        if unsafe { trigger.Type(&mut kind) }.is_err() {
            continue;
        }
        let Some(kind) = TriggerKind::from_type(kind) else {
            continue;
        };
        let boundary = trigger_start_boundary(&trigger);
        inputs.push(TriggerInput {
            kind,
            start_boundary: boundary,
            enabled,
        });
        if !enabled {
            continue;
        }
        summary.kinds |= kind.bit();
        if kind == TriggerKind::Logon {
            let mut user_id = BSTR::new();
            if let Ok(logon) = trigger.cast::<ILogonTrigger>() {
                let _ = unsafe { logon.UserId(&mut user_id) };
            }
            let raw_user = user_id.to_string();
            match classify_account(raw_user.trim(), current_sid, || paths.expired()) {
                None | Some(Subject::BroadGroup) | Some(Subject::SystemService) => {
                    summary.any_user_logon = true;
                }
                Some(Subject::CurrentUser) => summary.current_user_logon = true,
                Some(Subject::OtherUser) => summary.other_user_logon = true,
            }
        }
    }
    summary.triggers = summarize_triggers(&inputs);
    Some(summary)
}

fn trigger_start_boundary(trigger: &ITrigger) -> Option<String> {
    let mut boundary = BSTR::new();
    if unsafe { trigger.StartBoundary(&mut boundary) }.is_err() {
        return None;
    }
    let text = boundary.to_string();
    (!text.trim().is_empty()).then_some(text)
}

fn read_principal(
    definition: &ITaskDefinition,
    current_sid: Option<&str>,
    paths: &dyn PathLookup,
) -> PrincipalSummary {
    let Ok(principal): Result<IPrincipal, _> = (unsafe { definition.Principal() }) else {
        return PrincipalSummary::default();
    };
    let mut run_level = TASK_RUNLEVEL_TYPE::default();
    let _ = unsafe { principal.RunLevel(&mut run_level) };

    let mut user_id = BSTR::new();
    let _ = unsafe { principal.UserId(&mut user_id) };
    let mut group_id = BSTR::new();
    let _ = unsafe { principal.GroupId(&mut group_id) };

    let account = {
        let u = user_id.to_string();
        if !u.trim().is_empty() {
            u
        } else {
            group_id.to_string()
        }
    };
    PrincipalSummary {
        subject: classify_account(account.trim(), current_sid, || paths.expired()),
        highest_run_level: run_level == TASK_RUNLEVEL_HIGHEST,
    }
}

fn classify_scope(triggers: &TriggerSummary, principal: PrincipalSummary) -> (&'static str, bool) {
    if principal.subject == Some(Subject::SystemService) {
        ("systemTask", true)
    } else if triggers.has_boot()
        || triggers.any_user_logon
        || principal.subject == Some(Subject::BroadGroup)
    {
        ("commonTask", true)
    } else if principal.subject == Some(Subject::OtherUser)
        || (!triggers.current_user_logon && triggers.other_user_logon)
    {
        ("otherTask", true)
    } else {
        ("userTask", principal.highest_run_level)
    }
}

/// The first executable action and how many other actions the task has.
fn read_exec_action(
    definition: &ITaskDefinition,
    paths: &dyn PathLookup,
) -> Option<(String, Option<String>, u32)> {
    let actions: IActionCollection = unsafe { definition.Actions() }.ok()?;
    let mut count = 0i32;
    unsafe { actions.Count(&mut count) }.ok()?;
    let mut first = None;
    for index in 1..=count {
        let Ok(action) = (unsafe { actions.get_Item(index) }) else {
            continue;
        };
        let mut kind = TASK_ACTION_TYPE::default();
        if unsafe { action.Type(&mut kind) }.is_err() || kind != TASK_ACTION_EXEC {
            continue;
        }
        if first.is_some() {
            continue;
        }
        let Ok(exec) = action.cast::<IExecAction>() else {
            continue;
        };
        let mut raw_path = BSTR::new();
        let mut raw_args = BSTR::new();
        let mut raw_dir = BSTR::new();
        if unsafe { exec.Path(&mut raw_path) }.is_err() {
            continue;
        }
        let _ = unsafe { exec.Arguments(&mut raw_args) };
        let _ = unsafe { exec.WorkingDirectory(&mut raw_dir) };
        first = resolve_exec_command(
            &raw_path.to_string(),
            &raw_args.to_string(),
            &raw_dir.to_string(),
            paths,
        );
    }
    let (command, path) = first?;
    let extra = u32::try_from(count).unwrap_or(0).saturating_sub(1);
    Some((command, path, extra))
}

fn resolve_exec_command(
    raw_path: &str,
    raw_args: &str,
    raw_dir: &str,
    lookup: &dyn PathLookup,
) -> Option<(String, Option<String>)> {
    let search_path = std::env::var_os("PATH");
    let system_root = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into());
    let mut fallback = |path: &str, lookup: &dyn PathLookup| {
        super::exe_from_command_lookup(path, search_path.as_deref(), lookup)
    };
    resolve_exec_command_with_lookup(
        raw_path,
        raw_args,
        raw_dir,
        &super::expand,
        &system_root,
        search_path.as_deref(),
        lookup,
        &mut fallback,
    )
}

/// Task Scheduler accepts nested quotes around the entire program path.
fn unquote_program(expanded_path: &str) -> Option<&str> {
    let mut unquoted = expanded_path.trim();
    for _ in 0..8 {
        let Some(inner) = unquoted.strip_prefix('"').and_then(|s| s.strip_suffix('"')) else {
            break;
        };
        unquoted = inner.trim();
    }
    if unquoted.chars().all(|c| c == '"' || c.is_whitespace()) {
        return None;
    }
    Some(unquoted)
}

#[cfg(test)]
struct FileProbe<'a>(&'a dyn Fn(&Path) -> bool);

#[cfg(test)]
impl PathLookup for FileProbe<'_> {
    fn expired(&self) -> bool {
        false
    }

    fn is_network(&self, _path: &Path) -> bool {
        false
    }

    fn file_exists(&self, path: &Path) -> bool {
        (self.0)(path)
    }
}

#[cfg(test)]
#[allow(clippy::too_many_arguments)]
fn resolve_exec_command_with(
    raw_path: &str,
    raw_args: &str,
    raw_dir: &str,
    expand: &dyn Fn(&str) -> String,
    system_root: &str,
    search_path: Option<&std::ffi::OsStr>,
    is_file: &dyn Fn(&Path) -> bool,
    fallback_exe: &dyn Fn(&str) -> Option<String>,
) -> Option<(String, Option<String>)> {
    let lookup = FileProbe(is_file);
    let mut fallback = |command: &str, _: &dyn PathLookup| fallback_exe(command);
    resolve_exec_command_with_lookup(
        raw_path,
        raw_args,
        raw_dir,
        expand,
        system_root,
        search_path,
        &lookup,
        &mut fallback,
    )
}

#[allow(clippy::too_many_arguments)]
fn resolve_exec_command_with_lookup(
    raw_path: &str,
    raw_args: &str,
    raw_dir: &str,
    expand: &dyn Fn(&str) -> String,
    system_root: &str,
    search_path: Option<&std::ffi::OsStr>,
    lookup: &dyn PathLookup,
    fallback_exe: &mut dyn FnMut(&str, &dyn PathLookup) -> Option<String>,
) -> Option<(String, Option<String>)> {
    let expanded_path = expand(raw_path.trim());
    let unquoted = unquote_program(&expanded_path)?;
    let expanded_args = expand(raw_args.trim());

    if let Some(resolved) = task_program_with(unquoted, raw_dir, system_root, search_path, lookup) {
        let command = if expanded_args.is_empty() {
            format!("\"{resolved}\"")
        } else {
            format!("\"{resolved}\" {expanded_args}")
        };
        return Some((command, Some(resolved)));
    }

    // Some tasks put arguments in <Command> instead of <Arguments>.
    let exe = fallback_exe(&expanded_path, lookup);
    let combined = if expanded_args.is_empty() {
        expanded_path
    } else {
        format!("{expanded_path} {expanded_args}")
    };
    Some((combined, exe))
}

/// The program an Exec action runs, as Task Scheduler finds it: a bare file
/// name is looked for in the working directory first, then in System32 and on
/// PATH, with `.exe` added when it has no extension. The working directory
/// counts only as written: a quoted one, or one with environment variables,
/// finds nothing there. A relative path with a folder is not looked up in
/// the working directory.
fn task_program_with(
    program: &str,
    raw_dir: &str,
    system_root: &str,
    search_path: Option<&std::ffi::OsStr>,
    lookup: &dyn PathLookup,
) -> Option<String> {
    let path = Path::new(program);
    if !program.contains(['\\', '/', ':']) {
        let directory = Some(Path::new(raw_dir.trim())).filter(|dir| dir.is_absolute());
        if let Some(found) = find_program(program, directory, system_root, search_path, lookup) {
            return Some(found);
        }
        // A blank may separate arguments put in the program instead: the
        // caller splits them.
        if program.contains([' ', '\t']) {
            return None;
        }
        // Missing: name it where the task would have found it. The caller
        // checks whether it exists.
        let file = directory.map_or_else(|| path.to_path_buf(), |dir| dir.join(path));
        return Some(file.to_string_lossy().into_owned());
    }
    if path.is_absolute() && path.extension().is_none() && !lookup.is_file(path) {
        let exe = path.with_extension("exe");
        if lookup.is_file(&exe) {
            return Some(exe.to_string_lossy().into_owned());
        }
    }
    (!program.contains([' ', '\t']) || lookup.is_file(path)).then(|| program.to_owned())
}

fn find_program(
    program: &str,
    directory: Option<&Path>,
    system_root: &str,
    search_path: Option<&std::ffi::OsStr>,
    lookup: &dyn PathLookup,
) -> Option<String> {
    let dirs = directory
        .map(Path::to_path_buf)
        .into_iter()
        .chain(std::iter::once(Path::new(system_root).join("System32")))
        .chain(
            search_path
                .into_iter()
                .flat_map(std::env::split_paths)
                .filter(|path| !path.as_os_str().is_empty()),
        );
    let with_exe = Path::new(program)
        .extension()
        .is_none()
        .then(|| format!("{program}.exe"));
    for dir in dirs {
        if lookup.expired() {
            break;
        }
        for name in std::iter::once(program).chain(with_exe.as_deref()) {
            let file = dir.join(name);
            if lookup.is_file(&file) {
                return Some(
                    std::path::absolute(&file)
                        .unwrap_or(file)
                        .to_string_lossy()
                        .into_owned(),
                );
            }
        }
    }
    None
}

fn task_display_name(task_name: &str, description: Option<&str>, exe_path: Option<&str>) -> String {
    let is_script_host = exe_path
        .and_then(|p| Path::new(p).file_name())
        .and_then(|n| n.to_str())
        .is_some_and(|name| {
            SCRIPT_HOSTS
                .iter()
                .any(|host| name.eq_ignore_ascii_case(host))
        });
    if is_script_host {
        return task_name.to_owned();
    }
    description
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| task_name.to_owned())
}

fn current_user_sid() -> Option<String> {
    let mut token = HANDLE::default();
    unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) }.ok()?;
    struct Guard(HANDLE);
    impl Drop for Guard {
        fn drop(&mut self) {
            unsafe {
                let _ = CloseHandle(self.0);
            }
        }
    }
    let _guard = Guard(token);
    let mut needed = 0u32;
    let _ = unsafe { GetTokenInformation(token, TokenUser, None, 0, &mut needed) };
    if needed == 0 {
        return None;
    }
    let mut buf = vec![0u8; needed as usize];
    unsafe {
        GetTokenInformation(
            token,
            TokenUser,
            Some(buf.as_mut_ptr().cast()),
            needed,
            &mut needed,
        )
    }
    .ok()?;
    let user = unsafe { &*(buf.as_ptr() as *const TOKEN_USER) };
    sid_to_string(user.User.Sid)
}

fn sid_to_string(sid: PSID) -> Option<String> {
    let mut text = PWSTR::null();
    unsafe { ConvertSidToStringSidW(sid, &mut text) }.ok()?;
    struct LocalGuard(PWSTR);
    impl Drop for LocalGuard {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe {
                    let _ = LocalFree(Some(HLOCAL(self.0.0.cast())));
                }
            }
        }
    }
    let _guard = LocalGuard(text);
    let s = unsafe { text.to_string() }.ok()?;
    (!s.is_empty()).then(|| s.to_ascii_uppercase())
}

fn resolve_account_sid(account: &str, expired: impl Fn() -> bool) -> Option<String> {
    let trimmed = account.trim();
    if trimmed.is_empty() {
        return None;
    }
    if trimmed.len() > 4
        && trimmed
            .get(..4)
            .is_some_and(|prefix| prefix.eq_ignore_ascii_case("S-1-"))
    {
        return Some(trimmed.to_ascii_uppercase());
    }
    match trimmed.to_ascii_uppercase().as_str() {
        "SYSTEM" | "LOCALSYSTEM" | "NT AUTHORITY\\SYSTEM" => return Some("S-1-5-18".into()),
        "LOCAL SERVICE" | "NT AUTHORITY\\LOCAL SERVICE" => return Some("S-1-5-19".into()),
        "NETWORK SERVICE" | "NT AUTHORITY\\NETWORK SERVICE" => return Some("S-1-5-20".into()),
        "ADMINISTRATORS" | "BUILTIN\\ADMINISTRATORS" => return Some("S-1-5-32-544".into()),
        "USERS" | "BUILTIN\\USERS" => return Some("S-1-5-32-545".into()),
        "INTERACTIVE" | "NT AUTHORITY\\INTERACTIVE" => return Some("S-1-5-4".into()),
        "AUTHENTICATED USERS" | "NT AUTHORITY\\AUTHENTICATED USERS" => {
            return Some("S-1-5-11".into());
        }
        "EVERYONE" => return Some("S-1-1-0".into()),
        _ => {}
    }

    if expired() {
        return None;
    }
    let name_w = wide(trimmed);
    let mut sid_len = 0u32;
    let mut domain_len = 0u32;
    let mut kind = SID_NAME_USE::default();
    let _ = unsafe {
        LookupAccountNameW(
            PCWSTR::null(),
            PCWSTR(name_w.as_ptr()),
            None,
            &mut sid_len,
            None,
            &mut domain_len,
            &mut kind,
        )
    };
    if sid_len == 0 || sid_len > 1024 || domain_len > 1024 || expired() {
        return None;
    }
    let mut sid_buf = vec![0u8; sid_len as usize];
    let mut domain_buf = vec![0u16; domain_len as usize];
    unsafe {
        LookupAccountNameW(
            PCWSTR::null(),
            PCWSTR(name_w.as_ptr()),
            Some(PSID(sid_buf.as_mut_ptr().cast())),
            &mut sid_len,
            Some(PWSTR(domain_buf.as_mut_ptr())),
            &mut domain_len,
            &mut kind,
        )
    }
    .ok()?;
    let _ = &domain_buf;
    sid_to_string(PSID(sid_buf.as_ptr() as *mut _))
}

fn classify_sid(sid: &str, current_sid: Option<&str>) -> Subject {
    if current_sid.is_some_and(|me| me.eq_ignore_ascii_case(sid)) {
        return Subject::CurrentUser;
    }
    match sid.to_ascii_uppercase().as_str() {
        "S-1-5-18" | "S-1-5-19" | "S-1-5-20" => Subject::SystemService,
        "S-1-1-0" | "S-1-5-4" | "S-1-5-11" | "S-1-5-32-544" | "S-1-5-32-545" => Subject::BroadGroup,
        _ => Subject::OtherUser,
    }
}

fn classify_account(
    account: &str,
    current_sid: Option<&str>,
    expired: impl Fn() -> bool,
) -> Option<Subject> {
    if account.trim().is_empty() {
        return None;
    }
    Some(match resolve_account_sid(account, expired) {
        Some(sid) => classify_sid(&sid, current_sid),
        None => Subject::OtherUser,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn system_folders_and_invalid_task_paths_are_rejected() {
        assert!(is_microsoft_folder(r"\Microsoft"));
        assert!(is_microsoft_folder(r"\Microsoft\Windows"));
        assert!(is_microsoft_folder(r"\Microsoft\Windows\Defrag"));
        assert!(is_microsoft_folder(
            r"/microsoft/windows/Shell/CreateObjectTask"
        ));
        assert!(!is_microsoft_folder(r"\MicrosoftEdgeUpdate"));
        assert!(!is_microsoft_folder(r"\Microsoft Office"));
        assert!(!is_microsoft_folder(r"\GoogleSystem\GoogleUpdater"));
        assert!(!is_microsoft_folder(r"\"));

        assert_eq!(split_task_path(r"\MyTask").unwrap(), ("\\", "MyTask"));
        assert_eq!(
            split_task_path(r"\Vendor\Updater\LogonCheck").unwrap(),
            (r"\Vendor\Updater", "LogonCheck")
        );

        assert!(matches!(
            split_task_path(r"\Microsoft\Windows\Defrag\ScheduledDefrag"),
            Err(ActionError::Refused)
        ));
        assert!(matches!(
            split_task_path(r"\Microsoft\Office\Update"),
            Err(ActionError::Refused)
        ));
        for bad in [
            "",
            "\\",
            "MyTask",
            r"\Trailing\",
            r"\A\..\B",
            r"\A//B",
            "\\A\0B",
        ] {
            assert!(split_task_path(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn hidden_system_tasks_are_excluded_but_user_hidden_tasks_remain() {
        assert!(excluded_task(r"\Microsoft\Office", false, false));
        assert!(excluded_task(r"\Vendor", true, true));
        assert!(!excluded_task(r"\Vendor", true, false));
        assert!(!excluded_task(r"\Vendor", false, true));
        assert!(!excluded_task(r"\Vendor", false, false));

        let version = VersionInfo {
            company: Some("Microsoft Corporation".into()),
            product_name: Some("Microsoft® Windows® Operating System".into()),
            ..VersionInfo::default()
        };
        let system32 = format!(r"C:\Windows\System32\{}", "task.exe");
        assert!(is_os_component(&system32, &version, r"C:\Windows"));
        assert!(!is_os_component(
            r"C:\Program Files\Contoso\task.exe",
            &version,
            r"C:\Windows"
        ));
        let third_party = VersionInfo {
            company: Some("Contoso".into()),
            product_name: Some("Microsoft Windows Operating System".into()),
            ..VersionInfo::default()
        };
        assert!(!is_os_component(&system32, &third_party, r"C:\Windows"));
    }

    #[test]
    fn trigger_summary_keeps_enabled_kinds_with_their_local_time() {
        let inputs = [
            TriggerInput {
                kind: TriggerKind::Boot,
                start_boundary: None,
                enabled: true,
            },
            TriggerInput {
                kind: TriggerKind::Logon,
                start_boundary: None,
                enabled: true,
            },
            TriggerInput {
                kind: TriggerKind::Time,
                start_boundary: Some("2025-01-01T09:05:00".into()),
                enabled: true,
            },
            TriggerInput {
                kind: TriggerKind::Daily,
                start_boundary: Some("2025-01-01T18:30:00".into()),
                enabled: true,
            },
            TriggerInput {
                kind: TriggerKind::Weekly,
                start_boundary: Some("2025-01-01T07:00:00".into()),
                enabled: false,
            },
            TriggerInput {
                kind: TriggerKind::Monthly,
                start_boundary: None,
                enabled: true,
            },
            TriggerInput {
                kind: TriggerKind::Daily,
                start_boundary: Some("2025-01-01T18:30:00".into()),
                enabled: true,
            },
        ];
        assert_eq!(
            summarize_triggers(&inputs),
            vec![
                TriggerInfo {
                    kind: "boot",
                    time: None,
                },
                TriggerInfo {
                    kind: "logon",
                    time: None,
                },
                TriggerInfo {
                    kind: "time",
                    time: Some("09:05".into()),
                },
                TriggerInfo {
                    kind: "daily",
                    time: Some("18:30".into()),
                },
                TriggerInfo {
                    kind: "monthly",
                    time: None,
                },
            ]
        );
        assert_eq!(time_of_day("2025-01-01T09:05:00"), Some("09:05".into()));
        assert_eq!(time_of_day("2025-01-01 23:59:59"), Some("23:59".into()));
        assert_eq!(time_of_day("2025-01-01T24:00:00"), None);
        assert_eq!(time_of_day(""), None);
        let many: Vec<_> = (0..10)
            .map(|hour| TriggerInput {
                kind: TriggerKind::Daily,
                start_boundary: Some(format!("2025-01-01T{hour:02}:00:00")),
                enabled: true,
            })
            .collect();
        assert_eq!(summarize_triggers(&many).len(), MAX_DISPLAY_TRIGGERS);
    }

    #[test]
    fn account_names_with_multibyte_prefixes_are_classified() {
        assert_eq!(
            classify_account("Üser Audit", None, || false),
            Some(Subject::OtherUser)
        );
        assert_eq!(
            resolve_account_sid("s-1-5-18", || false).as_deref(),
            Some("S-1-5-18")
        );
        // Past the deadline only the cheap built-in names are resolved.
        assert_eq!(
            resolve_account_sid("s-1-5-18", || true).as_deref(),
            Some("S-1-5-18")
        );
        assert_eq!(resolve_account_sid(r"Contoso\Someone", || true), None);
    }

    #[test]
    fn scope_classification_separates_current_user_all_users_system_and_other_accounts() {
        let me = Some("S-1-5-21-1000-2000-3000-1001");
        assert_eq!(
            classify_sid("S-1-5-21-1000-2000-3000-1001", me),
            Subject::CurrentUser
        );
        assert_eq!(classify_sid("S-1-5-18", me), Subject::SystemService);
        assert_eq!(classify_sid("S-1-5-32-545", me), Subject::BroadGroup);
        assert_eq!(
            classify_sid("S-1-5-21-1000-2000-3000-1002", me),
            Subject::OtherUser
        );

        let logon_current = TriggerSummary {
            kinds: TriggerKind::LOGON,
            current_user_logon: true,
            ..Default::default()
        };
        let time = TriggerSummary {
            kinds: TriggerKind::TIME,
            ..Default::default()
        };
        let boot = TriggerSummary {
            kinds: TriggerKind::BOOT,
            ..Default::default()
        };
        let standard = PrincipalSummary {
            subject: Some(Subject::CurrentUser),
            highest_run_level: false,
        };
        let elevated = PrincipalSummary {
            subject: Some(Subject::CurrentUser),
            highest_run_level: true,
        };
        assert_eq!(
            classify_scope(&logon_current, standard),
            ("userTask", false)
        );
        assert_eq!(classify_scope(&logon_current, elevated), ("userTask", true));
        assert_eq!(
            classify_scope(
                &boot,
                PrincipalSummary {
                    subject: Some(Subject::SystemService),
                    highest_run_level: true,
                },
            ),
            ("systemTask", true)
        );
        assert_eq!(
            classify_scope(
                &TriggerSummary {
                    kinds: TriggerKind::LOGON,
                    any_user_logon: true,
                    ..Default::default()
                },
                standard,
            ),
            ("commonTask", true)
        );
        assert_eq!(
            classify_scope(
                &TriggerSummary {
                    kinds: TriggerKind::LOGON,
                    other_user_logon: true,
                    ..Default::default()
                },
                PrincipalSummary {
                    subject: Some(Subject::OtherUser),
                    highest_run_level: false,
                },
            ),
            ("otherTask", true)
        );
        assert_eq!(classify_scope(&time, standard), ("userTask", false));
    }

    fn fake_files(files: &[&str]) -> impl Fn(&Path) -> bool {
        let files: Vec<String> = files.iter().map(|path| path.to_lowercase()).collect();
        move |path: &Path| {
            let text = path.to_string_lossy().to_lowercase();
            files.contains(&text)
        }
    }

    fn expand_env(text: &str) -> String {
        text.replace(r"%SystemRoot%", r"C:\Windows")
            .replace(r"%TEMP%", r"C:\Temp\goodgood")
    }

    fn fallback(command: &str) -> Option<String> {
        Some(format!("fallback:{command}"))
    }

    struct FakePath {
        remote: bool,
        expired: bool,
        files: Vec<String>,
        calls: std::cell::RefCell<Vec<String>>,
    }

    impl PathLookup for FakePath {
        fn expired(&self) -> bool {
            self.expired
        }

        fn is_network(&self, path: &Path) -> bool {
            self.remote && path.to_string_lossy().starts_with(r"\\")
        }

        fn file_exists(&self, path: &Path) -> bool {
            let text = path.to_string_lossy().into_owned();
            self.calls.borrow_mut().push(text.clone());
            self.files.iter().any(|file| file == &text)
        }
    }

    #[test]
    fn network_task_targets_skip_file_version_and_account_lookups() {
        let remote = FakePath {
            remote: true,
            expired: false,
            files: Vec::new(),
            calls: std::cell::RefCell::new(Vec::new()),
        };
        let probes = std::cell::Cell::new(0);
        let version = |_: &str| {
            probes.set(probes.get() + 1);
            VersionInfo::default()
        };
        let icon = |_: &str| {
            probes.set(probes.get() + 1);
            None
        };
        let (exists, publisher, description, icon_id, os_binary) = inspect_target(
            Some(r"\\server\share\app.exe"),
            &remote,
            r"C:\Windows",
            &version,
            &icon,
        );
        assert!(exists);
        assert_eq!((publisher, description, icon_id), (None, None, None));
        assert!(!os_binary);
        assert_eq!(probes.get(), 0);
        assert!(remote.calls.borrow().is_empty());

        let local = FakePath {
            remote: false,
            expired: false,
            files: vec![r"C:\apps\app.exe".into()],
            calls: std::cell::RefCell::new(Vec::new()),
        };
        let version = |_: &str| VersionInfo {
            company: Some("Contoso".into()),
            ..VersionInfo::default()
        };
        let icon = |_: &str| Some(7);
        let (exists, publisher, _, icon_id, _) = inspect_target(
            Some(r"C:\apps\app.exe"),
            &local,
            r"C:\Windows",
            &version,
            &icon,
        );
        assert!(exists);
        assert_eq!(publisher.as_deref(), Some("Contoso"));
        assert_eq!(icon_id, Some(7));
        assert_eq!(local.calls.borrow().len(), 1);

        let expired = FakePath {
            remote: false,
            expired: true,
            files: Vec::new(),
            calls: std::cell::RefCell::new(Vec::new()),
        };
        let (exists, ..) = inspect_target(
            Some(r"C:\apps\missing.exe"),
            &expired,
            r"C:\Windows",
            &|_| panic!("version read after the deadline"),
            &|_| panic!("icon read after the deadline"),
        );
        assert!(exists);
        assert!(expired.calls.borrow().is_empty());

        let mut fallback = |path: &str, _: &dyn PathLookup| Some(format!("fallback:{path}"));
        let resolved = resolve_exec_command_with_lookup(
            r"\\server\share\app.exe",
            "--flag",
            "",
            &expand_env,
            r"C:\Windows",
            None,
            &remote,
            &mut fallback,
        )
        .unwrap();
        assert_eq!(resolved.1.as_deref(), Some(r"\\server\share\app.exe"));
        assert!(remote.calls.borrow().is_empty());
    }

    #[test]
    fn exec_action_strips_nested_quotes_from_the_program_only() {
        let files = fake_files(&[r"C:\Program Files\Contoso Agent\agent.exe"]);
        let args = r#"--name "Contoso Agent""#;
        for quotes in ["\"", "\"\"", "\"\"\""] {
            let result = resolve_exec_command_with(
                &format!(r" {quotes}C:\Program Files\Contoso Agent\agent.exe{quotes} "),
                args,
                "",
                &expand_env,
                r"C:\Windows",
                None,
                &files,
                &fallback,
            )
            .unwrap();
            assert_eq!(
                result.0,
                format!(r#""C:\Program Files\Contoso Agent\agent.exe" {args}"#)
            );
            assert_eq!(
                result.1.as_deref(),
                Some(r"C:\Program Files\Contoso Agent\agent.exe")
            );
        }
        let many_quotes = "\"".repeat(40);
        for empty in ["", " \t", "\"", "\"\"", "\" \" \"", &many_quotes] {
            assert!(
                resolve_exec_command_with(
                    empty,
                    args,
                    "",
                    &expand_env,
                    r"C:\Windows",
                    None,
                    &files,
                    &fallback,
                )
                .is_none(),
                "{empty:?}"
            );
        }
    }

    #[test]
    fn exec_action_expands_environment_variables() {
        let files = fake_files(&[r"C:\Windows\System32\cmd.exe"]);
        let result = resolve_exec_command_with(
            r#""%SystemRoot%\System32\cmd.exe""#,
            "/c exit",
            "",
            &expand_env,
            r"C:\Windows",
            None,
            &files,
            &fallback,
        )
        .unwrap();
        assert_eq!(result.1.as_deref(), Some(r"C:\Windows\System32\cmd.exe"));
        assert!(result.0.ends_with("/c exit"));
        // Environment variables in the working directory are not expanded by
        // Task Scheduler, so that directory is not searched.
        let in_temp = resolve_exec_command_with(
            "cmd.exe",
            "",
            r"%TEMP%",
            &expand_env,
            r"C:\Windows",
            None,
            &files,
            &fallback,
        )
        .unwrap();
        assert_eq!(in_temp.1.as_deref(), Some(r"C:\Windows\System32\cmd.exe"));
    }

    #[test]
    fn exec_action_uses_its_working_directory_before_system32_and_path() {
        let files = fake_files(&[
            r"C:\Work\cmd.exe",
            r"C:\Windows\System32\cmd.exe",
            r"C:\Tools\cmd.exe",
        ]);
        let search = std::env::join_paths(["C:\\Tools"]).unwrap();
        let found = |raw_dir: &str, path: Option<&std::ffi::OsStr>| {
            resolve_exec_command_with(
                "cmd",
                "",
                raw_dir,
                &expand_env,
                r"C:\Windows",
                path,
                &files,
                &fallback,
            )
            .unwrap()
            .1
        };
        assert_eq!(found(r"C:\Work", None).as_deref(), Some(r"C:\Work\cmd.exe"));
        // A quoted or variable working directory is not an absolute literal
        // path to Task Scheduler, so System32 wins before PATH.
        assert_eq!(
            found(r#""C:\Work""#, Some(&search)).as_deref(),
            Some(r"C:\Windows\System32\cmd.exe")
        );
        assert_eq!(
            found(r"C:\Windows\System32", Some(&search)).as_deref(),
            Some(r"C:\Windows\System32\cmd.exe")
        );
        let path_only = fake_files(&[r"C:\Tools\cmd.exe"]);
        let via_path = resolve_exec_command_with(
            "cmd.exe",
            "",
            "",
            &expand_env,
            r"C:\Windows",
            Some(&search),
            &path_only,
            &fallback,
        )
        .unwrap();
        assert_eq!(via_path.1.as_deref(), Some(r"C:\Tools\cmd.exe"));
        // A missing bare name is looked for where the task would have looked,
        // never in GoodGood's own current directory.
        let missing = resolve_exec_command_with(
            "Cargo.toml",
            "",
            r"C:\Work",
            &expand_env,
            r"C:\Windows",
            None,
            &fake_files(&[]),
            &fallback,
        )
        .unwrap();
        assert_eq!(missing.1.as_deref(), Some(r"C:\Work\Cargo.toml"));
    }

    #[test]
    fn exec_action_adds_exe_without_searching_subfolders_in_working_directory() {
        let files = fake_files(&[r"C:\Windows\System32\cmd.exe"]);
        let result = resolve_exec_command_with(
            r"C:\Windows\System32\cmd",
            "",
            "",
            &expand_env,
            r"C:\Windows",
            None,
            &files,
            &fallback,
        )
        .unwrap();
        assert_eq!(result.1.as_deref(), Some(r"C:\Windows\System32\cmd.exe"));
        let relative = resolve_exec_command_with(
            r"System32\cmd.exe",
            "",
            r"C:\Windows",
            &expand_env,
            r"C:\Windows",
            None,
            &files,
            &fallback,
        )
        .unwrap();
        assert_eq!(relative.1.as_deref(), Some(r"System32\cmd.exe"));
    }

    #[test]
    fn exec_action_keeps_script_task_names_and_program_descriptions() {
        let (cmd, exe) = resolve_exec_command_with(
            r#""C:\Program Files\Contoso\agent.exe""#,
            "--minimized",
            "",
            &expand_env,
            r"C:\Windows",
            None,
            &fake_files(&[r"C:\Program Files\Contoso\agent.exe"]),
            &fallback,
        )
        .unwrap();
        assert_eq!(cmd, r#""C:\Program Files\Contoso\agent.exe" --minimized"#);
        assert_eq!(exe.as_deref(), Some(r"C:\Program Files\Contoso\agent.exe"));

        assert_eq!(
            task_display_name(
                "MountWorkDrive",
                Some("Windows PowerShell"),
                Some(r"C:\Windows\System32\WindowsPowerShell\v1.0\powershell.exe"),
            ),
            "MountWorkDrive"
        );
        assert_eq!(
            task_display_name(
                "ContosoUpdaterTaskMachine",
                Some("Contoso Updater"),
                Some(r"C:\Program Files\Contoso\Updater.exe"),
            ),
            "Contoso Updater"
        );
        assert_eq!(
            task_display_name("CustomRustTool", None, Some(r"D:\bin\tool.exe")),
            "CustomRustTool"
        );
    }

    #[test]
    fn real_task_query_is_read_only_and_hides_microsoft_tasks() {
        let meta = MetaStore::new();
        let items = list(&meta);
        assert!(items.iter().all(|item| {
            split_task_path(&item.entry).is_ok_and(|(folder, _)| !is_microsoft_folder(folder))
        }));
        // Names are not printed: the test runs on a shared desktop.
    }

    fn task(name: &str, entry: &str) -> StartupItem {
        StartupItem {
            id: format!("userTask|{entry}"),
            name: name.to_owned(),
            entry: entry.to_owned(),
            command: format!("\"{entry}\""),
            path: None,
            location: "userTask",
            triggers: Vec::new(),
            extra_actions: 0,
            machine: false,
            enabled: true,
            blocked: None,
            exists: true,
            publisher: None,
            description: None,
            icon: None,
            advanced: false,
            is_default: None,
        }
    }

    #[test]
    fn tasks_sharing_a_program_keep_distinct_task_names() {
        let mut items = vec![
            task("Contoso Updater", r"\Contoso\Update Check"),
            task("Contoso Updater", r"\Contoso\Update Repair"),
            task("Contoso Updater", r"\Other\Update Check"),
            task("Unique Description", r"\Contoso\Unique"),
        ];
        distinguish_task_names(&mut items);
        // A unique leaf keeps just the task name.
        assert_eq!(items[1].name, "Update Repair");
        // A leaf two folders share falls back to the full task path.
        assert_eq!(items[0].name, r"Contoso\Update Check");
        assert_eq!(items[2].name, r"Other\Update Check");
        assert_eq!(items[3].name, "Unique Description");
        let names: HashSet<&str> = items.iter().map(|item| item.name.as_str()).collect();
        assert_eq!(names.len(), items.len());
    }
}
