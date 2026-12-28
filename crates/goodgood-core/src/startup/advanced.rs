//! Read-only startup locations beyond Run keys and Startup folders:
//! RunOnce, Winlogon, AppInit_DLLs, IFEO Debugger, Session Manager, LSA
//! packages and Explorer shell extensions. Nothing here executes a program or
//! loads a DLL, and values and paths are never written to the diagnostic log.

use std::collections::HashMap;
use std::path::Path;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{ERROR_MORE_DATA, ERROR_NO_MORE_ITEMS, ERROR_SUCCESS};
use windows::Win32::System::Registry::{
    HKEY, HKEY_CLASSES_ROOT, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_READ, REG_EXPAND_SZ,
    REG_MULTI_SZ, REG_SZ, REG_VALUE_TYPE, RegCloseKey, RegEnumKeyExW, RegEnumValueW, RegOpenKeyExW,
    RegQueryValueExW,
};
use windows::core::{PCWSTR, PWSTR};

use super::{
    PathLookup, StartupItem, display_name, exe_from_command_lookup, expand, is_network_path,
    remote_drive,
};
use crate::meta::version_info;
use crate::util::wide;

const MAX_SUBKEYS: usize = 512;
const MAX_VALUES: usize = 512;
const MAX_ITEMS: usize = 1024;
const MAX_VALUE_BYTES: usize = 1 << 20;
const MAX_TEXT_CHARS: usize = 32_767;
const TIME_LIMIT: Duration = Duration::from_secs(2);

const WINLOGON: &str = r"Software\Microsoft\Windows NT\CurrentVersion\Winlogon";
const APPINIT: &str = r"SOFTWARE\Microsoft\Windows NT\CurrentVersion\Windows";
const APPINIT_32: &str = r"SOFTWARE\WOW6432Node\Microsoft\Windows NT\CurrentVersion\Windows";
const IFEO: &str = r"SOFTWARE\Microsoft\Windows NT\CurrentVersion\Image File Execution Options";
const SESSION_MANAGER: &str = r"SYSTEM\CurrentControlSet\Control\Session Manager";
const LSA: &str = r"SYSTEM\CurrentControlSet\Control\Lsa";
const SHELL_EXECUTE_HOOKS: &str =
    r"SOFTWARE\Microsoft\Windows\CurrentVersion\Explorer\ShellExecuteHooks";
const SHELL_ICON_OVERLAY: &str =
    r"SOFTWARE\Microsoft\Windows\CurrentVersion\Explorer\ShellIconOverlayIdentifiers";
const BROWSER_HELPER_OBJECTS: &str =
    r"SOFTWARE\Microsoft\Windows\CurrentVersion\Explorer\Browser Helper Objects";

const ADVANCED_LOCATIONS: &[&str] = &[
    "hkcuRunOnce",
    "hklmRunOnce",
    "hklmRunOnce32",
    "hklmWinlogon",
    "hkcuWinlogon",
    "appInit64",
    "appInit32",
    "ifeoDebugger",
    "bootExecute",
    "lsaPackages",
    "shellExecuteHooks",
    "shellIconOverlay",
    "browserHelpers",
];

pub(super) fn is_location(location: &str) -> bool {
    ADVANCED_LOCATIONS.contains(&location)
}

/// Whether the time limit still leaves room for a check at `now`.
fn before_deadline(deadline: Instant, now: Instant) -> bool {
    now < deadline
}

/// Whether another item may still be gathered at `now`.
fn within_budget(deadline: Instant, now: Instant, used: usize) -> bool {
    before_deadline(deadline, now) && used < MAX_ITEMS
}

/// Reading stops at this many items or when the time limit passes, so a
/// machine with a very large registry branch still shows what was gathered.
struct Budget {
    deadline: Instant,
    used: usize,
    remote_drives: std::cell::RefCell<HashMap<char, bool>>,
}

impl Budget {
    fn new() -> Self {
        Self {
            deadline: Instant::now() + TIME_LIMIT,
            used: 0,
            remote_drives: std::cell::RefCell::new(HashMap::new()),
        }
    }

    fn remaining(&self) -> usize {
        if self.expired() {
            0
        } else {
            MAX_ITEMS.saturating_sub(self.used)
        }
    }

    fn expired(&self) -> bool {
        !before_deadline(self.deadline, Instant::now())
    }

    fn exhausted(&self) -> bool {
        !within_budget(self.deadline, Instant::now(), self.used)
    }

    fn allow(&mut self) -> bool {
        if self.exhausted() {
            false
        } else {
            self.used += 1;
            true
        }
    }

    fn add(&mut self, count: usize) {
        self.used = self.used.saturating_add(count);
    }
}

