//! The current user's Explorer context menu entry for finding the processes
//! that use a file or folder. Only Windows 10/11 clients are supported, and
//! everything is written under HKCU so no administrator rights are needed.
use std::path::Path;
use std::sync::OnceLock;

use goodgood_core::tr;
use windows::Win32::Foundation::ERROR_FILE_NOT_FOUND;
use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_READ, KEY_SET_VALUE, REG_OPTION_NON_VOLATILE,
    REG_SZ, RRF_RT_REG_DWORD, RRF_RT_REG_SZ, RegCloseKey, RegCreateKeyExW, RegDeleteKeyW,
    RegDeleteTreeW, RegGetValueW, RegOpenKeyExW, RegQueryInfoKeyW, RegSetValueExW,
};
use windows::core::{PCWSTR, w};

/// The flag the Explorer command passes to GoodGood with the selected path.
pub(crate) const FIND_LOCKERS_ARG: &str = "--find-lockers";
/// The current user's class registrations; tests point this at a scratch key.
const CLASSES: &str = r"Software\Classes";
const SHELL_KEYS: [&str; 2] = [
    r"*\shell\GoodGoodFindLockers",
    r"Directory\shell\GoodGoodFindLockers",
];
const CURRENT_VERSION: PCWSTR = w!(r"SOFTWARE\Microsoft\Windows NT\CurrentVersion");

fn wide(value: &str) -> Vec<u16> {
    value.encode_utf16().chain(Some(0)).collect()
}

/// Quoting for a Windows command line that is parsed by the program itself,
/// never by `cmd.exe`: spaces and quotes stay part of one argument.
fn quote(value: &str) -> String {
    goodgood_app::tasks::quote(value)
}

/// The command Explorer runs for a selected file or folder. `%1` is left for
/// Explorer to replace with the selected path; the quotes keep spaces and
/// non-ASCII characters in that path together.
fn registry_command(exe: &Path) -> String {
    format!(
        "{} {} {}",
        quote(&exe.to_string_lossy()),
        FIND_LOCKERS_ARG,
        quote("%1")
    )
}

/// A complete command line launching GoodGood for `path`. The executable and
/// path are quoted as Windows programs parse them, without a shell.
#[cfg(test)]
fn launch_command_line(exe: &Path, path: &str) -> String {
    format!(
        "{} {} {}",
        quote(&exe.to_string_lossy()),
        FIND_LOCKERS_ARG,
        quote(path)
    )
}

/// The path following `--find-lockers` in the process's arguments. The system
/// has already split and unquoted the arguments, so the value is returned as
/// it arrived; an empty value is ignored.
pub(crate) fn find_lockers_path<S: AsRef<str>>(args: &[S]) -> Option<String> {
    let args: Vec<&str> = args.iter().map(AsRef::as_ref).collect();
    let at = args.iter().position(|arg| *arg == FIND_LOCKERS_ARG)?;
    args.get(at + 1)
        .filter(|path| !path.is_empty())
        .map(|path| (*path).to_owned())
}

/// The operating system facts the client-only check is based on.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct SystemInfo {
    /// `HKLM\...\CurrentVersion\ProductType`: 1 workstation, 2 domain
    /// controller, 3 server.
    pub product_type: Option<u32>,
    /// `InstallationType`, e.g. `Client`, `Server` or `Server Core`.
    pub installation_type: Option<String>,
    /// `ProductName`, which Windows 11 still reports as `Windows 10 ...` and
    /// servers report as `Windows Server ...`; never trusted alone.
    pub product_name: Option<String>,
    /// `CurrentMajorVersionNumber`, 10 on Windows 10 and 11.
    pub major_version: Option<u32>,
    /// `CurrentBuildNumber`, used when the major version value is absent.
    pub build_number: Option<u32>,
}

