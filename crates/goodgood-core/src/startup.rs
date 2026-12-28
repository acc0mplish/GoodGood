//! Programs that start at logon, boot or on a schedule: Run keys, Startup
//! folders, packaged startup tasks and non-system scheduled tasks. Each source
//! retains its own identity and Windows enabled/disabled state.

mod advanced;
mod packaged;
mod scheduled;

use std::cell::RefCell;
use std::collections::HashMap;
use std::io::ErrorKind;
use std::os::windows::fs::OpenOptionsExt;
use std::path::Path;
use std::time::Instant;

use serde::Serialize;
use windows::Win32::Foundation::{
    ERROR_FILE_NOT_FOUND, ERROR_MORE_DATA, ERROR_NO_MORE_ITEMS, ERROR_SUCCESS, FILETIME, MAX_PATH,
    WIN32_ERROR,
};
use windows::Win32::Storage::FileSystem::{DELETE, FILE_FLAG_OPEN_REPARSE_POINT, GetDriveTypeW};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize,
    IPersistFile, STGM_READ,
};
use windows::Win32::System::Environment::ExpandEnvironmentStringsW;
use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_READ, KEY_SET_VALUE, REG_BINARY,
    REG_EXPAND_SZ, REG_OPTION_NON_VOLATILE, REG_SZ, REG_VALUE_TYPE, RegCloseKey, RegCreateKeyExW,
    RegDeleteValueW, RegEnumValueW, RegOpenKeyExW, RegQueryValueExW, RegSetValueExW,
};
use windows::Win32::System::SystemInformation::GetSystemTimeAsFileTime;
use windows::Win32::UI::Shell::{
    FO_DELETE, FOF_ALLOWUNDO, FOF_NOCONFIRMATION, FOF_NOCONFIRMMKDIR, FOF_NOERRORUI, FOF_SILENT,
    IShellLinkW, SHFILEOPSTRUCTW, SHFileOperationW, ShellLink,
};
use windows::core::{Interface, PCWSTR, PWSTR};

use crate::actions::ActionError;
use crate::meta::{MetaStore, version_info};
use crate::util::{from_wide, wide};

const APPROVED: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved";