impl PathLookup for Budget {
    fn expired(&self) -> bool {
        !before_deadline(self.deadline, Instant::now())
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

fn exe_in(command: &str, lookup: &dyn PathLookup) -> Option<String> {
    let search_path = std::env::var_os("PATH");
    exe_from_command_lookup(command, search_path.as_deref(), lookup)
}

struct Key(HKEY);

impl Drop for Key {
    fn drop(&mut self) {
        unsafe {
            let _ = RegCloseKey(self.0);
        }
    }
}

/// Opens a read-only key; an unreadable key is skipped. Only the error code
/// is logged, never a key path or value.
fn open(root: HKEY, path: &str) -> Option<Key> {
    let w = wide(path);
    let mut key = HKEY::default();
    let result = unsafe { RegOpenKeyExW(root, PCWSTR(w.as_ptr()), None, KEY_READ, &mut key) };
    if result != ERROR_SUCCESS {
        if result.0 != 2 {
            crate::diagnostics::warn(
                "startup advanced RegOpenKeyExW",
                crate::diagnostics::code(result.0),
            );
        }
        return None;
    }
    Some(Key(key))
}

fn open_subkey(parent: &Key, name: &str) -> Option<Key> {
    let w = wide(name);
    let mut key = HKEY::default();
    let result = unsafe { RegOpenKeyExW(parent.0, PCWSTR(w.as_ptr()), None, KEY_READ, &mut key) };
    (result == ERROR_SUCCESS).then_some(Key(key))
}

fn subkeys(key: &Key, budget: &Budget) -> Vec<String> {
    let mut names = Vec::new();
    let mut buffer = vec![0u16; 512];
    for index in 0..MAX_SUBKEYS as u32 {
        if names.len() >= MAX_SUBKEYS || budget.exhausted() {
            break;
        }
        let mut len = buffer.len() as u32;
        let result = unsafe {
            RegEnumKeyExW(
                key.0,
                index,
                Some(PWSTR(buffer.as_mut_ptr())),
                &mut len,
                None,
                None,
                None,
                None,
            )
        };
        if result == ERROR_NO_MORE_ITEMS {
            break;
        }
        if result != ERROR_SUCCESS {
            // A name longer than the buffer is not listed; later ones still are.
            if result.0 == 234 {
                continue;
            }
            break;
        }
        names.push(String::from_utf16_lossy(&buffer[..len as usize]));
    }
    names
}

fn query_raw(key: &Key, name: &str) -> Option<(u32, Vec<u8>)> {
    let w = wide(name);
    let mut kind = REG_VALUE_TYPE::default();
    let mut size = 0u32;
    let result = unsafe {
        RegQueryValueExW(
            key.0,
            PCWSTR(w.as_ptr()),
            None,
            Some(&mut kind),
            None,
            Some(&mut size),
        )
    };
    if result != ERROR_SUCCESS {
        return None;
    }
    if size as usize > MAX_VALUE_BYTES {
        return None;
    }
    if size == 0 {
        return Some((kind.0, Vec::new()));
    }
    let mut bytes = vec![0u8; size as usize + 2];
    let mut got = size;
    let result = unsafe {
        RegQueryValueExW(
            key.0,
            PCWSTR(w.as_ptr()),
            None,
            Some(&mut kind),
            Some(bytes.as_mut_ptr()),
            Some(&mut got),
        )
    };
    if result != ERROR_SUCCESS {
        return None;
    }
    bytes.truncate((got as usize).min(size as usize));
    Some((kind.0, bytes))
}

fn units(bytes: &[u8]) -> Vec<u16> {
    bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| u16::from_le_bytes(*pair))
        .collect()
}

fn decode_sz(bytes: &[u8]) -> String {
    let units = units(bytes);
    let end = units
        .iter()
        .position(|&unit| unit == 0)
        .unwrap_or(units.len());
    String::from_utf16_lossy(&units[..end])
}

fn decode_multi(bytes: &[u8]) -> Vec<String> {
    let mut parts = Vec::new();
    let mut current = Vec::new();
    for unit in units(bytes) {
        if unit == 0 {
            if current.is_empty() {
                if parts.is_empty() {
                    continue;
                }
                break;
            }
            parts.push(String::from_utf16_lossy(&current));
            current.clear();
        } else {
            current.push(unit);
        }
    }
    if !current.is_empty() {
        parts.push(String::from_utf16_lossy(&current));
    }
    parts
}

fn limit_text(mut text: String) -> String {
    if let Some((at, _)) = text.char_indices().nth(MAX_TEXT_CHARS) {
        text.truncate(at);
    }
    text
}

fn read_single(key: &Key, name: &str) -> Option<String> {
    let (kind, bytes) = query_raw(key, name)?;
    let text = if kind == REG_SZ.0 || kind == REG_EXPAND_SZ.0 {
        decode_sz(&bytes)
    } else if kind == REG_MULTI_SZ.0 {
        decode_multi(&bytes).join(" ")
    } else {
        return None;
    };
    Some(limit_text(expand(text.trim())))
}

fn read_multi(key: &Key, name: &str) -> Option<Vec<String>> {
    let (kind, bytes) = query_raw(key, name)?;
    let parts = if kind == REG_MULTI_SZ.0 {
        decode_multi(&bytes)
    } else if kind == REG_SZ.0 || kind == REG_EXPAND_SZ.0 {
        vec![decode_sz(&bytes)]
    } else {
        return None;
    };
    Some(
        parts
            .into_iter()
            .map(|part| limit_text(expand(part.trim())))
            .filter(|part| !part.is_empty())
            .collect(),
    )
}

fn read_number(key: &Key, name: &str) -> Option<String> {
    let (kind, bytes) = query_raw(key, name)?;
    if kind == windows::Win32::System::Registry::REG_DWORD.0 && bytes.len() >= 4 {
        let value = u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
        return Some(value.to_string());
    }
    if kind == REG_SZ.0 || kind == REG_EXPAND_SZ.0 {
        let text = decode_sz(&bytes).trim().to_owned();
        if !text.is_empty() && text.parse::<u64>().is_ok() {
            return Some(text);
        }
    }
    None
}

fn enum_string_values(key: &Key, budget: &Budget) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let mut name = vec![0u16; 16384];
    let mut data = vec![0u16; 32 * 1024];
    let mut failures = 0;
    let mut index = 0u32;
    while out.len() < MAX_VALUES && index < (MAX_VALUES as u32) * 2 && !budget.exhausted() {
        let mut name_len = name.len() as u32;
        let mut len = (data.len() * 2) as u32;
        let mut kind = 0u32;
        let mut result = unsafe {
            RegEnumValueW(
                key.0,
                index,
                Some(PWSTR(name.as_mut_ptr())),
                &mut name_len,
                None,
                Some(&mut kind),
                Some(data.as_mut_ptr().cast()),
                Some(&mut len),
            )
        };
        if result == ERROR_MORE_DATA && (len as usize) <= MAX_VALUE_BYTES {
            let units = (len as usize).div_ceil(2).max(data.len());
            data.resize(units, 0);
            len = (data.len() * 2) as u32;
            name_len = name.len() as u32;
            result = unsafe {
                RegEnumValueW(
                    key.0,
                    index,
                    Some(PWSTR(name.as_mut_ptr())),
                    &mut name_len,
                    None,
                    Some(&mut kind),
                    Some(data.as_mut_ptr().cast()),
                    Some(&mut len),
                )
            };
        }
        if result == ERROR_NO_MORE_ITEMS {
            break;
        }
        index += 1;
        if result != ERROR_SUCCESS {
            failures += 1;
            if failures >= 16 {
                break;
            }
            continue;
        }
        if kind != REG_SZ.0 && kind != REG_EXPAND_SZ.0 {
            continue;
        }
        let entry = String::from_utf16_lossy(&name[..name_len as usize]);
        let byte_len = (len as usize).min(data.len() * 2);
        let bytes: Vec<u8> = data[..byte_len.div_ceil(2)]
            .iter()
            .flat_map(|unit| unit.to_le_bytes())
            .collect();
        out.push((entry, decode_sz(&bytes)));
    }
    out
}