/// Whether these facts describe a Windows 10 or 11 client. Windows Server
/// (including Server Core and domain controllers) is never supported.
pub(crate) fn client_supported(info: &SystemInfo) -> bool {
    if info.product_type != Some(1) {
        return false;
    }
    if let Some(kind) = info.installation_type.as_deref()
        && kind.to_lowercase().contains("server")
    {
        return false;
    }
    if let Some(name) = info.product_name.as_deref()
        && name.to_lowercase().contains("server")
    {
        return false;
    }
    match (info.major_version, info.build_number) {
        (Some(major), _) => major >= 10,
        (None, Some(build)) => build >= 10_240,
        (None, None) => false,
    }
}

fn read_u32(root: HKEY, key: PCWSTR, name: &str) -> Option<u32> {
    let name = wide(name);
    let mut value = 0u32;
    let mut size = size_of::<u32>() as u32;
    unsafe {
        RegGetValueW(
            root,
            key,
            PCWSTR(name.as_ptr()),
            RRF_RT_REG_DWORD,
            None,
            Some((&raw mut value).cast()),
            Some(&mut size),
        )
    }
    .is_ok()
    .then_some(value)
}

fn read_string(root: HKEY, key: PCWSTR, name: &str) -> Option<String> {
    let name = wide(name);
    let mut size = 0u32;
    let query = |data: Option<*mut core::ffi::c_void>, size: &mut u32| unsafe {
        RegGetValueW(
            root,
            key,
            PCWSTR(name.as_ptr()),
            RRF_RT_REG_SZ,
            None,
            data,
            Some(size),
        )
    };
    (query(None, &mut size).is_ok() && size <= 64 * 1024).then_some(())?;
    let mut buf = vec![0u16; (size as usize).div_ceil(2)];
    query(Some(buf.as_mut_ptr().cast()), &mut size).ok().ok()?;
    let len = (size as usize / 2).saturating_sub(1).min(buf.len());
    Some(String::from_utf16_lossy(&buf[..len]))
}

fn read_system_info() -> SystemInfo {
    let build = read_string(HKEY_LOCAL_MACHINE, CURRENT_VERSION, "CurrentBuildNumber")
        .and_then(|value| value.parse().ok());
    SystemInfo {
        product_type: read_u32(HKEY_LOCAL_MACHINE, CURRENT_VERSION, "ProductType"),
        installation_type: read_string(HKEY_LOCAL_MACHINE, CURRENT_VERSION, "InstallationType"),
        product_name: read_string(HKEY_LOCAL_MACHINE, CURRENT_VERSION, "ProductName"),
        major_version: read_u32(
            HKEY_LOCAL_MACHINE,
            CURRENT_VERSION,
            "CurrentMajorVersionNumber",
        ),
        build_number: build,
    }
}

/// Whether this operating system supports the Explorer menu entry. Read once:
/// the version of Windows does not change while GoodGood runs.
pub(crate) fn supported() -> bool {
    static SUPPORTED: OnceLock<bool> = OnceLock::new();
    *SUPPORTED.get_or_init(|| client_supported(&read_system_info()))
}

fn key_exists(root: HKEY, path: &str) -> bool {
    let path = wide(path);
    let mut key = HKEY::default();
    if unsafe { RegOpenKeyExW(root, PCWSTR(path.as_ptr()), None, KEY_READ, &mut key) }.is_ok() {
        unsafe {
            let _ = RegCloseKey(key);
        }
        true
    } else {
        false
    }
}

fn full_key(base: &str, relative: &str) -> String {
    format!("{base}\\{relative}")
}

type WindowsResult<T> = windows::core::Result<T>;

struct Key(HKEY);

impl Drop for Key {
    fn drop(&mut self) {
        unsafe {
            let _ = RegCloseKey(self.0);
        }
    }
}

