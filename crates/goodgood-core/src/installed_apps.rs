//! The programs installed on this machine, for naming one in a rule.
//!
//! Three sources that a standard user can read, merged by executable file name
//! (`candidates::merge`): Start menu shortcuts (the names users know),
//! `Uninstall` entries (what Installed apps lists) and `App Paths`
//! registrations (executables Windows can start by name). Entries that name
//! no executable are looked up in their install folder. Running processes are
//! added by the caller, which has them already.
//!
//! This reads and lists; it never starts, changes or opens anything it finds.
//! Nothing it finds is logged: the list stays on the screen it was asked for.
mod candidates;

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde::Serialize;
use windows::Win32::Foundation::{ERROR_SUCCESS, MAX_PATH};
use windows::Win32::Storage::FileSystem::GetDriveTypeW;
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize,
    IPersistFile, STGM_READ,
};
use windows::Win32::System::Environment::ExpandEnvironmentStringsW;
use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_READ, REG_EXPAND_SZ, REG_SZ, REG_VALUE_TYPE,
    RegCloseKey, RegEnumKeyExW, RegOpenKeyExW, RegQueryValueExW,
};
use windows::Win32::UI::Shell::{IShellLinkW, ShellLink};
use windows::core::{Interface, PCWSTR, PWSTR};

pub use candidates::{
    AppCandidate, MAX_APPS, Source, exe_file_name, folder_of, folder_tail, merge,
    running_candidate, search,
};

use crate::meta::version_info;
use crate::util::{from_wide, wide};

const UNINSTALL: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall";
const UNINSTALL_32: &str = r"Software\WOW6432Node\Microsoft\Windows\CurrentVersion\Uninstall";
const APP_PATHS: &str = r"Software\Microsoft\Windows\CurrentVersion\App Paths";
const APP_PATHS_32: &str = r"Software\WOW6432Node\Microsoft\Windows\CurrentVersion\App Paths";
/// Start menu folders, relative to an environment variable.
const START_MENUS: [(&str, &str); 2] = [
    ("ProgramData", r"Microsoft\Windows\Start Menu\Programs"),
    ("APPDATA", r"Microsoft\Windows\Start Menu\Programs"),
];

/// How deep Start menu folders are followed, and how many shortcuts are read.
const START_MENU_DEPTH: usize = 5;
const START_MENU_FILES: usize = 6000;
/// Install folders are searched at their top level only, at most this many.
const INSTALL_FOLDERS: usize = 1500;
/// How many entries get a better name from their file's description.
const DESCRIBED: usize = 250;
/// And in a folder the user chose, where the wait is the user's own.
const FOLDER_DESCRIBED: usize = 100;
/// A folder the user chooses is searched this deep, and this much.
const FOLDER_DEPTH: usize = 3;
const FOLDER_DIRECTORIES: usize = 600;
const FOLDER_FILES: usize = 20_000;
const FOLDER_RESULTS: usize = 200;

/// The installed programs, once per executable.
#[derive(Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InstalledApps {
    pub apps: Vec<AppCandidate>,
    /// Nothing could be read: every source was empty or failed.
    pub failed: bool,
}

/// The programs found in a folder the user chose.
#[derive(Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FolderApps {
    /// The folder's own name, for the heading of the list.
    pub folder: String,
    pub apps: Vec<AppCandidate>,
    /// More were found than listed.
    pub truncated: bool,
}

/// What each step of `list_installed` took, and how many entries each source
/// gave before merging. For the measuring example; the interface ignores it.
#[derive(Debug, Default)]
pub struct Timings {
    pub uninstall: Duration,
    pub app_paths: Duration,
    pub shortcuts: Duration,
    pub install_folders: Duration,
    pub descriptions: Duration,
    /// Entries before merging: Uninstall icons, App Paths, shortcuts, folders.
    pub raw: [usize; 4],
    /// Uninstall entries that named no executable and led to an install folder.
    pub folders_searched: usize,
}

/// Reads every source and merges them. Takes tens to hundreds of milliseconds
/// and touches the disk: not for the interface thread.
pub fn list_installed() -> InstalledApps {
    list_installed_timed().0
}