fn collect_sources(system_root: &str, budget: &mut Budget, out: &mut Vec<AdvancedEntry>) {
    for (location, root, path, machine) in [
        (
            "hkcuRunOnce",
            HKEY_CURRENT_USER,
            r"Software\Microsoft\Windows\CurrentVersion\RunOnce",
            false,
        ),
        (
            "hklmRunOnce",
            HKEY_LOCAL_MACHINE,
            r"Software\Microsoft\Windows\CurrentVersion\RunOnce",
            true,
        ),
        (
            "hklmRunOnce32",
            HKEY_LOCAL_MACHINE,
            r"Software\WOW6432Node\Microsoft\Windows\CurrentVersion\RunOnce",
            true,
        ),
    ] {
        if budget.exhausted() {
            break;
        }
        read_run_once(out, budget, location, root, path, machine);
    }
    if !budget.exhausted() {
        read_winlogon(
            out,
            budget,
            "hklmWinlogon",
            HKEY_LOCAL_MACHINE,
            true,
            system_root,
        );
    }
    if !budget.exhausted() {
        read_winlogon(
            out,
            budget,
            "hkcuWinlogon",
            HKEY_CURRENT_USER,
            false,
            system_root,
        );
    }
    if !budget.exhausted() {
        read_appinit(out, budget, "appInit64", APPINIT);
    }
    if !budget.exhausted() {
        read_appinit(out, budget, "appInit32", APPINIT_32);
    }
    if !budget.exhausted() {
        read_ifeo(out, budget);
    }
    if !budget.exhausted() {
        read_boot_execute(out, budget);
    }
    if !budget.exhausted() {
        read_lsa(out, budget);
    }
    if !budget.exhausted() {
        read_shell_execute_hooks(out, budget);
    }
    if !budget.exhausted() {
        read_shell_icon_overlays(out, budget);
    }
    if !budget.exhausted() {
        read_browser_helper_objects(out, budget);
    }
}

pub(super) fn list() -> Vec<StartupItem> {
    let system_root = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into());
    let mut budget = Budget::new();
    let mut entries = Vec::new();
    collect_sources(&system_root, &mut budget, &mut entries);
    finish(entries, &budget)
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct AdvancedEntry {
    location: &'static str,
    entry: String,
    name: String,
    command: String,
    /// The primary path shown and used as the display name's fallback.
    path: Option<String>,
    /// Every target when one registry value lists several files, such as
    /// comma-separated `AppInit_DLLs` entries.
    paths: Vec<String>,
    /// `None` where Windows has no default to compare with.
    is_default: Option<bool>,
    machine: bool,
}

fn finish(entries: Vec<AdvancedEntry>, budget: &Budget) -> Vec<StartupItem> {
    finish_with(entries, budget)
}

fn finish_with(entries: Vec<AdvancedEntry>, lookup: &dyn PathLookup) -> Vec<StartupItem> {
    entries
        .into_iter()
        .map(|entry| {
            let mut exists = false;
            let (mut publisher, mut description): (Option<String>, Option<String>) = (None, None);
            let targets: Vec<&str> = if entry.paths.is_empty() {
                entry.path.as_deref().into_iter().collect()
            } else {
                entry.paths.iter().map(String::as_str).collect()
            };
            if !targets.is_empty() {
                let mut all_exist = true;
                let mut metadata_path = None;
                for path in targets {
                    let target = Path::new(path);
                    if !lookup.checkable(target) {
                        // An unchecked target is not reported as missing.
                        continue;
                    }
                    if lookup.file_exists(target) {
                        metadata_path.get_or_insert(path);
                    } else {
                        all_exist = false;
                    }
                }
                exists = all_exist;
                if let Some(path) = metadata_path
                    && !lookup.expired()
                {
                    let info = version_info(path);
                    publisher = info.company;
                    description = info.description;
                }
            }
            let name = if entry.name.is_empty() {
                display_name(
                    &entry.entry,
                    false,
                    description.as_deref(),
                    entry.path.as_deref(),
                )
            } else {
                entry.name.clone()
            };
            StartupItem {
                id: format!("{}|{}", entry.location, entry.entry),
                name,
                entry: entry.entry,
                command: entry.command,
                path: entry.path,
                location: entry.location,
                triggers: Vec::new(),
                extra_actions: 0,
                machine: entry.machine,
                enabled: true,
                blocked: None,
                exists,
                publisher,
                description,
                icon: None,
                advanced: true,
                is_default: entry.is_default,
            }
        })
        .collect()
}

fn read_run_once(
    out: &mut Vec<AdvancedEntry>,
    budget: &mut Budget,
    location: &'static str,
    root: HKEY,
    path: &str,
    machine: bool,
) {
    let Some(key) = open(root, path) else {
        return;
    };
    for (entry, value) in enum_string_values(&key, budget) {
        if budget.exhausted() {
            break;
        }
        let command = limit_text(expand(value.trim()));
        if command.is_empty() {
            continue;
        }
        let path = exe_in(&command, budget);
        if !budget.allow() {
            break;
        }
        out.push(AdvancedEntry {
            location,
            entry,
            name: String::new(),
            command,
            path,
            paths: Vec::new(),
            is_default: None,
            machine,
        });
    }
}