fn set_string(key: HKEY, name: &str, value: &str) -> WindowsResult<()> {
    let name = wide(name);
    let data = wide(value);
    unsafe {
        RegSetValueExW(
            key,
            PCWSTR(name.as_ptr()),
            None,
            REG_SZ,
            Some(std::slice::from_raw_parts(
                data.as_ptr().cast::<u8>(),
                data.len() * 2,
            )),
        )
    }
    .ok()
}

/// Writes the two menu keys under `base`, replacing only our own key and its
/// values. Other programs' menu entries are never read or changed.
fn register_under(base: &str, exe: &Path, label: &str) -> WindowsResult<()> {
    let command = registry_command(exe);
    for relative in SHELL_KEYS {
        let path = wide(&full_key(base, relative));
        let mut key = HKEY::default();
        unsafe {
            RegCreateKeyExW(
                HKEY_CURRENT_USER,
                PCWSTR(path.as_ptr()),
                None,
                PCWSTR::null(),
                REG_OPTION_NON_VOLATILE,
                KEY_SET_VALUE,
                None,
                &mut key,
                None,
            )
        }
        .ok()?;
        let key = Key(key);
        set_string(key.0, "", label)?;
        set_string(key.0, "command", &command)?;
    }
    Ok(())
}

/// Removes our two menu keys and then the empty parents created for them.
/// Keys belonging to other programs or with other entries survive.
fn unregister_under(base: &str) -> WindowsResult<()> {
    for relative in SHELL_KEYS {
        delete_tree(&full_key(base, relative))?;
        // Remove parents only while they are empty, never a key that still
        // holds another program's menu item.
        if let Some((parent, _)) = relative.rsplit_once('\\') {
            let parent = full_key(base, parent);
            delete_if_empty(&parent);
            if let Some((top, _)) = relative.split_once('\\') {
                let top = full_key(base, top);
                if top != parent {
                    delete_if_empty(&top);
                }
            }
        }
    }
    Ok(())
}

fn delete_tree(path: &str) -> WindowsResult<()> {
    let path = wide(path);
    let code = unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, PCWSTR(path.as_ptr())) };
    if code.is_ok() || code == ERROR_FILE_NOT_FOUND {
        Ok(())
    } else {
        code.ok()
    }
}

fn delete_if_empty(path: &str) {
    let path = wide(path);
    let mut key = HKEY::default();
    if unsafe {
        RegOpenKeyExW(
            HKEY_CURRENT_USER,
            PCWSTR(path.as_ptr()),
            None,
            KEY_READ,
            &mut key,
        )
    }
    .is_err()
    {
        return;
    }
    let key = Key(key);
    let (mut subkeys, mut values) = (0u32, 0u32);
    let ok = unsafe {
        RegQueryInfoKeyW(
            key.0,
            None,
            None,
            None,
            Some(&mut subkeys),
            None,
            None,
            Some(&mut values),
            None,
            None,
            None,
            None,
        )
    }
    .is_ok();
    if ok && subkeys == 0 && values == 0 {
        let _ = unsafe { RegDeleteKeyW(HKEY_CURRENT_USER, PCWSTR(path.as_ptr())) };
    }
}

/// Whether either of our menu keys exists for the current user.
pub(crate) fn enabled() -> bool {
    if !supported() {
        return false;
    }
    SHELL_KEYS
        .iter()
        .any(|relative| key_exists(HKEY_CURRENT_USER, &full_key(CLASSES, relative)))
}

/// The executable the menu should start: the installed GoodGood when this
/// process is a temporary task manager or administrator copy, otherwise this
/// executable.
pub(crate) fn target_executable(app: &crate::native_runtime::Host) -> Option<std::path::PathBuf> {
    let current = std::env::current_exe().ok()?;
    let temporary = crate::commands::autostart::is_interface_copy(&current)
        || goodgood_service::admin::is_copy(&current, &app.config().identifier);
    if temporary
        && let Some(installed) = crate::commands::autostart::installed(&app.package_info().name)
    {
        return Some(installed);
    }
    Some(current)
}