pub fn list_installed_timed() -> (InstalledApps, Timings) {
    let mut times = Timings::default();
    let mut found = Vec::new();
    let mut install_folders = Vec::new();
    let started = Instant::now();
    uninstall_entries(&mut found, &mut install_folders);
    times.uninstall = started.elapsed();
    times.raw[0] = found.len();
    times.folders_searched = install_folders.len();

    let started = Instant::now();
    app_paths(&mut found);
    times.app_paths = started.elapsed();
    times.raw[1] = found.len() - times.raw[0];

    let started = Instant::now();
    start_menu_shortcuts(&mut found);
    times.shortcuts = started.elapsed();
    times.raw[2] = found.len() - times.raw[0] - times.raw[1];

    let started = Instant::now();
    install_folder_programs(&mut found, install_folders);
    times.install_folders = started.elapsed();
    times.raw[3] = found.len() - times.raw[0] - times.raw[1] - times.raw[2];

    let started = Instant::now();
    let mut apps = merge(found);
    describe_bare_names(&mut apps, DESCRIBED);
    let apps = merge(apps);
    times.descriptions = started.elapsed();
    if apps.is_empty() {
        crate::diagnostics::warn("installed apps", "no source returned a program");
    }
    (
        InstalledApps {
            failed: apps.is_empty(),
            apps,
        },
        times,
    )
}

/// The programs inside a folder and a few levels below it.
pub fn list_in_folder(folder: &Path) -> FolderApps {
    let mut files = Vec::new();
    let mut directories = 0usize;
    let mut seen = 0usize;
    let mut queue = std::collections::VecDeque::from([(folder.to_path_buf(), 0usize)]);
    'walk: while let Some((dir, depth)) = queue.pop_front() {
        directories += 1;
        if directories > FOLDER_DIRECTORIES {
            break;
        }
        let Ok(read) = std::fs::read_dir(&dir) else {
            continue;
        };
        let mut children = Vec::new();
        for entry in read.flatten() {
            seen += 1;
            if seen > FOLDER_FILES {
                break 'walk;
            }
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            if kind.is_dir() {
                if depth < FOLDER_DEPTH {
                    children.push(entry.path());
                }
            } else if kind.is_file() {
                let name = entry.file_name().to_string_lossy().into_owned();
                if exe_file_name(&name).is_some() {
                    files.push((dir.to_string_lossy().into_owned(), name));
                }
            }
        }
        // Shallow programs first: the main executable is rarely deep.
        children.sort();
        queue.extend(children.into_iter().map(|child| (child, depth + 1)));
    }
    let chosen = folder.to_string_lossy().into_owned();
    let mut apps = candidates::folder_candidates(&chosen, files, FOLDER_RESULTS + 1);
    let truncated = apps.len() > FOLDER_RESULTS;
    apps.truncate(FOLDER_RESULTS);
    describe_bare_names(&mut apps, FOLDER_DESCRIBED);
    FolderApps {
        folder: folder
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or(chosen),
        apps: merge(apps),
        truncated,
    }
}

/// The executable file name a file the user picked stands for: the file itself,
/// or what a shortcut to a program points to.
pub fn executable_of_file(path: &Path) -> Option<String> {
    let text = path.to_string_lossy();
    if text.to_lowercase().ends_with(".lnk") {
        let reader = ShortcutReader::new()?;
        return exe_file_name(&reader.read(&text)?.0);
    }
    exe_file_name(&text)
}

// ---- Registry -------------------------------------------------------------

struct Key(HKEY);

impl Drop for Key {
    fn drop(&mut self) {
        unsafe {
            let _ = RegCloseKey(self.0);
        }
    }
}

/// A key to read from, or None when it is missing or closed to this user.
/// A missing key is normal (not every machine has every hive), and which keys
/// exist says nothing a log should keep.
fn open(root: HKEY, path: &str) -> Option<Key> {
    let w = wide(path);
    let mut key = HKEY::default();
    let result = unsafe { RegOpenKeyExW(root, PCWSTR(w.as_ptr()), None, KEY_READ, &mut key) };
    (result == ERROR_SUCCESS).then_some(Key(key))
}

fn subkeys(key: &Key) -> Vec<String> {
    let mut names = Vec::new();
    let mut buffer = vec![0u16; 512];
    for index in 0..100_000u32 {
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
        if result != ERROR_SUCCESS {
            // ERROR_NO_MORE_ITEMS ends the list; a name too long for the
            // buffer is not one of ours, and the entries after it still are.
            if result.0 == 234 {
                continue;
            }
            break;
        }
        names.push(String::from_utf16_lossy(&buffer[..len as usize]));
    }
    names
}