fn read_winlogon(
    out: &mut Vec<AdvancedEntry>,
    budget: &mut Budget,
    location: &'static str,
    root: HKEY,
    machine: bool,
    system_root: &str,
) {
    let Some(key) = open(root, WINLOGON) else {
        return;
    };
    if let Some(value) = read_single(&key, "Shell") {
        if !budget.allow() {
            return;
        }
        let command = value.trim().to_owned();
        let path = (!command.is_empty())
            .then(|| exe_in(&command, budget))
            .flatten();
        out.push(AdvancedEntry {
            location,
            entry: "Shell".into(),
            name: "Shell".into(),
            command: command.clone(),
            path,
            paths: Vec::new(),
            is_default: Some(winlogon_shell_is_default(&command)),
            machine,
        });
    }
    if budget.exhausted() {
        return;
    }
    if let Some(value) = read_single(&key, "Userinit") {
        if !budget.allow() {
            return;
        }
        let command = value.trim().to_owned();
        let path = userinit_path(&command, budget);
        out.push(AdvancedEntry {
            location,
            entry: "Userinit".into(),
            name: "Userinit".into(),
            command: command.clone(),
            path,
            paths: Vec::new(),
            is_default: Some(winlogon_userinit_is_default(&command, system_root)),
            machine,
        });
    }
}

fn userinit_path(command: &str, lookup: &dyn PathLookup) -> Option<String> {
    let first = command.split(',').next()?.trim().trim_matches('"').trim();
    if first.is_empty() {
        None
    } else {
        exe_in(first, lookup).or_else(|| Some(first.to_owned()))
    }
}

fn read_appinit(
    out: &mut Vec<AdvancedEntry>,
    budget: &mut Budget,
    location: &'static str,
    path: &str,
) {
    let Some(key) = open(HKEY_LOCAL_MACHINE, path) else {
        return;
    };
    if let Some(value) = read_single(&key, "AppInit_DLLs") {
        if !budget.allow() {
            return;
        }
        let command = value.trim().to_owned();
        let paths = appinit_dll_paths(&command);
        let path = paths.first().cloned();
        out.push(AdvancedEntry {
            location,
            entry: "AppInit_DLLs".into(),
            name: "AppInit_DLLs".into(),
            command: command.clone(),
            path,
            paths,
            is_default: Some(appinit_dlls_is_default(&command)),
            machine: true,
        });
    }
    if budget.exhausted() {
        return;
    }
    if let Some(value) = read_number(&key, "LoadAppInit_DLLs") {
        if !budget.allow() {
            return;
        }
        let command = value.trim().to_owned();
        out.push(AdvancedEntry {
            location,
            entry: "LoadAppInit_DLLs".into(),
            name: "LoadAppInit_DLLs".into(),
            command: command.clone(),
            path: None,
            paths: Vec::new(),
            is_default: Some(load_appinit_is_default(&command)),
            machine: true,
        });
    }
}

fn read_ifeo(out: &mut Vec<AdvancedEntry>, budget: &mut Budget) {
    let Some(key) = open(HKEY_LOCAL_MACHINE, IFEO) else {
        return;
    };
    for image in subkeys(&key, budget) {
        if budget.exhausted() {
            break;
        }
        let Some(sub) = open_subkey(&key, &image) else {
            continue;
        };
        let Some(value) = read_single(&sub, "Debugger") else {
            continue;
        };
        let command = value.trim().to_owned();
        if !budget.allow() {
            break;
        }
        out.push(ifeo_entry("ifeoDebugger", &image, &command, budget));
    }
}

fn ifeo_entry(
    location: &'static str,
    image: &str,
    command: &str,
    lookup: &dyn PathLookup,
) -> AdvancedEntry {
    let name = if is_goodgood_task_manager(image, command) {
        crate::tr!("startup.goodgoodTaskManager")
    } else {
        image.to_owned()
    };
    let path = (!command.is_empty())
        .then(|| exe_in(command, lookup))
        .flatten();
    AdvancedEntry {
        location,
        entry: image.to_owned(),
        name,
        command: command.to_owned(),
        path,
        paths: Vec::new(),
        is_default: Some(false),
        machine: true,
    }
}

fn read_boot_execute(out: &mut Vec<AdvancedEntry>, budget: &mut Budget) {
    let Some(key) = open(HKEY_LOCAL_MACHINE, SESSION_MANAGER) else {
        return;
    };
    let Some(parts) = read_multi(&key, "BootExecute") else {
        return;
    };
    if !budget.allow() {
        return;
    }
    let command = limit_text(parts.join(" ").trim().to_owned());
    out.push(AdvancedEntry {
        location: "bootExecute",
        entry: "BootExecute".into(),
        name: "BootExecute".into(),
        command,
        // The entries are native programs named without a path.
        path: None,
        paths: Vec::new(),
        is_default: Some(boot_execute_is_default(&parts)),
        machine: true,
    });
}

fn read_lsa(out: &mut Vec<AdvancedEntry>, budget: &mut Budget) {
    let Some(key) = open(HKEY_LOCAL_MACHINE, LSA) else {
        return;
    };
    for name in [
        "Authentication Packages",
        "Notification Packages",
        "Security Packages",
    ] {
        if budget.exhausted() {
            break;
        }
        let Some(parts) = read_multi(&key, name) else {
            continue;
        };
        if !budget.allow() {
            break;
        }
        out.push(AdvancedEntry {
            location: "lsaPackages",
            entry: name.into(),
            name: name.into(),
            command: limit_text(parts.join(" ")),
            path: None,
            paths: Vec::new(),
            is_default: Some(lsa_packages_are_default(name, &parts)),
            machine: true,
        });
    }
}