/// Registers or removes the current user's Explorer menu entry.
pub(crate) fn apply(app: &crate::native_runtime::Host, enabled: bool) -> Result<(), String> {
    if !supported() {
        return if enabled {
            Err(tr!("settings.explorerMenu.unsupported"))
        } else {
            Ok(())
        };
    }
    let result = if enabled {
        let exe =
            target_executable(app).ok_or_else(|| "current executable unavailable".to_owned())?;
        register_under(CLASSES, &exe, &tr!("explorerMenu.label")).inspect_err(|_| {
            let _ = unregister_under(CLASSES);
        })
    } else {
        unregister_under(CLASSES)
    };
    result.map_err(|error| error.message())
}

/// Updates the command of an entry that already exists, without creating one
/// for a user who never enabled it. Leaves the registry alone on server SKUs,
/// in test instances and when a development build starts while the release
/// executable owns the entry.
pub(crate) fn repair_if_registered(app: &crate::native_runtime::Host) {
    if !supported() || !enabled() {
        return;
    }
    let Some(exe) = target_executable(app) else {
        return;
    };
    let installed = crate::commands::autostart::installed(&app.package_info().name);
    let owns_installed = installed.as_deref().is_some_and(|installed| {
        exe.canonicalize().is_ok_and(|current| {
            installed
                .canonicalize()
                .is_ok_and(|installed| current == installed)
        })
    });
    if !owns_installed {
        return;
    }
    let label = tr!("explorerMenu.label");
    if let Err(error) = register_under(CLASSES, &exe, &label) {
        log::warn!(
            "Explorer menu entry repair failed: code={:#x}",
            error.code().0
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::System::Registry::RegQueryValueExW;

    fn client() -> SystemInfo {
        SystemInfo {
            product_type: Some(1),
            installation_type: Some("Client".into()),
            product_name: Some("Windows 10 Pro".into()),
            major_version: Some(10),
            build_number: Some(19045),
        }
    }

    #[test]
    fn only_windows_10_and_11_clients_are_supported() {
        assert!(client_supported(&client()));
        // Windows 11 reports ProductName as "Windows 10 ..." too.
        assert!(client_supported(&SystemInfo {
            product_name: Some("Windows 10 Home".into()),
            build_number: Some(22631),
            ..client()
        }));
        // Windows Server 2016/2019/2022/2025 and Server Core are servers.
        for name in [
            "Windows Server 2016 Standard",
            "Windows Server 2019 Datacenter",
            "Windows Server 2022 Standard",
            "Windows Server 2025 Datacenter",
        ] {
            assert!(!client_supported(&SystemInfo {
                product_type: Some(3),
                installation_type: Some("Server".into()),
                product_name: Some(name.into()),
                ..client()
            }));
            assert!(!client_supported(&SystemInfo {
                product_type: Some(3),
                installation_type: Some("Server Core".into()),
                product_name: Some(name.into()),
                ..client()
            }));
        }
        // A domain controller, and a server install type or name with a
        // misleading ProductType, are still servers.
        assert!(!client_supported(&SystemInfo {
            product_type: Some(2),
            ..client()
        }));
        assert!(!client_supported(&SystemInfo {
            installation_type: Some("Server Core".into()),
            ..client()
        }));
        assert!(!client_supported(&SystemInfo {
            product_name: Some("Windows Server 2022 Datacenter".into()),
            ..client()
        }));
        // Older Windows and missing facts are not Windows 10/11 clients.
        assert!(!client_supported(&SystemInfo {
            major_version: Some(6),
            build_number: Some(9600),
            ..client()
        }));
        assert!(!client_supported(&SystemInfo {
            product_type: None,
            ..client()
        }));
        assert!(!client_supported(&SystemInfo {
            major_version: None,
            build_number: Some(7601),
            ..client()
        }));
        assert!(client_supported(&SystemInfo {
            major_version: None,
            build_number: Some(10240),
            ..client()
        }));
        assert!(!client_supported(&SystemInfo {
            major_version: None,
            build_number: None,
            ..client()
        }));
    }

    #[test]
    fn command_lines_keep_paths_with_spaces_korean_quotes_and_length_together() {
        let exe = Path::new(r"C:\Program Files\GoodGood\goodgood.exe");
        assert_eq!(
            launch_command_line(exe, r"C:\Users\홍길동\문서\내 파일.txt"),
            r#""C:\Program Files\GoodGood\goodgood.exe" --find-lockers "C:\Users\홍길동\문서\내 파일.txt""#
        );
        // A quote in an argument is escaped by the Windows command line rules.
        let quoted = launch_command_line(exe, "a\"b");
        assert_eq!(
            quoted,
            r#""C:\Program Files\GoodGood\goodgood.exe" --find-lockers "a\"b""#
        );
        // A trailing backslash stays in the argument before the closing quote.
        assert_eq!(quote(r"C:\with space\"), "\"C:\\with space\\\\\"");
        // Spaces and non-ASCII executables too.
        let korean_exe = Path::new(r"C:\프로그램\Good Good\goodgood.exe");
        assert_eq!(
            launch_command_line(korean_exe, r"D:\긴 경로\파일 (1).txt"),
            r#""C:\프로그램\Good Good\goodgood.exe" --find-lockers "D:\긴 경로\파일 (1).txt""#
        );
        // Long paths are passed as one quoted argument.
        let long = format!(r"C:\{}\파일.txt", "긴 폴더\\".repeat(80));
        let line = launch_command_line(exe, &long);
        assert!(line.ends_with(&format!(" \"{long}\"")));
        assert!(line.starts_with(r#""C:\Program Files\GoodGood\goodgood.exe" --find-lockers "#));
        // The registry command keeps `%1` for Explorer and never uses cmd.exe.
        let registry = registry_command(exe);
        assert_eq!(
            registry,
            r#""C:\Program Files\GoodGood\goodgood.exe" --find-lockers "%1""#
        );
        assert!(!registry.contains("cmd"));
    }

    #[test]
    fn the_selected_path_is_read_from_the_arguments_unchanged() {
        let exe = r"C:\Program Files\GoodGood\goodgood.exe";
        let long = format!(r"C:\{}", "긴 폴더\\".repeat(100));
        for path in [
            r"C:\Users\홍길동\문서\내 파일.txt",
            r"C:\folder with spaces\file.txt",
            r#"C:\folder\"quoted"\file.txt"#,
            long.as_str(),
        ] {
            let args = [exe.to_owned(), FIND_LOCKERS_ARG.to_owned(), path.to_owned()];
            assert_eq!(find_lockers_path(&args).as_deref(), Some(path));
            // Arguments around the pair do not matter.
            let with_others = [
                exe.to_owned(),
                "--test".to_owned(),
                FIND_LOCKERS_ARG.to_owned(),
                path.to_owned(),
                "--hidden".to_owned(),
            ];
            assert_eq!(find_lockers_path(&with_others).as_deref(), Some(path));
        }
        assert_eq!(find_lockers_path::<String>(&[]), None);
        assert_eq!(
            find_lockers_path(&[exe.to_owned(), FIND_LOCKERS_ARG.to_owned()]),
            None
        );
        assert_eq!(
            find_lockers_path(&[exe.to_owned(), FIND_LOCKERS_ARG.to_owned(), String::new()]),
            None
        );
        assert_eq!(
            find_lockers_path(&[exe.to_owned(), "--hidden".to_owned()]),
            None
        );
    }

    fn read_value(key: HKEY, name: &str) -> Option<String> {
        let name = wide(name);
        let mut kind = Default::default();
        let mut size = 0u32;
        let mut query = |data: Option<*mut u8>, size: &mut u32| unsafe {
            RegQueryValueExW(
                key,
                PCWSTR(name.as_ptr()),
                None,
                Some(&mut kind),
                data,
                Some(size),
            )
        };
        (query(None, &mut size).is_ok() && size <= 64 * 1024).then_some(())?;
        let mut data = vec![0u16; (size as usize).div_ceil(2)];
        query(Some(data.as_mut_ptr().cast()), &mut size).ok().ok()?;
        let len = (size as usize / 2).saturating_sub(1).min(data.len());
        Some(String::from_utf16_lossy(&data[..len]))
    }

    fn open(key: &str) -> HKEY {
        let path = wide(key);
        let mut handle = HKEY::default();
        unsafe {
            RegOpenKeyExW(
                HKEY_CURRENT_USER,
                PCWSTR(path.as_ptr()),
                None,
                KEY_READ,
                &mut handle,
            )
        }
        .ok()
        .unwrap();
        handle
    }

    struct Scratch(String);

    impl Scratch {
        fn new(name: &str) -> Self {
            Self(format!(
                r"Software\GoodGoodExplorerMenuTest-{}-{name}",
                std::process::id()
            ))
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let path = wide(&self.0);
            unsafe {
                let _ = RegDeleteTreeW(HKEY_CURRENT_USER, PCWSTR(path.as_ptr()));
            }
        }
    }

    #[test]
    fn registering_and_removing_touches_only_our_keys() {
        let scratch = Scratch::new("roundtrip");
        let base = scratch.0.clone();
        let exe = Path::new(r"C:\Program Files\GoodGood\goodgood.exe");
        // Another program's entry under the same containers.
        let other = full_key(&base, r"*\shell\OtherApp");
        let other_path = wide(&other);
        let mut key = HKEY::default();
        unsafe {
            RegCreateKeyExW(
                HKEY_CURRENT_USER,
                PCWSTR(other_path.as_ptr()),
                None,
                PCWSTR::null(),
                REG_OPTION_NON_VOLATILE,
                KEY_SET_VALUE,
                None,
                &mut key,
                None,
            )
        }
        .ok()
        .unwrap();
        let other_text = wide("Other");
        let empty = wide("");
        unsafe {
            RegSetValueExW(
                key,
                PCWSTR(empty.as_ptr()),
                None,
                REG_SZ,
                Some(std::slice::from_raw_parts(
                    other_text.as_ptr().cast::<u8>(),
                    other_text.len() * 2,
                )),
            )
        }
        .ok()
        .unwrap();
        unsafe {
            let _ = RegCloseKey(key);
        }

        assert!(!key_exists(
            HKEY_CURRENT_USER,
            &full_key(&base, SHELL_KEYS[0])
        ));
        register_under(&base, exe, "파일을 사용하는 프로세스 찾기").unwrap();
        for relative in SHELL_KEYS {
            let path = full_key(&base, relative);
            assert!(key_exists(HKEY_CURRENT_USER, &path));
            let handle = open(&path);
            assert_eq!(
                read_value(handle, "").as_deref(),
                Some("파일을 사용하는 프로세스 찾기")
            );
            assert_eq!(
                read_value(handle, "command").as_deref(),
                Some(r#""C:\Program Files\GoodGood\goodgood.exe" --find-lockers "%1""#)
            );
            unsafe {
                let _ = RegCloseKey(handle);
            }
        }

        unregister_under(&base).unwrap();
        for relative in SHELL_KEYS {
            assert!(!key_exists(HKEY_CURRENT_USER, &full_key(&base, relative)));
        }
        // The other program's menu item is untouched.
        assert!(key_exists(HKEY_CURRENT_USER, &other));
        let handle = open(&other);
        assert_eq!(read_value(handle, "").as_deref(), Some("Other"));
        unsafe {
            let _ = RegCloseKey(handle);
        }
        // Turning it off again is harmless.
        unregister_under(&base).unwrap();
    }
}