/// Whether `path` names a location on another machine, given a check for
/// mapped drives. Reads and checks nothing itself.
pub(super) fn is_network_path(path: &str, mut remote_drive: impl FnMut(char) -> bool) -> bool {
    let normalized = path.trim().trim_matches('"').replace('/', "\\");
    if normalized.starts_with(r"\\") {
        if normalized
            .get(..8)
            .is_some_and(|prefix| prefix.eq_ignore_ascii_case(r"\\?\UNC\"))
        {
            return true;
        }
        return !normalized.starts_with(r"\\?\") && !normalized.starts_with(r"\\.\");
    }
    let bytes = normalized.as_bytes();
    if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        return remote_drive(bytes[0].to_ascii_uppercase() as char);
    }
    false
}

/// Whether a drive letter is a mapped network drive, remembered in `cache`.
pub(super) fn remote_drive(letter: char, cache: &mut HashMap<char, bool>) -> bool {
    if let Some(remote) = cache.get(&letter) {
        return *remote;
    }
    let root = wide(&format!("{letter}:\\"));
    // `DRIVE_REMOTE` from winbase.h.
    const DRIVE_REMOTE: u32 = 4;
    let remote = unsafe { GetDriveTypeW(PCWSTR(root.as_ptr())) == DRIVE_REMOTE };
    cache.insert(letter, remote);
    remote
}

/// Checks path existence while skipping remote paths and checks past a
/// deadline, so an unresponsive share cannot hold up the startup list.
pub(super) trait PathLookup {
    fn expired(&self) -> bool;
    fn is_network(&self, path: &Path) -> bool;
    fn file_exists(&self, path: &Path) -> bool;

    fn checkable(&self, path: &Path) -> bool {
        !self.expired() && !self.is_network(path)
    }

    fn is_file(&self, path: &Path) -> bool {
        self.checkable(path) && self.file_exists(path)
    }
}

/// The production lookup: a deadline and mapped-drive checks cached for one
/// pass. `None` deadline means only remote paths are skipped.
pub(super) struct PathContext {
    deadline: Option<Instant>,
    remote_drives: RefCell<HashMap<char, bool>>,
}

impl PathContext {
    pub(super) fn new(deadline: Instant) -> Self {
        Self {
            deadline: Some(deadline),
            remote_drives: RefCell::new(HashMap::new()),
        }
    }

    pub(super) fn without_deadline() -> Self {
        Self {
            deadline: None,
            remote_drives: RefCell::new(HashMap::new()),
        }
    }
}

impl PathLookup for PathContext {
    fn expired(&self) -> bool {
        self.deadline
            .is_some_and(|deadline| Instant::now() >= deadline)
    }

    fn is_network(&self, path: &Path) -> bool {
        let mut cache = self.remote_drives.borrow_mut();
        is_network_path(&path.to_string_lossy(), |letter| {
            remote_drive(letter, &mut cache)
        })
    }

    fn file_exists(&self, path: &Path) -> bool {
        path.is_file()
    }
}

/// A plain local file check for callers without a path context or tests that
/// inject their own file predicate.
struct ClosureLookup<F> {
    file: RefCell<F>,
    deadline: Option<Instant>,
}

impl<F: FnMut(&Path) -> bool> PathLookup for ClosureLookup<F> {
    fn expired(&self) -> bool {
        self.deadline
            .is_some_and(|deadline| Instant::now() >= deadline)
    }

    fn is_network(&self, _path: &Path) -> bool {
        false
    }

    fn file_exists(&self, path: &Path) -> bool {
        (self.file.borrow_mut())(path)
    }
}

/// Used by classic startup entries so a network target never blocks the list.
fn classic_paths() -> PathContext {
    PathContext::without_deadline()
}

#[derive(Debug, Clone, Copy)]
struct Location {
    id: &'static str,
    root: HKEY,
    /// Registry key holding the entries, or None for a Startup folder.
    key: Option<&'static str>,
    /// Startup folder, relative to an environment variable.
    folder: Option<(&'static str, &'static str)>,
    approved: &'static str,
}

// HKEY wraps a raw pointer; these are predefined, process-independent handles.
unsafe impl Sync for Location {}

const LOCATIONS: &[Location] = &[
    Location {
        id: "hkcuRun",
        root: HKEY_CURRENT_USER,
        key: Some(r"Software\Microsoft\Windows\CurrentVersion\Run"),
        folder: None,
        approved: "Run",
    },
    Location {
        id: "hklmRun",
        root: HKEY_LOCAL_MACHINE,
        key: Some(r"Software\Microsoft\Windows\CurrentVersion\Run"),
        folder: None,
        approved: "Run",
    },
    Location {
        id: "hklmRun32",
        root: HKEY_LOCAL_MACHINE,
        key: Some(r"Software\WOW6432Node\Microsoft\Windows\CurrentVersion\Run"),
        folder: None,
        approved: "Run32",
    },
    Location {
        id: "userFolder",
        root: HKEY_CURRENT_USER,
        key: None,
        folder: Some(("APPDATA", r"Microsoft\Windows\Start Menu\Programs\Startup")),
        approved: "StartupFolder",
    },
    Location {
        id: "commonFolder",
        root: HKEY_LOCAL_MACHINE,
        key: None,
        folder: Some((
            "ProgramData",
            r"Microsoft\Windows\Start Menu\Programs\StartUp",
        )),
        approved: "StartupFolder",
    },
];

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TriggerInfo {
    /// `boot`, `logon`, `time`, `daily`, `weekly` or `monthly`.
    pub kind: &'static str,
    /// Local wall-clock time (`HH:MM`) when the trigger names one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub time: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StartupItem {
    /// `<location>|<entry>`; pass back to [`set_enabled`].
    pub id: String,
    pub name: String,
    /// Original registry value, shortcut name or packaged task identifier.
    pub entry: String,
    pub command: String,
    /// Executable the command runs, when it could be resolved.
    pub path: Option<String>,
    /// Run key, Startup folder, `package` or a scheduled task location.
    pub location: &'static str,
    /// Trigger kinds of a scheduled task, with local times where known;
    /// empty for Run keys, Startup folders and packaged startup tasks.
    pub triggers: Vec<TriggerInfo>,
    /// Number of actions besides the first executable action of a scheduled task.
    pub extra_actions: u32,
    /// Applies to all users (needs administrator rights to change).
    pub machine: bool,
    pub enabled: bool,
    /// `managed` or `unavailable`; None when the switch can be changed.
    pub blocked: Option<&'static str>,
    /// False when the target executable no longer exists.
    pub exists: bool,
    pub publisher: Option<String>,
    pub description: Option<String>,
    pub icon: Option<u32>,
    /// From one of the read-only advanced locations.
    pub advanced: bool,
    /// For an advanced entry, whether it holds the Windows default value.
    pub is_default: Option<bool>,
}

/// Locations of scheduled tasks, as opposed to Run keys, Startup folders and
/// packaged startup tasks.
const TASK_LOCATIONS: [&str; 4] = ["userTask", "commonTask", "systemTask", "otherTask"];

/// Whether the entry an ID names (`<location>|<name>`, as `set_enabled` and
/// `delete` route it) is a scheduled task. A task's own security settings
/// decide who may change or delete it, not file or registry permissions.
pub fn is_task_id(id: &str) -> bool {
    id.split_once('|')
        .is_some_and(|(location, _)| TASK_LOCATIONS.contains(&location))
}

/// Leaves the COM apartment this call entered, so a shared thread pool thread
/// does not stay in the MTA after its work is done.
struct Apartment(bool);

impl Apartment {
    fn new() -> Self {
        Self(unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_ok())
    }
}

impl Drop for Apartment {
    fn drop(&mut self) {
        if self.0 {
            unsafe { CoUninitialize() };
        }
    }
}

/// Closes a registry key on drop.
struct Key(HKEY);

impl Drop for Key {
    fn drop(&mut self) {
        unsafe {
            let _ = RegCloseKey(self.0);
        }
    }
}

fn open_key(
    root: HKEY,
    path: &str,
    access: windows::Win32::System::Registry::REG_SAM_FLAGS,
) -> Option<Key> {
    let w = wide(path);
    let mut key = HKEY::default();
    let result = unsafe { RegOpenKeyExW(root, PCWSTR(w.as_ptr()), None, access, &mut key) };
    if result != ERROR_SUCCESS && result.0 != 2 {
        crate::diagnostics::warn(
            "startup RegOpenKeyExW",
            format!(
                "{}; machine={}; key={}",
                crate::diagnostics::code(result.0),
                root == HKEY_LOCAL_MACHINE,
                crate::diagnostics::path(Path::new(path))
            ),
        );
    }
    (result == ERROR_SUCCESS).then_some(Key(key))
}

pub fn list(meta: &MetaStore) -> Vec<StartupItem> {
    let mut out = Vec::new();
    let paths = classic_paths();
    for loc in LOCATIONS {
        let entries = match (loc.key, loc.folder) {
            (Some(key), _) => registry_entries(loc.root, key, &paths),
            (None, Some(folder)) => folder_entries(folder),
            _ => Vec::new(),
        };
        let approved = open_key(loc.root, &format!(r"{APPROVED}\{}", loc.approved), KEY_READ);
        for (name, command, path) in entries {
            let enabled = approved.as_ref().is_none_or(|k| is_enabled(k, &name));
            let checked = path.as_deref().and_then(|p| {
                let p = Path::new(p);
                paths.checkable(p).then(|| paths.file_exists(p))
            });
            let exists = match (checked, path.is_some()) {
                (Some(found), _) => found,
                (None, true) => true,
                (None, false) => false,
            };
            let (publisher, description, icon) = if checked == Some(true) && !paths.expired() {
                let p = path.as_deref().unwrap_or_default();
                let v = version_info(p);
                let icon = if paths.expired() {
                    None
                } else {
                    meta.get_or_request(p).and_then(|m| m.icon)
                };
                (v.company, v.description, icon)
            } else {
                (None, None, None)
            };
            out.push(StartupItem {
                id: format!("{}|{}", loc.id, name),
                name: display_name(
                    &name,
                    loc.folder.is_some(),
                    description.as_deref(),
                    path.as_deref(),
                ),
                entry: name,
                command,
                path,
                location: loc.id,
                triggers: Vec::new(),
                extra_actions: 0,
                machine: loc.root == HKEY_LOCAL_MACHINE,
                enabled,
                blocked: None,
                exists,
                publisher,
                description,
                icon,
                advanced: false,
                is_default: None,
            });
        }
    }
    out.extend(packaged::list(meta));
    out.extend(scheduled::list(meta));
    out.extend(advanced::list());
    out
}

fn display_name(
    entry: &str,
    shortcut: bool,
    description: Option<&str>,
    path: Option<&str>,
) -> String {
    if shortcut {
        return if entry.to_ascii_lowercase().ends_with(".lnk") {
            entry[..entry.len() - 4].to_owned()
        } else {
            entry.to_owned()
        };
    }
    description
        .filter(|s| !s.trim().is_empty())
        .map(str::to_owned)
        .or_else(|| {
            path.and_then(|p| Path::new(p).file_name())
                .map(|s| s.to_string_lossy().into_owned())
        })
        .unwrap_or_else(|| entry.to_owned())
}

/// The most of a value that is shown: no command line is longer.
const LONGEST_COMMAND: usize = 32_767;
/// A larger value is listed by its name alone rather than read into memory.
const LARGEST_VALUE: usize = 4 << 20;

/// What `RegEnumValueW` says of a value.
struct Value {
    result: WIN32_ERROR,
    name_len: usize,
    kind: u32,
    /// Bytes of the value: read, or needed with `ERROR_MORE_DATA`.
    len: usize,
}

fn enum_value(key: &Key, index: u32, name: &mut [u16], data: Option<&mut [u16]>) -> Value {
    let mut name_len = name.len() as u32;
    let mut len = data.as_ref().map_or(0, |data| size_of_val(&**data)) as u32;
    let mut kind = 0u32;
    let result = unsafe {
        RegEnumValueW(
            key.0,
            index,
            Some(PWSTR(name.as_mut_ptr())),
            &mut name_len,
            None,
            Some(&mut kind),
            data.map(|data| data.as_mut_ptr().cast()),
            Some(&mut len),
        )
    };
    Value {
        result,
        name_len: name_len as usize,
        kind,
        len: len as usize,
    }
}

fn registry_entries(
    root: HKEY,
    path: &str,
    lookup: &dyn PathLookup,
) -> Vec<(String, String, Option<String>)> {
    let Some(key) = open_key(root, path, KEY_READ) else {
        return Vec::new();
    };
    let search_path = std::env::var_os("PATH");
    let mut out = Vec::new();
    let mut name = vec![0u16; 16384];
    let mut data = vec![0u16; 32 * 1024];
    let mut failures = 0;
    for index in 0.. {
        let mut value = enum_value(&key, index, &mut name, Some(&mut data));
        // Any program may write a value of any size here. One that hides the
        // entries after it, or itself, is just what this list is for.
        if value.result == ERROR_MORE_DATA && value.len <= LARGEST_VALUE {
            data.resize(value.len.div_ceil(2).max(data.len()), 0);
            value = enum_value(&key, index, &mut name, Some(&mut data));
        }
        let read = value.result == ERROR_SUCCESS;
        if value.result == ERROR_MORE_DATA {
            value = enum_value(&key, index, &mut name, None);
        }
        if value.result == ERROR_NO_MORE_ITEMS {
            break;
        }
        if value.result != ERROR_SUCCESS {
            crate::diagnostics::warn(
                "startup RegEnumValueW",
                crate::diagnostics::code(value.result.0),
            );
            // One value may be unreadable; a key deleted meanwhile fails at
            // every index.
            failures += 1;
            if failures == 16 {
                break;
            }
            continue;
        }
        if value.kind != REG_SZ.0 && value.kind != REG_EXPAND_SZ.0 {
            continue;
        }
        let name = String::from_utf16_lossy(&name[..value.name_len]);
        if !read {
            out.push((name, String::new(), None));
            continue;
        }
        let text = from_wide(&data[..value.len / 2]);
        let text = text.trim();
        let end = text.char_indices().nth(LONGEST_COMMAND);
        let command = expand(end.map_or(text, |(end, _)| &text[..end]));
        if command.is_empty() {
            continue;
        }
        let path = exe_from_command_lookup(&command, search_path.as_deref(), lookup);
        out.push((name, command, path));
    }
    out
}

fn folder_entries((var, rel): (&str, &str)) -> Vec<(String, String, Option<String>)> {
    let Ok(base) = std::env::var(var) else {
        return Vec::new();
    };
    let dir = Path::new(&base).join(rel);
    let Ok(read) = std::fs::read_dir(&dir) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for entry in read.flatten() {
        let file = entry.file_name().to_string_lossy().into_owned();
        if file.eq_ignore_ascii_case("desktop.ini") || !entry.path().is_file() {
            continue;
        }
        let full = entry.path().to_string_lossy().into_owned();
        let (command, path) = if file.to_lowercase().ends_with(".lnk") {
            match resolve_shortcut(&full) {
                Some((target, args)) if args.is_empty() => (format!("\"{target}\""), Some(target)),
                Some((target, args)) => (format!("\"{target}\" {args}"), Some(target)),
                None => (full.clone(), None),
            }
        } else {
            (format!("\"{full}\""), Some(full.clone()))
        };
        out.push((file, command, path));
    }
    out
}

fn expand(s: &str) -> String {
    if !s.contains('%') {
        return s.to_owned();
    }
    let w = wide(s);
    let mut buf = vec![0u16; 4096];
    let n = unsafe { ExpandEnvironmentStringsW(PCWSTR(w.as_ptr()), Some(&mut buf)) };
    if n == 0 || n as usize > buf.len() {
        s.to_owned()
    } else {
        from_wide(&buf)
    }
}

/// The executable a command line runs, resolved the way CreateProcess does
/// for unquoted paths containing spaces, with a plain local check.
fn exe_from_command(command: &str) -> Option<String> {
    let lookup = ClosureLookup {
        file: RefCell::new(|path: &Path| path.is_file()),
        deadline: None,
    };
    exe_from_command_lookup(command, std::env::var_os("PATH").as_deref(), &lookup)
}

/// The executable a command line runs, resolved the way CreateProcess does
/// for unquoted paths containing spaces, checking existence through `lookup`.
pub(super) fn exe_from_command_lookup(
    command: &str,
    search_path: Option<&std::ffi::OsStr>,
    lookup: &dyn PathLookup,
) -> Option<String> {
    program_of_with_lookup(command, search_path, lookup)
}

#[cfg(test)]
fn exe_from_command_with_path(
    command: &str,
    search_path: Option<&std::ffi::OsStr>,
) -> Option<String> {
    let lookup = ClosureLookup {
        file: RefCell::new(|path: &Path| path.is_file()),
        deadline: None,
    };
    exe_from_command_lookup(command, search_path, &lookup)
}

#[cfg(test)]
fn program_of(
    command: &str,
    search_path: Option<&std::ffi::OsStr>,
    is_file: impl FnMut(&Path) -> bool,
) -> Option<String> {
    let lookup = ClosureLookup {
        file: RefCell::new(is_file),
        deadline: None,
    };
    program_of_with_lookup(command, search_path, &lookup)
}

fn program_of_with_lookup(
    command: &str,
    search_path: Option<&std::ffi::OsStr>,
    lookup: &dyn PathLookup,
) -> Option<String> {
    let cmd = command.trim();
    let first = if let Some(rest) = cmd.strip_prefix('"') {
        rest.split('"').next().filter(|s| !s.is_empty())?
    } else {
        let first = cmd.split([' ', '\t']).next()?;
        // `CreateProcess` takes a program of at most MAX_PATH characters from a
        // command line. Every word of a longer one would be looked for on disk,
        // with ever longer names: seconds for a value of the greatest length.
        let candidates = std::iter::once(first).chain(
            cmd.match_indices([' ', '\t'])
                .map(|(i, _)| &cmd[..i])
                .chain(std::iter::once(cmd))
                .skip(1)
                .take_while(|candidate| candidate.chars().count() <= MAX_PATH as usize),
        );
        // When no candidate exists, the shortest one that names a program still
        // shows the whole path of a missing file instead of its first word. The
        // first file extension ends the program: a later one is in an argument.
        let mut named = None;
        for candidate in candidates {
            if named.is_none() && file_extension(candidate).is_some() {
                named = Some(candidate);
            }
            if lookup.is_file(Path::new(candidate)) {
                return Some(candidate.to_owned());
            }
            let with_exe = format!("{candidate}.exe");
            if !candidate.to_ascii_lowercase().ends_with(".exe")
                && lookup.is_file(Path::new(&with_exe))
            {
                return Some(with_exe);
            }
        }
        if let Some(found) = find_executable(first, None, search_path, lookup) {
            return Some(found);
        }
        // The words after a bare command cannot be the rest of its path.
        let named = named.filter(|candidate| {
            first.contains(['\\', '/', ':'])
                && names_program(candidate)
                && !holds_argument(candidate)
        });
        return Some(named.unwrap_or(first).to_owned());
    };
    let found = find_executable(first, Some(Path::new("")), search_path, lookup);
    Some(found.unwrap_or_else(|| first.to_owned()))
}

/// The file extension a candidate ends in; the version in `Contoso 2.0` is none.
fn file_extension(candidate: &str) -> Option<&str> {
    Path::new(candidate)
        .extension()?
        .to_str()
        .filter(|ext| ext.starts_with(|c: char| c.is_ascii_alphabetic()))
}

/// Leaves out `.com`, which also ends an address.
fn names_program(candidate: &str) -> bool {
    file_extension(candidate).is_some_and(|ext| {
        ["exe", "bat", "cmd"]
            .iter()
            .any(|known| ext.eq_ignore_ascii_case(known))
    })
}

/// Whether an unquoted candidate reads as a program and its arguments rather
/// than as one path with spaces. The startup list shows the program without
/// its arguments, so a word that is unlikely in a path counts as an argument.
fn holds_argument(candidate: &str) -> bool {
    candidate.contains(|c: char| c == '"' || c.is_control())
        || candidate.split(' ').skip(1).any(|word| {
            // Switches, and `\\server`, `\file` or `..\file`: the folder before
            // them would end in a space or a dot, which no folder does. File names
            // hold none of `:/<>|?*` and rarely the `=` of `name=value` or the `@`
            // of an address.
            word.starts_with(['-', '\\', '.'])
                || word.contains([':', '/', '<', '>', '|', '?', '*', '=', '@'])
        })
}

fn find_executable(
    first: &str,
    directory: Option<&Path>,
    search_path: Option<&std::ffi::OsStr>,
    lookup: &dyn PathLookup,
) -> Option<String> {
    if !first.contains(['\\', '/', ':']) {
        let root = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into());
        let dirs = directory
            .map(Path::to_path_buf)
            .into_iter()
            .chain(std::iter::once(Path::new(&root).join("System32")))
            .chain(
                search_path
                    .into_iter()
                    .flat_map(std::env::split_paths)
                    .filter(|p| !p.as_os_str().is_empty()),
            );
        let with_exe = Path::new(first)
            .extension()
            .is_none()
            .then(|| format!("{first}.exe"));
        for dir in dirs {
            if lookup.expired() {
                break;
            }
            for name in std::iter::once(first).chain(with_exe.as_deref()) {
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
    }
    None
}

/// Target and arguments of a `.lnk` shortcut.
fn resolve_shortcut(path: &str) -> Option<(String, String)> {
    // Fine on any thread: MTA if nobody initialized COM here yet. Dropped last,
    // after the shell link objects above are released.
    let _apartment = Apartment::new();
    unsafe {
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).ok()?;
        let file: IPersistFile = link.cast().ok()?;
        let w = wide(path);
        file.Load(PCWSTR(w.as_ptr()), STGM_READ).ok()?;
        let mut target = vec![0u16; MAX_PATH as usize * 4];
        link.GetPath(&mut target, std::ptr::null_mut(), 0).ok()?;
        let mut args = vec![0u16; 4096];
        let _ = link.GetArguments(&mut args);
        let target = from_wide(&target);
        (!target.is_empty()).then(|| (target, from_wide(&args)))
    }
}

/// `StartupApproved` values are 12 bytes; an odd first byte means disabled.
fn is_enabled(approved: &Key, name: &str) -> bool {
    let w = wide(name);
    let mut data = [0u8; 12];
    let mut len = data.len() as u32;
    let mut kind = REG_VALUE_TYPE::default();
    let r = unsafe {
        RegQueryValueExW(
            approved.0,
            PCWSTR(w.as_ptr()),
            None,
            Some(&mut kind),
            Some(data.as_mut_ptr()),
            Some(&mut len),
        )
    };
    r != ERROR_SUCCESS || len == 0 || data[0] & 1 == 0
}

/// Enables or disables an entry the way Task Manager does, without touching the
/// entry itself.
pub fn set_enabled(id: &str, enabled: bool) -> Result<(), ActionError> {
    let (loc_id, name) = id.split_once('|').ok_or(ActionError::NotFound)?;
    if loc_id == "package" {
        return packaged::set_enabled(name, enabled);
    }
    if scheduled::is_task_location(loc_id) {
        return scheduled::set_enabled(name, enabled);
    }
    if advanced::is_location(loc_id) {
        return Err(ActionError::Refused);
    }
    let loc = LOCATIONS
        .iter()
        .find(|l| l.id == loc_id)
        .ok_or(ActionError::NotFound)?;

    let mut data = [0u8; 12];
    if enabled {
        data[0] = 0x02;
    } else {
        data[0] = 0x03;
        let ft: FILETIME = unsafe { GetSystemTimeAsFileTime() };
        data[4..8].copy_from_slice(&ft.dwLowDateTime.to_le_bytes());
        data[8..12].copy_from_slice(&ft.dwHighDateTime.to_le_bytes());
    }

    let path = wide(&format!(r"{APPROVED}\{}", loc.approved));
    let mut key = HKEY::default();
    let r = unsafe {
        RegCreateKeyExW(
            loc.root,
            PCWSTR(path.as_ptr()),
            None,
            PCWSTR::null(),
            REG_OPTION_NON_VOLATILE,
            KEY_SET_VALUE,
            None,
            &mut key,
            None,
        )
    };
    r.ok().inspect_err(|error| {
        crate::diagnostics::windows_failure("startup RegCreateKeyExW", error)
    })?;
    let key = Key(key);
    let value = wide(name);
    unsafe { RegSetValueExW(key.0, PCWSTR(value.as_ptr()), None, REG_BINARY, Some(&data)) }
        .ok()
        .inspect_err(|error| {
            crate::diagnostics::windows_failure("startup RegSetValueExW", error)
        })?;
    Ok(())
}

/// Deletes an entry: its Run key value, its file in a Startup folder (to the
/// Recycle Bin), or its Task Scheduler registration. Packaged tasks belong to
/// their app and are not deleted.
pub fn delete(id: &str) -> Result<(), ActionError> {
    let (loc_id, name) = id.split_once('|').ok_or(ActionError::NotFound)?;
    if loc_id == "package" {
        return Err(ActionError::Refused);
    }
    if scheduled::is_task_location(loc_id) {
        return scheduled::delete(name);
    }
    if advanced::is_location(loc_id) {
        return Err(ActionError::Refused);
    }
    let loc = LOCATIONS
        .iter()
        .find(|l| l.id == loc_id)
        .ok_or(ActionError::NotFound)?;
    match (loc.key, loc.folder) {
        (Some(key), _) => delete_value(loc.root, key, name)?,
        (None, Some((var, rel))) => {
            let base = std::env::var(var).map_err(|_| ActionError::NotFound)?;
            remove_file(&Path::new(&base).join(rel), name, true)?;
        }
        _ => return Err(ActionError::NotFound),
    }
    forget_switch(loc.root, loc.approved, name);
    Ok(())
}

/// A failed registry call as the action's error: a key or value not there
/// is gone already.
fn registry_error(event: &'static str, result: WIN32_ERROR) -> ActionError {
    if result == ERROR_FILE_NOT_FOUND {
        return ActionError::NotFound;
    }
    let error = windows::core::Error::from(result.to_hresult());
    crate::diagnostics::windows_failure(event, &error);
    error.into()
}

fn delete_value(root: HKEY, path: &str, name: &str) -> Result<(), ActionError> {
    let path = wide(path);
    let mut key = HKEY::default();
    let opened =
        unsafe { RegOpenKeyExW(root, PCWSTR(path.as_ptr()), None, KEY_SET_VALUE, &mut key) };
    if opened != ERROR_SUCCESS {
        return Err(registry_error("startup delete RegOpenKeyExW", opened));
    }
    let key = Key(key);
    let value = wide(name);
    let deleted = unsafe { RegDeleteValueW(key.0, PCWSTR(value.as_ptr())) };
    if deleted != ERROR_SUCCESS {
        return Err(registry_error("startup RegDeleteValueW", deleted));
    }
    Ok(())
}

/// Takes away the switch Windows keeps for an entry deleted, so that one
/// added later under the name starts enabled. Failing to is only logged:
/// the entry itself is gone.
fn forget_switch(root: HKEY, approved: &str, name: &str) {
    let path = wide(&format!(r"{APPROVED}\{approved}"));
    let mut key = HKEY::default();
    if unsafe { RegOpenKeyExW(root, PCWSTR(path.as_ptr()), None, KEY_SET_VALUE, &mut key) }
        != ERROR_SUCCESS
    {
        return;
    }
    let key = Key(key);
    let value = wide(name);
    let result = unsafe { RegDeleteValueW(key.0, PCWSTR(value.as_ptr())) };
    if result != ERROR_SUCCESS && result != ERROR_FILE_NOT_FOUND {
        crate::diagnostics::warn(
            "startup forget switch RegDeleteValueW",
            crate::diagnostics::code(result.0),
        );
    }
}

/// Deletes the file `name` in `folder`, to the Recycle Bin with `recycle`,
/// asking and showing nothing. Only a plain name in the folder itself goes.
fn remove_file(folder: &Path, name: &str, recycle: bool) -> Result<(), ActionError> {
    if matches!(name, "" | "." | "..") || name.contains(['\\', '/', ':', '\0']) {
        return Err(ActionError::Refused);
    }
    let path = folder.join(name);
    if !path.is_file() {
        return Err(ActionError::NotFound);
    }
    // Check the caller's delete access on the directory entry itself before
    // handing it to the Shell. Release the handle before the recycle operation.
    if let Err(error) = std::fs::File::options()
        .access_mode(DELETE.0)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0)
        .open(&path)
    {
        crate::diagnostics::file_failure("startup open for deletion", &path, &error);
        return Err(match error.kind() {
            ErrorKind::PermissionDenied => ActionError::AccessDenied,
            ErrorKind::NotFound => ActionError::NotFound,
            _ => ActionError::Os(error.to_string()),
        });
    }
    // The paths, each ended by a NUL, and the list by another.
    let mut from = wide(&path.to_string_lossy());
    from.push(0);
    let silent = FOF_SILENT | FOF_NOCONFIRMATION | FOF_NOERRORUI | FOF_NOCONFIRMMKDIR;
    let flags = if recycle {
        silent | FOF_ALLOWUNDO
    } else {
        silent
    };
    let mut operation = SHFILEOPSTRUCTW {
        wFunc: FO_DELETE,
        pFrom: PCWSTR(from.as_ptr()),
        fFlags: flags.0 as u16,
        ..Default::default()
    };
    let code = unsafe { SHFileOperationW(&mut operation) };
    if code == 0 && !operation.fAnyOperationsAborted.as_bool() {
        return Ok(());
    }
    crate::diagnostics::warn(
        "startup SHFileOperationW",
        format!(
            "{}; aborted={}; recycle={recycle}",
            crate::diagnostics::code(code as u32),
            operation.fAnyOperationsAborted.as_bool()
        ),
    );
    Err(shell_error(code as u32))
}

/// What `SHFileOperationW` returned, as the action's error: a Win32 code,
/// or for the common causes one of the shell's own (`DE_*`, 0x71 and up).
fn shell_error(code: u32) -> ActionError {
    match code {
        // DE_ACCESSDENIEDSRC
        5 | 0x78 => ActionError::AccessDenied,
        // DE_INVALIDFILES
        2 | 3 | 0x7C => ActionError::NotFound,
        1..0x71 => windows::core::Error::from(WIN32_ERROR(code).to_hresult()).into(),
        _ => ActionError::Os(format!("SHFileOperationW 0x{code:08X}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A name no entry has, and none of another test run.
    fn unique(prefix: &str) -> String {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        format!("{prefix}{}{nanos}", std::process::id())
    }

    /// A key of the test's own, gone with the session if not before.
    struct TestKey(String, Key);

    impl TestKey {
        fn new() -> Self {
            use windows::Win32::System::Registry::{
                KEY_ALL_ACCESS, REG_OPTION_VOLATILE, RegCreateKeyExW,
            };
            let path = format!(r"Software\{}", unique("GoodGoodTest"));
            let mut key = HKEY::default();
            unsafe {
                RegCreateKeyExW(
                    HKEY_CURRENT_USER,
                    PCWSTR(wide(&path).as_ptr()),
                    None,
                    PCWSTR::null(),
                    REG_OPTION_VOLATILE,
                    KEY_ALL_ACCESS,
                    None,
                    &mut key,
                    None,
                )
            }
            .ok()
            .expect("test key");
            Self(path, Key(key))
        }

        fn set(&self, name: &str, value: &str) {
            let value: Vec<u8> = wide(value).into_iter().flat_map(u16::to_le_bytes).collect();
            unsafe {
                RegSetValueExW(
                    self.1.0,
                    PCWSTR(wide(name).as_ptr()),
                    None,
                    REG_SZ,
                    Some(&value),
                )
            }
            .ok()
            .expect("test value");
        }
    }

    impl Drop for TestKey {
        fn drop(&mut self) {
            use windows::Win32::System::Registry::RegDeleteKeyW;
            let _ = unsafe { RegDeleteKeyW(HKEY_CURRENT_USER, PCWSTR(wide(&self.0).as_ptr())) };
        }
    }

    /// A program may write a value of any size: it hides neither itself nor
    /// the entries after it.
    #[test]
    fn an_oversized_run_value_is_listed_with_the_others() {
        let key = TestKey::new();
        let padded = format!("{}{}", " ".repeat(LONGEST_COMMAND + 9), "padded.exe");
        key.set("before", "before.exe");
        key.set("long", &format!("long.exe {}", "a".repeat(40_000)));
        key.set("padded", &padded);
        key.set("huge", &"a".repeat(LARGEST_VALUE / 2 + 1));
        key.set("blank", "  ");
        key.set("after", "after.exe");
        let mut entries =
            registry_entries(HKEY_CURRENT_USER, &key.0, &PathContext::without_deadline());
        drop(key);
        entries.sort();
        let names: Vec<_> = entries.iter().map(|entry| entry.0.as_str()).collect();
        assert_eq!(names, ["after", "before", "huge", "long", "padded"]);
        let commands: Vec<_> = entries.iter().map(|entry| entry.1.as_str()).collect();
        assert_eq!(commands[..3], ["after.exe", "before.exe", ""]);
        assert!(commands[3].starts_with("long.exe a"));
        assert_eq!(commands[3].len(), LONGEST_COMMAND);
        assert_eq!(commands[4], "padded.exe");
        assert_eq!(entries[3].2.as_deref(), Some("long.exe"));
    }

    /// The disk is asked about the names `CreateProcess` can run, however long
    /// the value is.
    #[test]
    fn a_long_unquoted_command_is_not_looked_up_word_by_word() {
        let asked = |command: &str| {
            let mut asked = Vec::new();
            let found = program_of(command, Some("".as_ref()), |path| {
                asked.push(path.as_os_str().len());
                false
            });
            (asked, found)
        };
        let command = format!(r"C:\GoodGoodMissing\a{}", " a".repeat(16_000));
        let (names, found) = asked(&command);
        assert_eq!(found.as_deref(), Some(r"C:\GoodGoodMissing\a"));
        assert!((200..=260).contains(&names.len()), "{} names", names.len());
        assert!(names.iter().all(|len| *len <= 260 + ".exe".len()));
        // A short one is looked up whole, and a long first word still is.
        assert_eq!(asked(r"C:\GoodGoodMissing\a b").0.len(), 4);
        let first = "a".repeat(1000);
        let root = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into());
        let system32 = Path::new(&root).join("System32");
        let expected = [
            first.len(),
            first.len() + ".exe".len(),
            system32.join(&first).as_os_str().len(),
            system32.join(format!("{first}.exe")).as_os_str().len(),
        ];
        assert_eq!(asked(&first).0, expected);
    }

    #[test]
    fn missing_unquoted_paths_with_spaces_keep_the_whole_executable() {
        let dir = std::env::temp_dir().join(unique("goodgood missing "));
        let exe = dir.join("Contoso Tool.exe");
        let exe = exe.to_str().unwrap();
        for command in [
            exe.to_owned(),
            format!("{exe} /arg"),
            format!("{exe}\t/arg"),
        ] {
            assert_eq!(
                exe_from_command_with_path(&command, None).as_deref(),
                Some(exe),
                "{command}"
            );
        }
        let script = dir.join("Contoso Setup.cmd");
        let script = script.to_str().unwrap();
        assert_eq!(
            exe_from_command_with_path(&format!("{script} --quiet"), None).as_deref(),
            Some(script)
        );
        let first = dir.join("app.exe");
        let first = first.to_str().unwrap();
        assert_eq!(
            exe_from_command_with_path(&format!(r"{first} C:\Other Dir\data.exe"), None).as_deref(),
            Some(first)
        );
        let system = std::path::Path::new(
            &std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into()),
        )
        .join(r"System32\cmd.exe");
        assert_eq!(
            exe_from_command_with_path(&format!(r"cmd /c {}", script), None)
                .map(std::path::PathBuf::from),
            Some(system)
        );
        for arguments in [
            r"--x C:\Other Dir\data.exe",
            "--x data.exe",
            r"--x \\srv\share\data.exe",
            r"\\srv\share\data.exe",
            r"C:\Other Dir\data.exe",
            "/arg data.exe",
        ] {
            let command = format!(r"C:\GoodGoodMissingTools\run {arguments}");
            assert_eq!(
                exe_from_command_with_path(&command, None).as_deref(),
                Some(r"C:\GoodGoodMissingTools\run"),
                "{command}"
            );
        }
        let no_extension = format!("{} --flag", dir.join("Contoso").display());
        assert_eq!(
            exe_from_command_with_path(&no_extension, None).as_deref(),
            no_extension.split(' ').next()
        );
        for (command, program) in [
            (
                r"C:\FakeOrphan Dir\missing.exe",
                r"C:\FakeOrphan Dir\missing.exe",
            ),
            (
                r"C:\Program Files (x86)\Contoso Missing\dll\Contoso Notify.exe -s user@contoso.com",
                r"C:\Program Files (x86)\Contoso Missing\dll\Contoso Notify.exe",
            ),
            (
                r"C:\Contoso 2.0 Missing\Tool & Co\agent.BAT key=value",
                r"C:\Contoso 2.0 Missing\Tool & Co\agent.BAT",
            ),
            (
                r"\\?\C:\Contoso Missing\agent.exe helper.exe",
                r"\\?\C:\Contoso Missing\agent.exe",
            ),
        ] {
            assert_eq!(
                exe_from_command_with_path(command, None).as_deref(),
                Some(program),
                "{command}"
            );
        }
    }

    /// The startup list answers with the program and leaves the arguments out.
    #[test]
    fn arguments_of_missing_unquoted_programs_stay_out_of_the_program() {
        for command in [
            "ContosoTool run helper.exe",
            r"ContosoTool.exe user bin\helper.exe",
            r"C:\GoodGoodMissingTools\run https://contoso.com/setup.exe",
            r"C:\GoodGoodMissingTools\run contoso.com/setup.exe",
            r"C:\GoodGoodMissingTools\run admin@contoso.com",
            r"C:\GoodGoodMissingTools\run admin@contoso.com helper.exe",
            r"C:\GoodGoodMissingTools\run admin@contoso helper.exe",
            r"C:\GoodGoodMissingTools\run user:secret helper.exe",
            r"C:\GoodGoodMissingTools\run token=secret helper.exe",
            r"C:\GoodGoodMissingTools\run contoso.com helper.exe",
            r"C:\GoodGoodMissingTools\run data.json helper.exe",
            r"C:\GoodGoodMissingTools\run ..\helper.exe",
            r"C:\GoodGoodMissingTools\run \helper.exe",
            r"C:\GoodGoodMissingTools\run name:\\srv\share\helper.exe",
            r"C:\GoodGoodMissingTools\run secret > helper.exe",
            r#"C:\GoodGoodMissingTools\run name="a helper.exe" b.exe"#,
            "C:\\GoodGoodMissingTools\\run\tsecret helper.exe",
            "C:\\GoodGoodMissingTools\\run secret\thelper.exe",
            r"C:\GoodGoodMissingTools\run.com secret helper.exe",
            r"C:\GoodGoodMissingTools\run.vbs secret helper.exe",
            r"C:\GoodGoodMissingTools\run.exe secret helper.exe",
        ] {
            assert_eq!(
                exe_from_command_with_path(command, None).as_deref(),
                command.split([' ', '\t']).next(),
                "{command}"
            );
        }
    }

    #[test]
    fn command_separators_preserve_quoted_and_unquoted_paths() {
        let dir = std::env::temp_dir().join(unique("goodgood startup "));
        std::fs::create_dir(&dir).unwrap();
        let path = dir.join("Contoso Tool.exe");
        std::fs::write(&path, []).unwrap();
        let exe = path.to_str().unwrap();
        let quoted = exe_from_command_with_path(&format!("\"{exe}\" /arg"), None);
        let spaced = exe_from_command_with_path(&format!("{exe} /arg"), None);
        let tabbed = exe_from_command_with_path(&format!("{exe}\t/arg"), None);
        std::fs::remove_dir_all(dir).unwrap();
        for result in [quoted, spaced, tabbed] {
            assert_eq!(result.as_deref(), Some(exe));
        }
        assert_eq!(
            exe_from_command_with_path("ContosoMissing.exe\t/arg", None).as_deref(),
            Some("ContosoMissing.exe")
        );
    }

    struct FakeLookup {
        remote: bool,
        expired: bool,
        files: std::cell::RefCell<Vec<String>>,
        calls: std::cell::RefCell<Vec<String>>,
    }

    impl FakeLookup {
        fn new(remote: bool, expired: bool) -> Self {
            Self {
                remote,
                expired,
                files: std::cell::RefCell::new(Vec::new()),
                calls: std::cell::RefCell::new(Vec::new()),
            }
        }
    }

    impl PathLookup for FakeLookup {
        fn expired(&self) -> bool {
            self.expired
        }

        fn is_network(&self, path: &Path) -> bool {
            self.remote && path.to_string_lossy().starts_with(r"\\")
        }

        fn file_exists(&self, path: &Path) -> bool {
            let text = path.to_string_lossy().into_owned();
            self.calls.borrow_mut().push(text.clone());
            let text = text.to_lowercase();
            self.files
                .borrow()
                .iter()
                .any(|file| file.to_lowercase() == text)
        }
    }

    #[test]
    fn network_command_paths_skip_file_checks_without_touching_the_network() {
        let lookup = FakeLookup::new(true, false);
        let command = r"\\server\share\Contoso Tool\agent.exe /run";
        assert_eq!(
            exe_from_command_lookup(command, None, &lookup).as_deref(),
            Some(r"\\server\share\Contoso Tool\agent.exe")
        );
        assert!(lookup.calls.borrow().is_empty());
        // A PATH entry on a share is skipped too.
        let search = std::env::join_paths([r"\\server\share\bin"]).unwrap();
        let found = exe_from_command_lookup("ContosoTool /arg", Some(&search), &lookup);
        assert_eq!(found.as_deref(), Some("ContosoTool"));
        assert!(
            lookup
                .calls
                .borrow()
                .iter()
                .all(|path| !path.starts_with(r"\\"))
        );
        // Past the deadline no local existence check runs either.
        let expired = FakeLookup::new(false, true);
        assert_eq!(
            exe_from_command_lookup(r"C:\Tools\app.exe /arg", None, &expired).as_deref(),
            Some(r"C:\Tools\app.exe")
        );
        assert!(expired.calls.borrow().is_empty());
    }

    #[test]
    fn bare_commands_search_path_in_order_with_optional_exe_extension() {
        let dir = std::env::temp_dir().join(unique("goodgood-path-"));
        let first = dir.join("first");
        let second = dir.join("second");
        for folder in [&first, &second] {
            std::fs::create_dir_all(folder).unwrap();
            std::fs::write(folder.join("ContosoTool.exe"), []).unwrap();
        }
        let search = std::env::join_paths([first.clone(), second]).unwrap();
        let found = [
            "ContosoTool",
            "ContosoTool.exe /arg",
            "\"ContosoTool.exe\" /arg",
        ]
        .map(|cmd| exe_from_command_with_path(cmd, Some(&search)));
        let missing = exe_from_command_with_path("ContosoMissing.exe /arg", Some(&search));
        std::fs::remove_dir_all(dir).unwrap();
        for result in found {
            assert_eq!(
                result.as_deref().map(std::path::Path::new),
                Some(first.join("ContosoTool.exe").as_path())
            );
        }
        assert_eq!(missing.as_deref(), Some("ContosoMissing.exe"));
    }

    /// Resolving a shortcut leaves COM on its thread as it was.
    #[test]
    fn resolving_a_shortcut_leaves_no_apartment_behind() {
        use windows::Win32::System::Com::{
            COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize,
        };
        std::thread::spawn(|| {
            assert!(resolve_shortcut(r"C:\GoodGood-test-missing.lnk").is_none());
            let entered = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
            assert!(entered.is_ok(), "{entered:?}");
            if entered.is_ok() {
                unsafe { CoUninitialize() };
            }
        })
        .join()
        .unwrap();
    }

    #[test]
    fn startup_names_prefer_program_metadata_without_losing_shortcut_names() {
        assert_eq!(
            display_name(
                "MicrosoftEdgeAutoLaunch_random",
                false,
                Some("Microsoft Edge"),
                Some(r"C:\Apps\msedge.exe")
            ),
            "Microsoft Edge"
        );
        assert_eq!(
            display_name("internal-id", false, None, Some(r"C:\Apps\Example.exe")),
            "Example.exe"
        );
        assert_eq!(
            display_name(
                "Launch hidden.LNK",
                true,
                Some("Example"),
                Some(r"C:\Apps\Example.exe")
            ),
            "Launch hidden"
        );
        assert_eq!(display_name("Value.lnk", false, None, None), "Value.lnk");
        assert_eq!(
            display_name("Missing app", false, Some(" "), None),
            "Missing app"
        );
    }

    #[test]
    fn a_task_id_is_told_by_the_location_the_actions_route_by() {
        for location in TASK_LOCATIONS {
            let id = format!(r"{location}|\Contoso\Updater");
            assert!(is_task_id(&id), "{id}");
            assert!(scheduled::is_task_location(id.split_once('|').unwrap().0));
        }
        for id in [
            "hkcuRun|Updater",
            "userFolder|Updater.lnk",
            "package|Contoso.Updater_8wekyb3d8bbwe|Updater",
            "Updater|userTask",
            "userTask",
        ] {
            assert!(!is_task_id(id), "{id}");
        }
    }

    #[test]
    fn deleting_a_value_leaves_it_gone_and_ignores_nothing() {
        let key = TestKey::new();
        key.set("before", "before.exe");
        delete_value(HKEY_CURRENT_USER, &key.0, "before").expect("deleted");
        assert!(matches!(
            delete_value(HKEY_CURRENT_USER, &key.0, "before"),
            Err(ActionError::NotFound)
        ));
        assert!(matches!(
            delete("package|Contoso!Start"),
            Err(ActionError::Refused)
        ));
        assert!(matches!(delete("nowhere|name"), Err(ActionError::NotFound)));
        assert!(matches!(delete("no separator"), Err(ActionError::NotFound)));
        // Refused before any COM call: system tasks are neither changed nor deleted.
        assert!(matches!(
            delete(r"userTask|\Microsoft\Windows\Defrag\ScheduledDefrag"),
            Err(ActionError::Refused)
        ));
    }

    #[test]
    fn a_startup_file_goes_and_only_by_its_own_name() {
        let folder = std::env::temp_dir().join(unique("goodgood startup delete "));
        std::fs::create_dir(&folder).unwrap();
        std::fs::write(folder.join("Test app.lnk"), []).unwrap();
        remove_file(&folder, "Test app.lnk", false).expect("deleted");
        assert!(!folder.join("Test app.lnk").exists());
        assert!(matches!(
            remove_file(&folder, "Test app.lnk", false),
            Err(ActionError::NotFound)
        ));
        for bad in ["", ".", "..", r"sub\file.lnk", "a/b.lnk", "x:y"] {
            assert!(matches!(
                remove_file(&folder, bad, false),
                Err(ActionError::Refused)
            ));
        }
        std::fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn advanced_locations_refuse_toggling_and_deleting_before_touching_the_registry() {
        for id in [
            "hkcuRunOnce|Updater",
            "hklmRunOnce32|Updater",
            "hklmWinlogon|Shell",
            "hkcuWinlogon|Userinit",
            "appInit64|AppInit_DLLs",
            "appInit64|LoadAppInit_DLLs",
            "appInit32|AppInit_DLLs",
            "ifeoDebugger|taskmgr.exe",
            "bootExecute|BootExecute",
            "lsaPackages|Notification Packages",
            "shellExecuteHooks|{00000000-0000-0000-0000-000000000001}",
            "shellIconOverlay|Overlay",
            "browserHelpers|{00000000-0000-0000-0000-000000000002}",
        ] {
            assert!(advanced::is_location(id.split_once('|').unwrap().0), "{id}");
            assert!(
                matches!(set_enabled(id, false), Err(ActionError::Refused)),
                "{id}"
            );
            assert!(matches!(delete(id), Err(ActionError::Refused)), "{id}");
        }
    }
}