fn read_shell_execute_hooks(out: &mut Vec<AdvancedEntry>, budget: &mut Budget) {
    let Some(key) = open(HKEY_LOCAL_MACHINE, SHELL_EXECUTE_HOOKS) else {
        return;
    };
    let mut candidates: Vec<RawClsid> = enum_string_values(&key, budget)
        .into_iter()
        .map(|(entry, value)| RawClsid { entry, value })
        .collect();
    for name in subkeys(&key, budget) {
        if candidates.len() >= MAX_SUBKEYS * 2 || budget.exhausted() {
            break;
        }
        let Some(sub) = open_subkey(&key, &name) else {
            continue;
        };
        let value = read_single(&sub, "").unwrap_or_default();
        candidates.push(RawClsid { entry: name, value });
    }
    let mut cache = HashMap::new();
    let mut lookup = |clsid: &str, budget: &mut Budget| lookup_clsid_dll(clsid, &mut cache, budget);
    let entries = build_clsid_entries(
        "shellExecuteHooks",
        &candidates,
        false,
        true,
        &mut lookup,
        budget,
    );
    budget.add(entries.len());
    out.extend(entries);
}

fn read_shell_icon_overlays(out: &mut Vec<AdvancedEntry>, budget: &mut Budget) {
    let Some(key) = open(HKEY_LOCAL_MACHINE, SHELL_ICON_OVERLAY) else {
        return;
    };
    let mut candidates = Vec::new();
    for name in subkeys(&key, budget) {
        if budget.exhausted() {
            break;
        }
        let Some(sub) = open_subkey(&key, &name) else {
            continue;
        };
        let value = read_single(&sub, "").unwrap_or_default();
        candidates.push(RawClsid { entry: name, value });
    }
    let mut cache = HashMap::new();
    let mut lookup = |clsid: &str, budget: &mut Budget| lookup_clsid_dll(clsid, &mut cache, budget);
    let entries = build_clsid_entries(
        "shellIconOverlay",
        &candidates,
        true,
        true,
        &mut lookup,
        budget,
    );
    budget.add(entries.len());
    out.extend(entries);
}