/// A string value (`""` is the key's default), with variables expanded.
fn string_value(key: &Key, name: &str) -> Option<String> {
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
    if result != ERROR_SUCCESS
        || (kind != REG_SZ && kind != REG_EXPAND_SZ)
        || size == 0
        || size > 64 * 1024
    {
        return None;
    }
    // A u16 buffer: the text is UTF-16 and must be aligned as such.
    let mut buffer = vec![0u16; (size as usize).div_ceil(2) + 1];
    let result = unsafe {
        RegQueryValueExW(
            key.0,
            PCWSTR(w.as_ptr()),
            None,
            Some(&mut kind),
            Some(buffer.as_mut_ptr().cast::<u8>()),
            Some(&mut size),
        )
    };
    if result != ERROR_SUCCESS {
        return None;
    }
    let text = from_wide(&buffer[..(size as usize / 2).min(buffer.len())]);
    let text = text.trim();
    if text.is_empty() {
        return None;
    }
    Some(if kind == REG_EXPAND_SZ {
        expand(text)
    } else {
        text.to_owned()
    })
}

fn dword_value(key: &Key, name: &str) -> Option<u32> {
    let w = wide(name);
    let mut kind = REG_VALUE_TYPE::default();
    let mut data = 0u32;
    let mut size = size_of::<u32>() as u32;
    let result = unsafe {
        RegQueryValueExW(
            key.0,
            PCWSTR(w.as_ptr()),
            None,
            Some(&mut kind),
            Some((&mut data as *mut u32).cast::<u8>()),
            Some(&mut size),
        )
    };
    (result == ERROR_SUCCESS && kind.0 == 4 && size == 4).then_some(data)
}

fn expand(text: &str) -> String {
    if !text.contains('%') {
        return text.to_owned();
    }
    let w = wide(text);
    let mut buffer = vec![0u16; 4096];
    let n = unsafe { ExpandEnvironmentStringsW(PCWSTR(w.as_ptr()), Some(&mut buffer)) };
    if n == 0 || n as usize > buffer.len() {
        text.to_owned()
    } else {
        from_wide(&buffer)
    }
}

// ---- Sources --------------------------------------------------------------

/// Uninstall entries: programs whose icon is their executable go straight into
/// `found`; the others leave their install folder for a look inside.
fn uninstall_entries(found: &mut Vec<AppCandidate>, folders: &mut Vec<(String, String)>) {
    for (root, path) in [
        (HKEY_LOCAL_MACHINE, UNINSTALL),
        (HKEY_LOCAL_MACHINE, UNINSTALL_32),
        (HKEY_CURRENT_USER, UNINSTALL),
    ] {
        let Some(parent) = open(root, path) else {
            continue;
        };
        for name in subkeys(&parent) {
            let Some(entry) = open(root, &format!(r"{path}\{name}")) else {
                continue;
            };
            let Some(display_name) = string_value(&entry, "DisplayName") else {
                continue;
            };
            let plan = candidates::uninstall_plan(&candidates::UninstallEntry {
                display_name,
                install_location: string_value(&entry, "InstallLocation"),
                display_icon: string_value(&entry, "DisplayIcon"),
                system_component: dword_value(&entry, "SystemComponent") == Some(1),
                has_parent: string_value(&entry, "ParentKeyName").is_some(),
            });
            let Some(plan) = plan else {
                continue;
            };
            match (plan.exe, plan.folder) {
                (Some(app), _) => found.push(app),
                (None, Some(folder)) => folders.push((plan.display_name, folder)),
                (None, None) => {}
            }
        }
    }
}

fn app_paths(found: &mut Vec<AppCandidate>) {
    for (root, path) in [
        (HKEY_LOCAL_MACHINE, APP_PATHS),
        (HKEY_LOCAL_MACHINE, APP_PATHS_32),
        (HKEY_CURRENT_USER, APP_PATHS),
    ] {
        let Some(parent) = open(root, path) else {
            continue;
        };
        for name in subkeys(&parent) {
            let default =
                open(root, &format!(r"{path}\{name}")).and_then(|entry| string_value(&entry, ""));
            found.extend(candidates::app_paths_candidate(&name, default.as_deref()));
        }
    }
}

/// Leaves the COM apartment this call entered once the shell link is released.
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

/// One shell link object, loaded with one shortcut after another.
struct ShortcutReader {
    link: IShellLinkW,
    file: IPersistFile,
    /// Declared last so both interfaces are released before COM goes.
    _apartment: Apartment,
}