fn read_browser_helper_objects(out: &mut Vec<AdvancedEntry>, budget: &mut Budget) {
    let Some(key) = open(HKEY_LOCAL_MACHINE, BROWSER_HELPER_OBJECTS) else {
        return;
    };
    let candidates: Vec<RawClsid> = subkeys(&key, budget)
        .into_iter()
        .map(|name| RawClsid {
            value: name.clone(),
            entry: name,
        })
        .collect();
    let mut cache = HashMap::new();
    let mut lookup = |clsid: &str, budget: &mut Budget| lookup_clsid_dll(clsid, &mut cache, budget);
    let entries = build_clsid_entries(
        "browserHelpers",
        &candidates,
        false,
        true,
        &mut lookup,
        budget,
    );
    budget.add(entries.len());
    out.extend(entries);
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct RawClsid {
    entry: String,
    value: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ResolvedClsid {
    clsid: String,
    dll: Option<String>,
}

fn parse_clsid(raw: &str) -> Option<String> {
    let trimmed = raw.trim().trim_matches('"').trim();
    let inner = trimmed
        .strip_prefix('{')
        .and_then(|rest| rest.strip_suffix('}'))
        .unwrap_or(trimmed)
        .trim();
    let groups: Vec<&str> = inner.split('-').collect();
    if groups.len() != 5
        || groups.iter().map(|group| group.len()).ne([8, 4, 4, 4, 12])
        || groups
            .iter()
            .any(|group| !group.bytes().all(|byte| byte.is_ascii_hexdigit()))
    {
        return None;
    }
    Some(format!("{{{}}}", inner.to_ascii_uppercase()))
}

fn resolve_clsid(
    candidate: &RawClsid,
    lookup: &mut dyn FnMut(&str, &mut Budget) -> Option<String>,
    budget: &mut Budget,
) -> Option<ResolvedClsid> {
    let clsid = parse_clsid(&candidate.entry).or_else(|| parse_clsid(&candidate.value))?;
    let dll = lookup(&clsid, budget)
        .map(|value| value.trim().trim_matches('"').trim().to_owned())
        .filter(|value| !value.is_empty());
    Some(ResolvedClsid { clsid, dll })
}

fn clsid_display_name(entry: &str, dll: Option<&str>) -> String {
    dll.and_then(|path| Path::new(path).file_name())
        .map(|name| name.to_string_lossy().into_owned())
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| entry.to_owned())
}

fn build_clsid_entries(
    location: &'static str,
    candidates: &[RawClsid],
    overlay_names: bool,
    machine: bool,
    lookup: &mut dyn FnMut(&str, &mut Budget) -> Option<String>,
    budget: &mut Budget,
) -> Vec<AdvancedEntry> {
    let mut out = Vec::new();
    let limit = budget.remaining();
    for candidate in candidates.iter().take(limit) {
        if budget.exhausted() {
            break;
        }
        let Some(resolved) = resolve_clsid(candidate, lookup, budget) else {
            continue;
        };
        let command = resolved
            .dll
            .clone()
            .unwrap_or_else(|| resolved.clsid.clone());
        let name = if overlay_names {
            // Leading spaces only move an overlay up the registration order.
            candidate.entry.trim().to_owned()
        } else {
            clsid_display_name(&candidate.entry, resolved.dll.as_deref())
        };
        out.push(AdvancedEntry {
            location,
            entry: candidate.entry.clone(),
            name,
            command,
            path: resolved.dll,
            paths: Vec::new(),
            is_default: None,
            machine,
        });
    }
    out
}

fn lookup_clsid_dll(
    clsid: &str,
    cache: &mut HashMap<String, Option<String>>,
    budget: &Budget,
) -> Option<String> {
    if let Some(dll) = cache.get(clsid) {
        return dll.clone();
    }
    if budget.expired() {
        return None;
    }
    let dll = read_inproc_server(clsid, budget);
    cache.insert(clsid.to_owned(), dll.clone());
    dll
}

fn read_inproc_server(clsid: &str, budget: &Budget) -> Option<String> {
    if budget.expired() {
        return None;
    }
    let path = format!(r"CLSID\{clsid}\InprocServer32");
    let dll = open(HKEY_CLASSES_ROOT, &path)
        .and_then(|key| read_single(&key, ""))
        .or_else(|| {
            if budget.expired() {
                return None;
            }
            let path = format!(r"SOFTWARE\Classes\WOW6432Node\CLSID\{clsid}\InprocServer32");
            open(HKEY_LOCAL_MACHINE, &path).and_then(|key| read_single(&key, ""))
        })?;
    let dll = dll.trim().trim_matches('"').trim().to_owned();
    (!dll.is_empty()).then_some(dll)
}

fn normalize_compare(value: &str) -> String {
    value.trim().replace('/', "\\").to_lowercase()
}

fn winlogon_shell_is_default(value: &str) -> bool {
    value.trim().eq_ignore_ascii_case("explorer.exe")
}

fn winlogon_userinit_is_default(value: &str, system_root: &str) -> bool {
    let root = system_root.trim_end_matches(['\\', '/']);
    let expected = format!(r"{root}\system32\userinit.exe");
    normalize_compare(value).trim_end_matches(',').trim_end() == normalize_compare(&expected)
}

fn appinit_dlls_is_default(value: &str) -> bool {
    value.trim().is_empty()
}

/// `AppInit_DLLs` is a comma-separated list of DLL paths, each shown and
/// checked separately instead of treating the whole value as one path.
fn appinit_dll_paths(value: &str) -> Vec<String> {
    value
        .split(',')
        .map(|part| part.trim().trim_matches('"').trim())
        .filter(|part| !part.is_empty())
        .map(str::to_owned)
        .collect()
}

fn load_appinit_is_default(value: &str) -> bool {
    let value = value.trim();
    value.parse::<u64>().is_ok_and(|number| number == 0)
}

fn boot_execute_is_default(parts: &[String]) -> bool {
    let text: Vec<String> = parts
        .iter()
        .flat_map(|part| part.split_whitespace())
        .map(str::to_lowercase)
        .collect();
    text == ["autocheck", "autochk", "*"]
}

fn lsa_packages_are_default(name: &str, parts: &[String]) -> bool {
    let actual: Vec<String> = parts
        .iter()
        // Windows itself ships Security Packages as a pair of quotes.
        .map(|part| part.trim().trim_matches('"').to_lowercase())
        .filter(|part| !part.is_empty())
        .collect();
    // Windows Server adds its own rassfm next to scecli.
    if name == "Notification Packages" && actual.len() == 2 {
        return ["rassfm", "scecli"]
            .iter()
            .all(|package| actual.iter().any(|entry| entry == package));
    }
    let expected: &[&str] = match name {
        "Authentication Packages" => &["msv1_0"],
        "Notification Packages" => &["scecli"],
        "Security Packages" => &[],
        _ => return false,
    };
    actual.len() == expected.len()
        && actual
            .iter()
            .zip(expected)
            .all(|(actual, expected)| actual == expected)
}

fn is_goodgood_task_manager(image: &str, command: &str) -> bool {
    if !image.trim().eq_ignore_ascii_case("taskmgr.exe") {
        return false;
    }
    let first = command.trim();
    let program = if let Some(rest) = first.strip_prefix('"') {
        rest.split('"').next().unwrap_or("")
    } else {
        first.split([' ', '\t']).next().unwrap_or("")
    };
    let name = program.rsplit(['\\', '/']).next().unwrap_or(program);
    name.eq_ignore_ascii_case("goodgood-taskmgr-launcher.exe")
}

#[cfg(test)]
mod tests {
    use super::*;

    struct NoFiles;

    impl PathLookup for NoFiles {
        fn expired(&self) -> bool {
            false
        }

        fn is_network(&self, _path: &Path) -> bool {
            false
        }

        fn file_exists(&self, _path: &Path) -> bool {
            false
        }
    }

    #[test]
    fn finish_skips_remote_and_expired_target_checks_with_the_injected_lookup() {
        let entry = |path: &str| AdvancedEntry {
            location: "shellExecuteHooks",
            entry: "test".into(),
            name: "test".into(),
            command: "test".into(),
            path: Some(path.into()),
            paths: Vec::new(),
            is_default: None,
            machine: true,
        };
        struct Probe {
            remote: bool,
            expired: bool,
            calls: std::cell::Cell<usize>,
        }
        impl PathLookup for Probe {
            fn expired(&self) -> bool {
                self.expired
            }
            fn is_network(&self, path: &Path) -> bool {
                self.remote && path.to_string_lossy().starts_with(r"\\")
            }
            fn file_exists(&self, _path: &Path) -> bool {
                self.calls.set(self.calls.get() + 1);
                false
            }
        }
        let remote = Probe {
            remote: true,
            expired: false,
            calls: std::cell::Cell::new(0),
        };
        let items = finish_with(vec![entry(r"\\server\share\missing.exe")], &remote);
        assert!(items[0].exists);
        assert_eq!(remote.calls.get(), 0);
        let expired = Probe {
            remote: false,
            expired: true,
            calls: std::cell::Cell::new(0),
        };
        let items = finish_with(vec![entry(r"C:\Missing\app.exe")], &expired);
        assert!(items[0].exists);
        assert_eq!(expired.calls.get(), 0);
        let local = Probe {
            remote: false,
            expired: false,
            calls: std::cell::Cell::new(0),
        };
        let items = finish_with(vec![entry(r"C:\Missing\app.exe")], &local);
        assert!(!items[0].exists);
        assert_eq!(local.calls.get(), 1);
    }

    #[test]
    fn appinit_dll_lists_are_split_and_checked_per_target() {
        assert_eq!(
            appinit_dll_paths(r#""C:\Fake\one.dll", C:\Fake\two.dll, ,"#),
            [r"C:\Fake\one.dll".to_owned(), r"C:\Fake\two.dll".to_owned()]
        );
        assert!(appinit_dll_paths("  ").is_empty());
        struct Files {
            present: Vec<&'static str>,
            calls: std::cell::Cell<usize>,
        }
        impl PathLookup for Files {
            fn expired(&self) -> bool {
                false
            }
            fn is_network(&self, _path: &Path) -> bool {
                false
            }
            fn file_exists(&self, path: &Path) -> bool {
                self.calls.set(self.calls.get() + 1);
                let path = path.to_string_lossy();
                self.present.iter().any(|name| *name == path)
            }
        }
        let entry = |paths: &[&'static str]| AdvancedEntry {
            location: "appInit64",
            entry: "AppInit_DLLs".into(),
            name: "AppInit_DLLs".into(),
            command: paths.join(","),
            path: paths.first().map(|path| (*path).to_owned()),
            paths: paths.iter().map(|path| (*path).to_owned()).collect(),
            is_default: Some(false),
            machine: true,
        };
        let targets = [r"C:\Fake\one.dll", r"C:\Fake\two.dll"];
        let both = Files {
            present: targets.to_vec(),
            calls: std::cell::Cell::new(0),
        };
        let items = finish_with(vec![entry(&targets)], &both);
        assert!(items[0].exists);
        assert_eq!(items[0].path.as_deref(), Some(targets[0]));
        assert_eq!(items[0].name, "AppInit_DLLs");
        assert_eq!(both.calls.get(), 2);

        let partial = Files {
            present: vec![targets[0]],
            calls: std::cell::Cell::new(0),
        };
        let items = finish_with(vec![entry(&targets)], &partial);
        assert!(!items[0].exists);
        assert_eq!(partial.calls.get(), 2);
    }

    #[test]
    fn clsid_values_are_normalized_and_checked() {
        let expected = "{12345678-90AB-CDEF-1234-567890ABCDEF}";
        for raw in [
            "{12345678-90ab-cdef-1234-567890abcdef}",
            "12345678-90ab-cdef-1234-567890abcdef",
            "  \"{12345678-90AB-CDEF-1234-567890ABCDEF}\"  ",
        ] {
            assert_eq!(parse_clsid(raw).as_deref(), Some(expected), "{raw}");
        }
        for raw in [
            "",
            "explorer.exe",
            "{12345678-90ab-cdef-1234-567890abcde}",
            "{12345678-90ab-cdef-1234-567890abcdeg}",
            "{1234-5678}",
        ] {
            assert_eq!(parse_clsid(raw), None, "{raw}");
        }
    }

    #[test]
    fn clsid_entries_resolve_through_injected_inproc_server_values() {
        let first = "{00000000-0000-0000-0000-000000000001}";
        let second = "{00000000-0000-0000-0000-000000000002}";
        let missing = "{00000000-0000-0000-0000-000000000003}";
        let candidates = vec![
            RawClsid {
                entry: first.to_lowercase(),
                value: String::new(),
            },
            RawClsid {
                entry: "OverlayName".into(),
                value: second.to_owned(),
            },
            RawClsid {
                entry: missing.to_owned(),
                value: String::new(),
            },
            RawClsid {
                entry: "not-a-clsid".into(),
                value: String::new(),
            },
        ];
        let mut asked = Vec::new();
        let mut lookup = |clsid: &str, _budget: &mut Budget| {
            asked.push(clsid.to_owned());
            match clsid {
                c if c == first => Some(r"C:\Fake\hook.dll".into()),
                c if c == second => Some(r"C:\Fake\overlay.dll".into()),
                _ => None,
            }
        };
        let mut budget = Budget::new();
        let entries =
            build_clsid_entries("test", &candidates, false, true, &mut lookup, &mut budget);
        assert_eq!(asked, [first, second, missing]);
        assert_eq!(entries.len(), 3);
        // Shell extensions have no Windows default to differ from.
        assert!(entries.iter().all(|entry| entry.is_default.is_none()));
        assert_eq!(entries[0].command, r"C:\Fake\hook.dll");
        assert_eq!(entries[0].name, "hook.dll");
        assert_eq!(entries[0].path.as_deref(), Some(r"C:\Fake\hook.dll"));
        assert_eq!(entries[1].command, r"C:\Fake\overlay.dll");
        // A CLSID named by the value while the key name is friendly.
        assert_eq!(entries[1].entry, "OverlayName");
        // A dangling CLSID still shows what is registered.
        assert_eq!(entries[2].command, missing);
        assert_eq!(entries[2].name, missing);
        assert_eq!(entries[2].path, None);
        // Overlay identifiers keep their registry names.
        let overlay = vec![RawClsid {
            entry: "OneDrive1".into(),
            value: second.to_owned(),
        }];
        let mut lookup = |clsid: &str, _budget: &mut Budget| {
            (clsid == second).then(|| r"C:\Fake\overlay.dll".into())
        };
        let mut budget = Budget::new();
        let entries = build_clsid_entries("test", &overlay, true, true, &mut lookup, &mut budget);
        assert_eq!(entries[0].name, "OneDrive1");
        assert_eq!(entries[0].command, r"C:\Fake\overlay.dll");
        // The candidate limit bounds the work.
        let many: Vec<RawClsid> = (0..100)
            .map(|_| RawClsid {
                entry: first.into(),
                value: String::new(),
            })
            .collect();
        let mut lookup = |_clsid: &str, _budget: &mut Budget| Some(r"C:\Fake\hook.dll".into());
        let mut budget = Budget::new();
        budget.used = MAX_ITEMS - 8;
        let entries = build_clsid_entries("test", &many, false, true, &mut lookup, &mut budget);
        assert_eq!(entries.len(), 8);
    }

    #[test]
    fn budget_stops_at_the_deadline_or_item_limit() {
        let base = Instant::now();
        let deadline = base + TIME_LIMIT;
        assert!(before_deadline(deadline, base));
        assert!(before_deadline(
            deadline,
            deadline - Duration::from_nanos(1)
        ));
        assert!(!before_deadline(deadline, deadline));
        assert!(!before_deadline(
            deadline,
            deadline + Duration::from_millis(1)
        ));
        assert!(within_budget(deadline, base, 0));
        assert!(within_budget(deadline, base, MAX_ITEMS - 1));
        assert!(!within_budget(deadline, base, MAX_ITEMS));
        assert!(!within_budget(deadline, deadline, 0));
    }

    #[test]
    fn network_paths_are_recognized_without_touching_drives() {
        let remote = |letter: char| letter == 'Z';
        for path in [
            r"\\server\share\app.exe",
            "//server/share/app.exe",
            r"\\?\UNC\server\share\app.exe",
            r"\\?\unc\server\share\app.exe",
            r"z:\tools\app.exe",
            r"Z:relative.exe",
        ] {
            assert!(is_network_path(path, remote), "{path}");
        }
        for path in [
            r"C:\Windows\notepad.exe",
            r"c:/windows/notepad.exe",
            r"\\?\C:\Windows\notepad.exe",
            r"\\.\pipe\app",
            r"relative\app.exe",
            "",
        ] {
            assert!(!is_network_path(path, remote), "{path}");
        }
        assert!(!is_network_path(r"C:\apps\app.exe", |_| false));
    }

    #[test]
    fn unchecked_targets_are_not_reported_as_missing() {
        let entry = |path: &str| AdvancedEntry {
            location: "shellExecuteHooks",
            entry: "test".into(),
            name: "test".into(),
            command: "test".into(),
            path: Some(path.into()),
            paths: Vec::new(),
            is_default: None,
            machine: true,
        };
        // A network path is left unchecked and is not reported as missing.
        let mut budget = Budget::new();
        let items = finish(vec![entry(r"\\server\share\missing.exe")], &mut budget);
        assert!(items[0].exists);
        assert!(items[0].publisher.is_none());
        assert!(items[0].description.is_none());
        // A local path checked before the deadline still reports absence.
        let missing = std::env::temp_dir().join(format!(
            "goodgood-advanced-missing-{}.exe",
            std::process::id()
        ));
        let missing = missing.to_string_lossy().into_owned();
        let mut budget = Budget::new();
        let items = finish(vec![entry(&missing)], &mut budget);
        assert!(!items[0].exists);
        // Once the deadline passes, the file is left unchecked, not missing.
        let mut budget = Budget::new();
        budget.deadline = Instant::now();
        let items = finish(vec![entry(&missing)], &mut budget);
        assert!(items[0].exists);
    }

    #[test]
    fn windows_defaults_are_told_from_changed_values() {
        assert!(winlogon_shell_is_default("explorer.exe"));
        assert!(winlogon_shell_is_default(" EXPLORER.EXE "));
        assert!(!winlogon_shell_is_default(
            "explorer.exe C:\\Other\\shell.exe"
        ));

        let root = r"C:\Windows";
        assert!(winlogon_userinit_is_default(
            r"C:\Windows\system32\userinit.exe,",
            root
        ));
        assert!(winlogon_userinit_is_default(
            r"c:/windows/System32/userinit.exe",
            root
        ));
        assert!(!winlogon_userinit_is_default(
            r"C:\Windows\system32\userinit.exe, C:\Other\init.exe",
            root
        ));

        assert!(appinit_dlls_is_default("  "));
        assert!(!appinit_dlls_is_default(r"C:\Fake\appinit.dll"));
        assert!(load_appinit_is_default("0"));
        assert!(!load_appinit_is_default("1"));

        assert!(boot_execute_is_default(&["autocheck autochk *".into()]));
        assert!(!boot_execute_is_default(&["autocheck autochk.exe".into()]));
        assert!(!boot_execute_is_default(&[]));

        assert!(lsa_packages_are_default(
            "Authentication Packages",
            &["MSV1_0".into()]
        ));
        assert!(!lsa_packages_are_default(
            "Authentication Packages",
            &["msv1_0".into(), "fake".into()]
        ));
        assert!(lsa_packages_are_default(
            "Notification Packages",
            &["scecli".into()]
        ));
        assert!(!lsa_packages_are_default(
            "Notification Packages",
            &["scecli".into(), "fake".into()]
        ));
        assert!(lsa_packages_are_default(
            "Notification Packages",
            &["rassfm".into(), "scecli".into()]
        ));
        assert!(!lsa_packages_are_default(
            "Notification Packages",
            &["scecli".into(), "scecli".into()]
        ));
        assert!(lsa_packages_are_default("Security Packages", &[]));
        assert!(lsa_packages_are_default(
            "Security Packages",
            &["\"\"".into()]
        ));
        assert!(!lsa_packages_are_default(
            "Security Packages",
            &["fake".into()]
        ));
    }

    #[test]
    fn goodgood_task_manager_debugger_is_recognized() {
        assert!(is_goodgood_task_manager(
            "TASKMGR.EXE",
            r#""C:\Program Files\GoodGood\goodgood-taskmgr-launcher.exe" --task-manager"#
        ));
        assert!(is_goodgood_task_manager(
            "taskmgr.exe",
            r"C:\Tools\GOODGOOD-TASKMGR-LAUNCHER.EXE"
        ));
        assert!(!is_goodgood_task_manager(
            "taskmgr.exe",
            r"C:\Tools\other.exe"
        ));
        assert!(!is_goodgood_task_manager(
            "other.exe",
            r"C:\Tools\goodgood-taskmgr-launcher.exe"
        ));
        let lookup = NoFiles;
        let entry = ifeo_entry(
            "ifeoDebugger",
            "taskmgr.exe",
            r#""C:\Fake\goodgood-taskmgr-launcher.exe" --task-manager"#,
            &lookup,
        );
        assert_eq!(entry.name, crate::tr!("startup.goodgoodTaskManager"));
        assert_eq!(entry.entry, "taskmgr.exe");
        let other = ifeo_entry("ifeoDebugger", "other.exe", r"C:\Fake\debug.exe", &lookup);
        assert_eq!(other.name, "other.exe");
    }

    #[test]
    fn text_values_are_decoded_with_limits() {
        let bytes = |text: &str| -> Vec<u8> {
            text.encode_utf16()
                .flat_map(|unit| unit.to_le_bytes())
                .collect()
        };
        assert_eq!(decode_sz(&bytes("C:\\Fake")), "C:\\Fake");
        assert_eq!(
            decode_multi(
                &[
                    bytes("one"),
                    vec![0, 0],
                    bytes("two"),
                    vec![0, 0],
                    vec![0, 0],
                ]
                .concat()
            ),
            ["one", "two"]
        );
        let long = "x".repeat(MAX_TEXT_CHARS + 10);
        assert_eq!(limit_text(long).chars().count(), MAX_TEXT_CHARS);
    }
}