impl ShortcutReader {
    fn new() -> Option<Self> {
        unsafe {
            // Fine on any thread: multithreaded if nobody initialized COM here.
            let apartment = Apartment::new();
            let link: IShellLinkW =
                CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).ok()?;
            let file: IPersistFile = link.cast().ok()?;
            Some(Self {
                link,
                file,
                _apartment: apartment,
            })
        }
    }

    /// What the shortcut points to and the arguments it passes, without
    /// resolving it: the target is not touched, so a missing or remote one
    /// costs nothing.
    fn read(&self, path: &str) -> Option<(String, String)> {
        unsafe {
            let w = wide(path);
            self.file.Load(PCWSTR(w.as_ptr()), STGM_READ).ok()?;
            let mut target = vec![0u16; MAX_PATH as usize * 4];
            self.link
                .GetPath(&mut target, std::ptr::null_mut(), 0)
                .ok()?;
            let mut arguments = vec![0u16; 2048];
            let _ = self.link.GetArguments(&mut arguments);
            let target = from_wide(&target);
            (!target.is_empty()).then(|| (target, from_wide(&arguments)))
        }
    }
}

fn start_menu_shortcuts(found: &mut Vec<AppCandidate>) {
    let Some(reader) = ShortcutReader::new() else {
        return;
    };
    let mut files = Vec::new();
    for (variable, relative) in START_MENUS {
        if let Some(base) = std::env::var_os(variable) {
            collect_shortcuts(&PathBuf::from(base).join(relative), 0, &mut files);
        }
    }
    for path in files {
        let Some(name) = path.file_stem().map(|s| s.to_string_lossy().into_owned()) else {
            continue;
        };
        let Some((target, arguments)) = reader.read(&path.to_string_lossy()) else {
            continue;
        };
        found.extend(candidates::shortcut_candidate(&name, &target, &arguments));
    }
}

fn collect_shortcuts(dir: &Path, depth: usize, files: &mut Vec<PathBuf>) {
    let Ok(read) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in read.flatten() {
        if files.len() >= START_MENU_FILES {
            return;
        }
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        let path = entry.path();
        if kind.is_dir() {
            if depth < START_MENU_DEPTH {
                collect_shortcuts(&path, depth + 1, files);
            }
        } else if kind.is_file()
            && path
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("lnk"))
        {
            files.push(path);
        }
    }
}

/// Install folders of entries that named no executable: the programs at their
/// top level. Network paths are left alone: a share that does not answer would
/// hold the whole list.
fn install_folder_programs(found: &mut Vec<AppCandidate>, folders: Vec<(String, String)>) {
    for (display_name, folder) in folders.into_iter().take(INSTALL_FOLDERS) {
        if !on_local_drive(&folder) {
            continue;
        }
        let Ok(read) = std::fs::read_dir(&folder) else {
            continue;
        };
        let files: Vec<String> = read
            .flatten()
            .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_file()))
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .collect();
        found.extend(candidates::install_folder_candidates(
            &display_name,
            &folder,
            &files,
        ));
    }
}

/// Whether a path is on a fixed or removable local drive. A share or a mapped
/// network drive that does not answer would hold the whole list, so those are
/// not read at all.
fn on_local_drive(path: &str) -> bool {
    let mut chars = path.chars();
    let (Some(letter), Some(':')) = (chars.next(), chars.next()) else {
        return false;
    };
    if !letter.is_ascii_alphabetic() {
        return false;
    }
    let root = wide(&format!("{letter}:\\"));
    // DRIVE_REMOVABLE, DRIVE_FIXED and DRIVE_RAMDISK.
    matches!(unsafe { GetDriveTypeW(PCWSTR(root.as_ptr())) }, 2 | 3 | 6)
}

/// A program known only by its file name is better named by its file's
/// description (`mspaint` becomes the description its file carries).
fn describe_bare_names(apps: &mut [AppCandidate], limit: usize) {
    let mut reads = 0;
    for app in apps.iter_mut() {
        if reads >= limit {
            break;
        }
        if !app.is_bare() {
            continue;
        }
        let Some(folder) = app.folder.as_deref().filter(|f| on_local_drive(f)) else {
            continue;
        };
        reads += 1;
        let path = Path::new(folder).join(&app.exe);
        if let Some(description) = version_info(&path.to_string_lossy())
            .description
            .map(|d| candidates::clean_name(&d))
            .filter(|d| !d.is_empty())
        {
            app.name = description;
        }
    }
}

#[cfg(test)]
mod com_tests {
    use super::*;

    /// Reading shortcuts leaves COM on its thread as it was.
    #[test]
    fn shortcut_reading_leaves_no_apartment_behind() {
        use windows::Win32::System::Com::{
            COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize,
        };
        std::thread::spawn(|| {
            let reader = ShortcutReader::new();
            drop(reader);
            let entered = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
            assert!(entered.is_ok(), "{entered:?}");
            if entered.is_ok() {
                unsafe { CoUninitialize() };
            }
        })
        .join()
        .unwrap();
    }
}
