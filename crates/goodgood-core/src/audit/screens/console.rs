//! One Windows program: started in a job of its own, moved to a place through
//! UI Automation, photographed with `PrintWindow` and ended again. Only the
//! windows of the processes started here are looked at or touched.

use std::ffi::{OsString, c_void};
use std::mem::size_of;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::io::AsRawHandle;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::sleep;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{
    CloseHandle, FreeLibrary, GENERIC_READ, GENERIC_WRITE, HANDLE, HLOCAL, HMODULE, HWND, LPARAM,
    LocalFree, RECT, WPARAM,
};
use windows::Win32::Graphics::Dwm::{DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute};
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CreateCompatibleDC, CreateDIBSection, DIB_RGB_COLORS,
    DeleteDC, DeleteObject, GdiFlush, HBITMAP, HDC, RDW_ALLCHILDREN, RDW_FRAME, RDW_INVALIDATE,
    RDW_UPDATENOW, RedrawWindow, SelectObject,
};
use windows::Win32::Security::Authorization::ConvertStringSidToSidW;
use windows::Win32::Security::{
    LookupAccountSidW, LookupPrivilegeDisplayNameW, PSID, SID_NAME_USE,
};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, FILE_ATTRIBUTE_NORMAL, FILE_SHARE_MODE, FILE_SHARE_READ, FILE_SHARE_WRITE,
    GetDriveTypeW, GetLogicalDrives, OPEN_EXISTING, QueryDosDeviceW,
};
use windows::Win32::Storage::Xps::{PRINT_WINDOW_FLAGS, PrintWindow};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree,
    CoUninitialize,
};
use windows::Win32::System::Console::{
    ATTACH_PARENT_PROCESS, AttachConsole, CONSOLE_MODE, CONSOLE_SCREEN_BUFFER_INFO, COORD,
    FreeConsole, GetConsoleMode, GetConsoleScreenBufferInfo, GetConsoleWindow, GetStdHandle,
    ReadConsoleOutputCharacterW, STD_ERROR_HANDLE, STD_INPUT_HANDLE, STD_OUTPUT_HANDLE,
    SetStdHandle,
};
use windows::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    JOBOBJECT_BASIC_PROCESS_ID_LIST, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
    JobObjectBasicProcessIdList, JobObjectExtendedLimitInformation, QueryInformationJobObject,
    SetInformationJobObject, TerminateJobObject,
};
use windows::Win32::System::LibraryLoader::{
    LOAD_LIBRARY_AS_DATAFILE, LOAD_LIBRARY_AS_IMAGE_RESOURCE, LoadLibraryExW,
};
use windows::Win32::System::Services::{
    CloseServiceHandle, GetServiceDisplayNameW, OpenSCManagerW, SC_MANAGER_CONNECT,
};
use windows::Win32::System::StationsAndDesktops::{
    GetProcessWindowStation, GetUserObjectInformationW, UOI_FLAGS, USEROBJECTFLAGS,
};
use windows::Win32::System::SystemInformation::GetSystemDirectoryW;
use windows::Win32::System::Threading::{
    CREATE_NEW_CONSOLE, CREATE_UNICODE_ENVIRONMENT, CreateProcessW, PROCESS_INFORMATION,
    STARTUPINFOW, TerminateProcess, WaitForSingleObject,
};
use windows::Win32::System::Variant::VARIANT;
use windows::Win32::UI::Accessibility::{
    CUIAutomation, IUIAutomation, IUIAutomationElement, IUIAutomationExpandCollapsePattern,
    IUIAutomationScrollItemPattern, IUIAutomationScrollPattern, IUIAutomationSelectionItemPattern,
    TreeScope, TreeScope_Children, TreeScope_Descendants, UIA_CONTROLTYPE_ID,
    UIA_ControlTypePropertyId, UIA_ExpandCollapsePatternId, UIA_ListItemControlTypeId,
    UIA_NamePropertyId, UIA_PATTERN_ID, UIA_ScrollItemPatternId, UIA_ScrollPatternId,
    UIA_SelectionItemPatternId, UIA_TreeItemControlTypeId,
};
use windows::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, GetDpiForWindow, GetWindowDpiAwarenessContext,
    SetThreadDpiAwarenessContext,
};
use windows::Win32::UI::Input::KeyboardAndMouse::VK_RETURN;
use windows::Win32::UI::Shell::{FOLDERID_ProgramFiles, KF_FLAG_DEFAULT, SHGetKnownFolderPath};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumChildWindows, EnumWindows, GetClassNameW, GetWindowRect, GetWindowThreadProcessId,
    IsWindowVisible, LoadStringW, PostMessageW, SMTO_ABORTIFHUNG, SWP_NOACTIVATE, SWP_NOMOVE,
    SWP_NOZORDER, SendMessageTimeoutW, SetWindowPos, WM_CLOSE, WM_KEYDOWN, WM_KEYUP,
};
use windows::core::{BOOL, Interface, PCWSTR, PWSTR};

use super::super::evidence::encode;
use crate::util::wide;

use super::{
    CONSOLE, DIALOG, Expect, MAX_PER_ITEM, Miss, NOT_DEFINED, OPEN_SHARES, Picture,
    RENAME_ADMINISTRATOR, RENAME_GUEST, Row, SHELL_FOLDER, Session, Shell, Sign, TERMINAL, View,
};

const TERMINAL_HOST: &str = "CASCADIA_HOSTING_WINDOW_CLASS";
const OPENS_WITHIN: Duration = Duration::from_secs(20);
const SETTLES_WITHIN: Duration = Duration::from_secs(8);
/// For one item. Drawing waits for the program, which may have hung.
const ENDS_WITHIN: Duration = Duration::from_secs(90);
const STEP: Duration = Duration::from_millis(200);
const DRAW_TRIES: u32 = 5;
/// Consoles draw their panes one after another.
const DRAWN: Duration = Duration::from_millis(900);
/// Size of a console at 100 %, wide enough for two long columns.
const SIZE: (i32, i32) = (1180, 760);
/// Pages of a long list shown at most; each page moves down by about a page.
const MAX_PAGES: usize = 20;

/// Asks the window to draw itself again: complete, but lists draw their text
/// twice.
const REDRAWN: PRINT_WINDOW_FLAGS = PRINT_WINDOW_FLAGS(0);
/// `PW_RENDERFULLCONTENT`: what the window last drew.
const LAST_DRAWN: PRINT_WINDOW_FLAGS = PRINT_WINDOW_FLAGS(2);
const LVM_SETCOLUMNWIDTH: u32 = 0x101e;
const LVSCW_AUTOSIZE: isize = -1;
const LVM_GETITEMCOUNT: u32 = 0x1004;
const LVM_GETCOLUMNWIDTH: u32 = 0x101d;
const LVM_GETCOUNTPERPAGE: u32 = 0x1028;
const TCM_GETITEMCOUNT: u32 = 0x1304;
const TCM_GETCURSEL: u32 = 0x130b;
const TCM_SETCURFOCUS: u32 = 0x1330;
const WSF_VISIBLE: u32 = 1;

/// An answer from a window of another process, which may hang.
fn ask(window: HWND, message: u32, first: usize, second: isize) -> Option<usize> {
    let mut answer = 0usize;
    let sent = unsafe {
        SendMessageTimeoutW(
            window,
            message,
            WPARAM(first),
            LPARAM(second),
            SMTO_ABORTIFHUNG,
            3000,
            Some(&mut answer),
        )
    };
    (sent.0 != 0).then_some(answer)
}

fn class_of(window: HWND) -> String {
    let mut name = [0u16; 64];
    let length = unsafe { GetClassNameW(window, &mut name) };
    String::from_utf16_lossy(&name[..length.max(0) as usize])
}

/// Runs `act` with the scale the window itself knows of.
fn as_window<T>(window: HWND, act: impl FnOnce() -> T) -> T {
    unsafe {
        let ours = SetThreadDpiAwarenessContext(GetWindowDpiAwarenessContext(window));
        let done = act();
        if !ours.is_invalid() {
            SetThreadDpiAwarenessContext(ours);
        }
        done
    }
}

fn bounds(window: HWND) -> Option<RECT> {
    let mut area = RECT::default();
    unsafe { GetWindowRect(window, &mut area) }.ok()?;
    Some(area)
}

fn top_level_windows() -> Vec<HWND> {
    unsafe extern "system" fn note(window: HWND, list: LPARAM) -> BOOL {
        let list = unsafe { &mut *(list.0 as *mut Vec<HWND>) };
        list.push(window);
        true.into()
    }
    let mut all: Vec<HWND> = Vec::new();
    let _ = unsafe { EnumWindows(Some(note), LPARAM(&raw mut all as isize)) };
    all
}

fn window_id(window: HWND) -> isize {
    window.0 as isize
}

// ---- names -------------------------------------------------------------------

fn system_file(name: &str) -> PathBuf {
    let mut buffer = [0u16; 260];
    let length = unsafe { GetSystemDirectoryW(Some(&mut buffer)) } as usize;
    let folder = String::from_utf16_lossy(&buffer[..length.min(buffer.len())]);
    Path::new(&folder).join(name)
}

/// Fixed volumes with a drive letter, as PC-07 reads them: a SUBST letter
/// points at a folder and is left out.
fn fixed_drives() -> Vec<char> {
    const DRIVE_FIXED: u32 = 3;
    const SUBST: &str = r"\??\";
    let mask = unsafe { GetLogicalDrives() };
    ('A'..='Z')
        .enumerate()
        .filter(|(index, _)| mask & (1 << index) != 0)
        .filter_map(|(_, letter)| {
            let root = wide(&format!("{letter}:\\"));
            if unsafe { GetDriveTypeW(PCWSTR(root.as_ptr())) } != DRIVE_FIXED {
                return None;
            }
            let device = wide(&format!("{letter}:"));
            let mut target = [0u16; 1024];
            let length =
                unsafe { QueryDosDeviceW(PCWSTR(device.as_ptr()), Some(&mut target)) } as usize;
            let target = String::from_utf16_lossy(&target[..length.min(target.len())]);
            (!target.starts_with(SUBST)).then_some(letter)
        })
        .collect()
}

/// `FAT` covers `FAT32` and `exFAT` as substrings; one line per drive remains.
const FINDSTR_NAMES: &str = "NTFS ReFS FAT UDF";

fn powershell_command(script: &str) -> String {
    let powershell = system_file(r"WindowsPowerShell\v1.0\powershell.exe");
    let encoded = encode_utf16_base64(script);
    format!(
        "@\"{}\" -NoProfile -NonInteractive -EncodedCommand {encoded}",
        powershell.display()
    )
}

/// The command `cmd.exe /d /k` prints, or None for no drive to show.
fn shell_command(shell: Shell, drives: &[char]) -> Option<String> {
    match shell {
        Shell::Volumes => {
            if drives.is_empty() {
                return None;
            }
            let fsutil = system_file("fsutil.exe");
            let findstr = system_file("findstr.exe");
            let parts: Vec<String> = drives
                .iter()
                .map(|letter| {
                    format!(
                        "echo [{letter}:] & \"{}\" fsinfo volumeinfo {letter}: | \"{}\" /i \"{FINDSTR_NAMES}\"",
                        fsutil.display(),
                        findstr.display()
                    )
                })
                .collect();
            Some(parts.join(" & "))
        }
        Shell::Updates => Some(powershell_command(
            "$ProgressPreference='SilentlyContinue'; Get-HotFix | Where-Object { $_.InstalledOn } | Sort-Object { \"$($_.InstalledOn)\" } -Descending | Select-Object -First 12 -Property HotFixID, Description, InstalledOn | Format-Table -AutoSize",
        )),
        Shell::Antivirus => Some(powershell_command(
            r#"$ProgressPreference='SilentlyContinue'; $products=@(); try { $products=@(Get-CimInstance -Namespace root/SecurityCenter2 -ClassName AntiVirusProduct -ErrorAction Stop) } catch { $products=@() }; foreach ($p in $products) { 'Product: ' + $p.displayName + '  State: 0x' + ('{0:X}' -f $p.productState) }; if ($products.Count -eq 0) { 'Product: (none reported)' }; try { $mp=Get-MpComputerStatus -ErrorAction Stop; 'Defender Enabled: ' + $mp.AntivirusEnabled; 'RealTimeProtectionEnabled: ' + $mp.RealTimeProtectionEnabled; 'AntivirusSignatureVersion: ' + $mp.AntivirusSignatureVersion; 'AntivirusSignatureLastUpdated: ' + $mp.AntivirusSignatureLastUpdated; 'AntivirusSignatureAge: ' + $mp.AntivirusSignatureAge } catch { 'DefenderStatus: (unavailable)' }"#,
        )),
        Shell::Autorun => Some(powershell_command(
            r#"$ProgressPreference='SilentlyContinue'; function ShowValue($label,$path,$name){ try { $v=(Get-ItemProperty -LiteralPath $path -Name $name -ErrorAction Stop).$name; if ($v -is [int] -or $v -is [long]) { '{0}: {1} (0x{1:X})' -f $label,$v } else { '{0}: {1}' -f $label,$v } } catch { '{0}: (not set)' -f $label } }; ShowValue 'HKLM NoDriveTypeAutoRun' 'HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\Policies\Explorer' 'NoDriveTypeAutoRun'; ShowValue 'HKCU NoDriveTypeAutoRun' 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Policies\Explorer' 'NoDriveTypeAutoRun'; ShowValue 'HKCU DisableAutoplay' 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Explorer\AutoplayHandlers' 'DisableAutoplay'"#,
        )),
        Shell::ServicesReview => Some(powershell_command(
            r#"$ProgressPreference='SilentlyContinue'; $names=@('RemoteRegistry','Browser','simptcp','upnphost','WerSvc','CryptSvc','Dhcp','Dnscache','hidserv','Spooler','TrkWks','wuauserv'); $found=@(); try { $found=@(Get-CimInstance Win32_Service -ErrorAction Stop | Where-Object { $names -contains $_.Name }) } catch { $found=@() }; if ($found.Count -eq 0) { 'Guide services: (unavailable)'; 'Running services from the guide list:'; '(none running)' } else { 'Guide services found: ' + $found.Count; $running=@($found | Where-Object { $_.State -eq 'Running' } | Sort-Object Name); 'Running services from the guide list:'; if ($running.Count -eq 0) { '(none running)' } else { $running | Select-Object Name, State, StartMode, DisplayName | Format-Table -AutoSize | Out-String -Width 132 } }"#,
        )),
        Shell::Messengers => Some(powershell_command(
            r#"$ProgressPreference='SilentlyContinue'; $paths=@('HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\*','HKLM:\SOFTWARE\WOW6432Node\Microsoft\Windows\CurrentVersion\Uninstall\*','HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\*'); $apps=@(); foreach ($p in $paths) { try { $apps += @(Get-ItemProperty $p -ErrorAction SilentlyContinue | Where-Object { $_.DisplayName }) } catch {} }; $keywords='kakaotalk|discord|telegram|slack|skype|line|band|signal|viber|wechat|weixin|whatsapp|nateon|msn|messenger|qq'; $exes=@('band.exe','discord.exe','kakaotalk.exe','line.exe','msnmsgr.exe','nateonmain.exe','qq.exe','signal.exe','skype.exe','slack.exe','telegram.exe','viber.exe','wechat.exe','weixin.exe','whatsapp.exe'); $found=@(); foreach ($a in $apps) { $name=[string]$a.DisplayName; $icon=[string]$a.DisplayIcon; $exe=''; if ($icon -match '([^\\/"]+\.exe)') { $exe=$Matches[1].ToLower() }; if ($name -match ("(?i)" + $keywords) -or ($exe -ne '' -and $exes -contains $exe)) { $found += ('{0} ({1})' -f $name, $(if ($exe -ne '') { $exe } else { 'unknown' })) } }; 'Installed programs: ' + $apps.Count; 'Messenger candidates (' + (@($found | Sort-Object -Unique)).Count + '):'; @($found | Sort-Object -Unique) | ForEach-Object { '  ' + $_ }; if ($found.Count -eq 0) { '(none)' }; $blocked=$null; try { $blocked=(Get-ItemProperty 'HKLM:\SOFTWARE\Policies\Microsoft\Messenger\Client' -Name PreventRun -ErrorAction Stop).PreventRun } catch {}; 'Windows Messenger PreventRun: ' + $(if ($null -eq $blocked) { '(not set)' } else { $blocked })"#,
        )),
        Shell::AutoLogon => Some(powershell_command(
            r#"$ProgressPreference='SilentlyContinue'; $values=$null; try { $values=Get-ItemProperty 'HKLM:\SOFTWARE\Microsoft\Windows NT\CurrentVersion\Winlogon' -ErrorAction Stop } catch {}; function Show($label,$name) { $value=$null; if ($values -and $values.PSObject.Properties.Name -contains $name) { $value=$values.$name }; if ($null -eq $value) { '{0}: (not set)' -f $label } else { '{0}: {1}' -f $label,$value } }; Show 'AutoAdminLogon' 'AutoAdminLogon'; Show 'AutoLogonCount' 'AutoLogonCount'; $has=$false; if ($values -and $values.PSObject.Properties.Name -contains 'DefaultPassword') { $has = -not [string]::IsNullOrEmpty([string]$values.DefaultPassword) }; 'DefaultPassword present: ' + $(if ($has) { 'yes' } else { 'no' })"#,
        )),
    }
}

/// PowerShell's `-EncodedCommand` is UTF-16LE in base64, which needs no quoting
/// inside `cmd.exe`'s command line.
fn encode_utf16_base64(text: &str) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let bytes: Vec<u8> = text
        .encode_utf16()
        .flat_map(|unit| unit.to_le_bytes())
        .collect();
    let mut out = String::new();
    for chunk in bytes.chunks(3) {
        let mut group = [0u8; 3];
        group[..chunk.len()].copy_from_slice(chunk);
        let value = (u32::from(group[0]) << 16) | (u32::from(group[1]) << 8) | u32::from(group[2]);
        out.push(TABLE[((value >> 18) & 63) as usize] as char);
        out.push(TABLE[((value >> 12) & 63) as usize] as char);
        out.push(if chunk.len() > 1 {
            TABLE[((value >> 6) & 63) as usize] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            TABLE[(value & 63) as usize] as char
        } else {
            '='
        });
    }
    out
}

fn is_file_system(line: &str) -> bool {
    let upper = line.to_ascii_uppercase();
    let mut names = 0;
    for name in ["NTFS", "REFS", "FAT32", "EXFAT", "UDF"] {
        if upper.contains(name) {
            names += 1;
        }
    }
    if upper.contains("FAT") && !upper.contains("FAT32") && !upper.contains("EXFAT") {
        names += 1;
    }
    // One file system on a line; the echoed command names several.
    names == 1
}

/// A hotfix identifier such as `KB5063878`.
fn has_hotfix(line: &str) -> bool {
    let bytes = line.as_bytes();
    bytes.windows(2).enumerate().any(|(at, pair)| {
        pair == b"KB"
            && bytes[at + 2..]
                .iter()
                .take_while(|byte| byte.is_ascii_digit())
                .count()
                >= 4
    })
}

/// What the visible screen of the console must show.
fn expected(expect: Expect, drives: &[char], text: &str) -> bool {
    match expect {
        Expect::Volumes => {
            if drives.is_empty() {
                return false;
            }
            let mut shown = vec![false; drives.len()];
            let mut current = None;
            for line in text.lines().map(str::trim) {
                let lower = line.to_ascii_lowercase();
                // The echoed command line names every word and drive at once.
                if lower.contains("fsutil") || lower.contains("findstr") {
                    continue;
                }
                if let Some(index) = drives
                    .iter()
                    .position(|letter| line.contains(&format!("[{letter}:]")))
                {
                    current = Some(index);
                    continue;
                }
                if let Some(index) = current
                    && !shown[index]
                    && is_file_system(line)
                {
                    shown[index] = true;
                }
            }
            if shown.iter().all(|one| *one) {
                return true;
            }
            // Each drive still has its marker and a file system line stays in
            // the visible window, even when another line used a drive letter.
            drives
                .iter()
                .all(|letter| text.contains(&format!("[{letter}:]")))
                && text
                    .lines()
                    .map(str::trim)
                    .filter(|line| {
                        let lower = line.to_ascii_lowercase();
                        !lower.contains("fsutil") && !lower.contains("findstr")
                    })
                    .filter(|line| is_file_system(line))
                    .count()
                    >= drives.len()
        }
        Expect::Updates => text
            .lines()
            .filter(|line| !line.contains("powershell") && !line.contains("-EncodedCommand"))
            .any(has_hotfix),
        Expect::AntivirusUpdates => {
            text.contains("Product:")
                && text.contains("AntivirusSignatureVersion:")
                && (text.contains("AntivirusSignatureAge:")
                    || text.contains("AntivirusSignatureLastUpdated:"))
        }
        Expect::AntivirusRealtime => {
            text.contains("Product:") && text.contains("RealTimeProtectionEnabled:")
        }
        Expect::Autorun => [
            "HKLM NoDriveTypeAutoRun:",
            "HKCU NoDriveTypeAutoRun:",
            "HKCU DisableAutoplay:",
        ]
        .iter()
        .all(|label| text.contains(label)),
        Expect::ServicesReview => {
            text.contains("Running services from the guide list:")
                && (text.contains("(none running)")
                    || (text.contains("Guide services found:") && text.contains("Running")))
        }
        Expect::Messengers => {
            text.contains("Installed programs:")
                && text.contains("Messenger candidates (")
                && text.contains("Windows Messenger PreventRun:")
        }
        Expect::AutoLogon => {
            text.contains("AutoAdminLogon:") && text.contains("DefaultPassword present:")
        }
    }
}

/// Lower case letters and digits, with other characters as single spaces, so a
/// label matches whichever quotes and spacing Windows puts around its words.
fn normalized(name: &str) -> String {
    let mut out = String::new();
    let mut spaced = false;
    for ch in name.chars() {
        if ch.is_alphanumeric() {
            out.extend(ch.to_lowercase());
            spaced = false;
        } else if !out.is_empty() && !spaced {
            out.push(' ');
            spaced = true;
        }
    }
    out.trim_end().to_owned()
}

fn names_setting(name: &str, words: &[&str]) -> bool {
    let name = normalized(name);
    words.iter().any(|word| name.contains(&normalized(word)))
}

/// The policies as their console names them, in the language of Windows.
struct Policies(HMODULE);

impl Policies {
    fn load() -> Option<Self> {
        let path = wide(&system_file("wsecedit.dll").to_string_lossy());
        let flags = LOAD_LIBRARY_AS_DATAFILE | LOAD_LIBRARY_AS_IMAGE_RESOURCE;
        let module = unsafe { LoadLibraryExW(PCWSTR(path.as_ptr()), None, flags) }.ok()?;
        Some(Self(module))
    }

    fn name(&self, id: u32) -> Option<String> {
        let mut buffer = [0u16; 512];
        let length = unsafe {
            LoadStringW(
                Some(self.0.into()),
                id,
                PWSTR(buffer.as_mut_ptr()),
                buffer.len() as i32,
            )
        };
        let text = String::from_utf16_lossy(&buffer[..length.max(0) as usize]);
        // A unit follows some names on a line of its own.
        let name = text.lines().next()?.trim();
        (!name.is_empty()).then(|| name.to_owned())
    }
}

impl Drop for Policies {
    fn drop(&mut self) {
        let _ = unsafe { FreeLibrary(self.0) };
    }
}

fn privilege_name(name: &str) -> Option<String> {
    let name = wide(name);
    let mut buffer = [0u16; 512];
    let (mut length, mut language) = (buffer.len() as u32, 0u32);
    unsafe {
        LookupPrivilegeDisplayNameW(
            PCWSTR::null(),
            PCWSTR(name.as_ptr()),
            Some(PWSTR(buffer.as_mut_ptr())),
            &mut length,
            &mut language,
        )
    }
    .ok()?;
    Some(String::from_utf16_lossy(&buffer[..length as usize]))
}

/// None when the service is not installed.
fn service_name(name: &str) -> Option<String> {
    let name = wide(name);
    let mut buffer = [0u16; 512];
    let mut length = buffer.len() as u32;
    unsafe {
        let manager = OpenSCManagerW(PCWSTR::null(), PCWSTR::null(), SC_MANAGER_CONNECT).ok()?;
        let found = GetServiceDisplayNameW(
            manager,
            PCWSTR(name.as_ptr()),
            Some(PWSTR(buffer.as_mut_ptr())),
            &mut length,
        );
        let _ = CloseServiceHandle(manager);
        found.ok()?;
    }
    Some(String::from_utf16_lossy(&buffer[..length as usize]))
}

fn group_name(rid: u32) -> Option<String> {
    let text = wide(&format!("S-1-5-32-{rid}"));
    let mut sid = PSID::default();
    unsafe { ConvertStringSidToSidW(PCWSTR(text.as_ptr()), &mut sid) }.ok()?;
    let (mut name, mut domain) = ([0u16; 257], [0u16; 257]);
    let (mut length, mut domain_length) = (name.len() as u32, domain.len() as u32);
    let mut usage = SID_NAME_USE::default();
    let found = unsafe {
        let found = LookupAccountSidW(
            PCWSTR::null(),
            sid,
            Some(PWSTR(name.as_mut_ptr())),
            &mut length,
            Some(PWSTR(domain.as_mut_ptr())),
            &mut domain_length,
            &mut usage,
        );
        LocalFree(Some(HLOCAL(sid.0)));
        found
    };
    found.ok()?;
    Some(String::from_utf16_lossy(&name[..length as usize]))
}

// ---- reading windows ---------------------------------------------------------

/// UI Automation on the calling thread, and the names of the policies.
pub(super) struct Reader {
    automation: Option<IUIAutomation>,
    policies: Option<Policies>,
}

impl Reader {
    pub(super) fn new() -> Result<Self, Miss> {
        if !has_desktop() {
            return Err(Miss::NoDesktop);
        }
        unsafe {
            // Sizes and pictures in real pixels.
            SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
            CoInitializeEx(None, COINIT_MULTITHREADED)
                .ok()
                .map_err(|_| Miss::NoView)?;
        }
        let mut reader = Self {
            automation: None,
            policies: Policies::load(),
        };
        reader.automation =
            unsafe { CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER) }.ok();
        if reader.automation.is_none() {
            return Err(Miss::NoView);
        }
        Ok(reader)
    }

    fn name(&self, row: Row) -> Option<String> {
        match row {
            Row::Policy(id) => self.policies.as_ref()?.name(id),
            Row::Privilege(name) => privilege_name(name),
            Row::Service(name) => service_name(name),
            Row::Group(rid) => group_name(rid),
        }
    }

    fn element(&self, window: HWND) -> Option<IUIAutomationElement> {
        unsafe { self.automation.as_ref()?.ElementFromHandle(window) }.ok()
    }

    fn all(
        &self,
        under: &IUIAutomationElement,
        scope: TreeScope,
        kind: UIA_CONTROLTYPE_ID,
    ) -> Vec<IUIAutomationElement> {
        let found = || unsafe {
            let condition = self
                .automation
                .as_ref()?
                .CreatePropertyCondition(UIA_ControlTypePropertyId, &VARIANT::from(kind.0))
                .ok()?;
            let found = under.FindAll(scope, &condition).ok()?;
            let length = found.Length().ok()?;
            Some(
                (0..length)
                    .filter_map(|n| found.GetElement(n).ok())
                    .collect(),
            )
        };
        found().unwrap_or_default()
    }

    /// Every element under one, of any kind: a setting in an options list may
    /// be a check box, a list item or a tree item.
    fn everything(&self, under: &IUIAutomationElement) -> Vec<IUIAutomationElement> {
        let found = || unsafe {
            let automation = self.automation.as_ref()?;
            let condition = automation.CreateTrueCondition().ok()?;
            let found = under.FindAll(TreeScope_Descendants, &condition).ok()?;
            let length = found.Length().ok()?;
            Some(
                (0..length)
                    .filter_map(|n| found.GetElement(n).ok())
                    .collect(),
            )
        };
        found().unwrap_or_default()
    }

    /// The row of that very name.
    fn row(&self, list: &IUIAutomationElement, name: &str) -> Option<IUIAutomationElement> {
        unsafe {
            let automation = self.automation.as_ref()?;
            let name = VARIANT::from(name);
            let by_name = automation
                .CreatePropertyCondition(UIA_NamePropertyId, &name)
                .ok()?;
            let kind = VARIANT::from(UIA_ListItemControlTypeId.0);
            let by_kind = automation
                .CreatePropertyCondition(UIA_ControlTypePropertyId, &kind)
                .ok()?;
            let both = automation.CreateAndCondition(&by_name, &by_kind).ok()?;
            list.FindFirst(TreeScope_Children, &both).ok()
        }
    }

    /// The text of a row's second column.
    fn value(&self, row: &IUIAutomationElement) -> Option<String> {
        let cells = unsafe {
            let any = self.automation.as_ref()?.CreateTrueCondition().ok()?;
            row.FindAll(TreeScope_Children, &any).ok()?
        };
        let cell = unsafe { cells.GetElement(1) }.ok()?;
        Some(unsafe { cell.CurrentName() }.ok()?.to_string())
    }
}

impl Drop for Reader {
    fn drop(&mut self) {
        // Before COM goes.
        self.automation = None;
        unsafe { CoUninitialize() };
    }
}

fn pattern<T: Interface>(element: &IUIAutomationElement, id: UIA_PATTERN_ID) -> Option<T> {
    unsafe { element.GetCurrentPatternAs(id) }.ok()
}

fn seen(element: &IUIAutomationElement) -> bool {
    unsafe { element.CurrentIsOffscreen() }.is_ok_and(|off| !off.as_bool())
}

fn has_desktop() -> bool {
    let mut flags = USEROBJECTFLAGS::default();
    let read = unsafe {
        GetProcessWindowStation().is_ok_and(|station| {
            GetUserObjectInformationW(
                HANDLE(station.0),
                UOI_FLAGS,
                Some((&raw mut flags).cast::<c_void>()),
                size_of::<USEROBJECTFLAGS>() as u32,
                None,
            )
            .is_ok()
        })
    };
    read && flags.dwFlags & WSF_VISIBLE != 0
}

// ---- the program -------------------------------------------------------------

/// Ends every process in it when it goes.
struct Job(HANDLE);

// The handle of a job can be used from any thread.
unsafe impl Send for Job {}
unsafe impl Sync for Job {}

impl Job {
    fn new() -> Option<Self> {
        let job = Self(unsafe { CreateJobObjectW(None, PCWSTR::null()) }.ok()?);
        let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        unsafe {
            SetInformationJobObject(
                job.0,
                JobObjectExtendedLimitInformation,
                (&raw const limits).cast(),
                size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            )
        }
        .ok()?;
        Some(job)
    }

    fn processes(&self) -> Vec<u32> {
        // The list ends in an array of one; there is room for 63 more.
        #[repr(C)]
        struct List {
            head: JOBOBJECT_BASIC_PROCESS_ID_LIST,
            more: [usize; 63],
        }
        let mut list = List {
            head: JOBOBJECT_BASIC_PROCESS_ID_LIST::default(),
            more: [0; 63],
        };
        let read = unsafe {
            QueryInformationJobObject(
                Some(self.0),
                JobObjectBasicProcessIdList,
                (&raw mut list).cast(),
                size_of::<List>() as u32,
                None,
            )
        };
        if read.is_err() {
            return Vec::new();
        }
        let count = list.head.NumberOfProcessIdsInList as usize;
        std::iter::once(list.head.ProcessIdList[0])
            .chain(list.more)
            .take(count)
            .map(|id| id as u32)
            .collect()
    }

    /// The visible windows of its processes, the topmost first.
    fn windows(&self) -> Vec<HWND> {
        unsafe extern "system" fn note(window: HWND, list: LPARAM) -> BOOL {
            let list = unsafe { &mut *(list.0 as *mut Vec<HWND>) };
            list.push(window);
            true.into()
        }
        let mut all: Vec<HWND> = Vec::new();
        let _ = unsafe { EnumWindows(Some(note), LPARAM(&raw mut all as isize)) };
        let processes = self.processes();
        all.retain(|window| {
            let mut process = 0;
            unsafe { GetWindowThreadProcessId(*window, Some(&mut process)) };
            // Not the hidden helpers, nor what is too small to be read.
            processes.contains(&process)
                && unsafe { IsWindowVisible(*window) }.as_bool()
                && bounds(*window).is_some_and(|area| {
                    area.right - area.left > 150 && area.bottom - area.top > 100
                })
        });
        all
    }
}

impl Drop for Job {
    fn drop(&mut self) {
        let _ = unsafe { CloseHandle(self.0) };
    }
}

/// Ends the program when it takes too long or the user stops: a call that waits
/// for a window that hangs returns only then.
struct Watch {
    job: Job,
    until: Mutex<Instant>,
    over: AtomicBool,
}

impl Watch {
    fn start(job: Job, stop: Arc<AtomicBool>) -> Arc<Self> {
        let watch = Arc::new(Self {
            job,
            until: Mutex::new(Instant::now() + ENDS_WITHIN),
            over: AtomicBool::new(false),
        });
        let own = watch.clone();
        std::thread::spawn(move || {
            while !own.over.load(Ordering::Relaxed) {
                let until = *own.until.lock().unwrap_or_else(PoisonError::into_inner);
                if stop.load(Ordering::Relaxed) || Instant::now() > until {
                    let _ = unsafe { TerminateJobObject(own.job.0, 1) };
                    return;
                }
                sleep(STEP);
            }
        });
        watch
    }

    fn again(&self) {
        *self.until.lock().unwrap_or_else(PoisonError::into_inner) = Instant::now() + ENDS_WITHIN;
    }
}

/// Settings of the user that make a program load .NET code of their choice:
/// not for one that may run with administrator rights.
fn loads_code(name: &str) -> bool {
    let name = name.to_ascii_uppercase();
    ["COR_", "CORECLR_", "COMPLUS_", "DOTNET_"]
        .iter()
        .any(|prefix| name.starts_with(prefix))
}

/// The visible windows inside one whose class has `class` in its name:
/// Windows Forms puts its own words around the usual ones.
fn inside(window: HWND, class: &str) -> Vec<HWND> {
    unsafe extern "system" fn note(window: HWND, list: LPARAM) -> BOOL {
        let list = unsafe { &mut *(list.0 as *mut Vec<HWND>) };
        list.push(window);
        true.into()
    }
    let mut all: Vec<HWND> = Vec::new();
    let _ = unsafe { EnumChildWindows(Some(window), Some(note), LPARAM(&raw mut all as isize)) };
    all.retain(|one| {
        unsafe { IsWindowVisible(*one) }.as_bool()
            && class_of(*one)
                .to_ascii_uppercase()
                .contains(&class.to_ascii_uppercase())
    });
    all
}

fn child(window: HWND, class: &str) -> Option<HWND> {
    inside(window, class).into_iter().next()
}

/// The console of another process, for a time. A process has at most one
/// console, so one of its own is left and attached again afterwards: a
/// command-line run writes to the console it was started from. Attaching also
/// changes the standard handles, so they are put back as they were.
struct Saved {
    stdin: Option<HANDLE>,
    stdout: Option<HANDLE>,
    stderr: Option<HANDLE>,
    console_in: bool,
    console_out: bool,
    console_err: bool,
    was_attached: bool,
}

fn is_console_handle(handle: Option<HANDLE>) -> bool {
    let Some(handle) = handle else { return false };
    if handle.is_invalid() {
        return false;
    }
    let mut mode = CONSOLE_MODE::default();
    unsafe { GetConsoleMode(handle, &mut mode) }.is_ok()
}

fn open_console(name: &str, access: u32) -> Option<HANDLE> {
    let name = wide(name);
    unsafe {
        CreateFileW(
            PCWSTR(name.as_ptr()),
            access,
            FILE_SHARE_MODE(FILE_SHARE_READ.0 | FILE_SHARE_WRITE.0),
            None,
            OPEN_EXISTING,
            FILE_ATTRIBUTE_NORMAL,
            None,
        )
    }
    .ok()
    .filter(|handle| !handle.is_invalid())
}

fn open_output() -> Option<HANDLE> {
    open_console("CONOUT$", GENERIC_READ.0 | GENERIC_WRITE.0)
}

impl Saved {
    fn take() -> Self {
        let stdin = unsafe { GetStdHandle(STD_INPUT_HANDLE) }.ok();
        let stdout = unsafe { GetStdHandle(STD_OUTPUT_HANDLE) }.ok();
        let stderr = unsafe { GetStdHandle(STD_ERROR_HANDLE) }.ok();
        let console_in = is_console_handle(stdin);
        let console_out = is_console_handle(stdout);
        let console_err = is_console_handle(stderr);
        let was_attached =
            !unsafe { GetConsoleWindow() }.0.is_null() || console_in || console_out || console_err;
        Self {
            stdin,
            stdout,
            stderr,
            console_in,
            console_out,
            console_err,
            was_attached,
        }
    }

    fn restore(&self, reattached: bool) {
        let pick = |console: bool, saved: Option<HANDLE>, name: &str| -> HANDLE {
            if reattached && console {
                open_console(name, GENERIC_READ.0 | GENERIC_WRITE.0).or(saved)
            } else if reattached || !console {
                saved
            } else {
                None
            }
            .unwrap_or_default()
        };
        unsafe {
            let _ = SetStdHandle(
                STD_INPUT_HANDLE,
                pick(self.console_in, self.stdin, "CONIN$"),
            );
            let _ = SetStdHandle(
                STD_OUTPUT_HANDLE,
                pick(self.console_out, self.stdout, "CONOUT$"),
            );
            let _ = SetStdHandle(
                STD_ERROR_HANDLE,
                pick(self.console_err, self.stderr, "CONOUT$"),
            );
        }
    }
}

struct Attached {
    saved: Saved,
}

impl Attached {
    fn to(pid: u32) -> Option<Self> {
        let saved = Saved::take();
        if saved.was_attached {
            let _ = unsafe { FreeConsole() };
        }
        if unsafe { AttachConsole(pid) }.is_err() {
            let reattached =
                saved.was_attached && unsafe { AttachConsole(ATTACH_PARENT_PROCESS) }.is_ok();
            saved.restore(reattached);
            return None;
        }
        Some(Self { saved })
    }
}

impl Drop for Attached {
    fn drop(&mut self) {
        let _ = unsafe { FreeConsole() };
        let reattached =
            self.saved.was_attached && unsafe { AttachConsole(ATTACH_PARENT_PROCESS) }.is_ok();
        self.saved.restore(reattached);
    }
}

/// The visible part of the screen buffer in cells: where to start reading,
/// how many cells each row has, and the last row.
fn visible_span(
    width: i16,
    height: i16,
    left: i16,
    top: i16,
    right: i16,
    bottom: i16,
) -> Option<(i16, i16, usize, i16)> {
    let width = i32::from(width);
    let height = i32::from(height);
    if width <= 0 || height <= 0 {
        return None;
    }
    let left = i32::from(left).clamp(0, width - 1);
    let right = i32::from(right).clamp(left, width - 1);
    let top = i32::from(top).clamp(0, height - 1);
    let bottom = i32::from(bottom).clamp(top, height - 1);
    Some((
        left as i16,
        top as i16,
        (right - left + 1) as usize,
        bottom as i16,
    ))
}

/// The rows of the console's window, as they are seen now.
fn visible_text(output: HANDLE) -> Option<String> {
    let mut info = CONSOLE_SCREEN_BUFFER_INFO::default();
    unsafe { GetConsoleScreenBufferInfo(output, &mut info) }.ok()?;
    let (left, top, length, bottom) = visible_span(
        info.dwSize.X,
        info.dwSize.Y,
        info.srWindow.Left,
        info.srWindow.Top,
        info.srWindow.Right,
        info.srWindow.Bottom,
    )?;
    let mut characters = vec![0u16; length];
    let mut lines = Vec::new();
    for row in top..=bottom {
        let mut read = 0u32;
        let at = COORD { X: left, Y: row };
        unsafe { ReadConsoleOutputCharacterW(output, &mut characters, at, &mut read) }.ok()?;
        let line: String = String::from_utf16_lossy(&characters[..read as usize]);
        lines.push(line.trim_end().to_owned());
    }
    Some(lines.join("\n"))
}

enum Process {
    Std(Child),
    Native { handle: HANDLE, pid: u32 },
}

impl Process {
    fn id(&self) -> u32 {
        match self {
            Self::Std(child) => child.id(),
            Self::Native { pid, .. } => *pid,
        }
    }

    fn handle(&self) -> HANDLE {
        match self {
            Self::Std(child) => HANDLE(child.as_raw_handle()),
            Self::Native { handle, .. } => *handle,
        }
    }

    fn end(&mut self) {
        match self {
            Self::Std(child) => {
                let _ = child.kill();
                let _ = child.wait();
            }
            Self::Native { handle, .. } => unsafe {
                let _ = TerminateProcess(*handle, 1);
                let _ = WaitForSingleObject(*handle, 5000);
            },
        }
    }
}

impl Drop for Process {
    fn drop(&mut self) {
        if let Self::Native { handle, .. } = self {
            let _ = unsafe { CloseHandle(*handle) };
        }
    }
}

fn system_powershell_module_path() -> OsString {
    let system = system_file(r"WindowsPowerShell\v1.0\Modules");
    let mut path = system.to_string_lossy().into_owned();
    if let Ok(raw) = unsafe { SHGetKnownFolderPath(&FOLDERID_ProgramFiles, KF_FLAG_DEFAULT, None) }
    {
        let program_files = unsafe { raw.to_string() };
        unsafe { CoTaskMemFree(Some(raw.0.cast())) };
        if let Ok(program_files) = program_files {
            path.push(';');
            path.push_str(
                &Path::new(&program_files)
                    .join(r"WindowsPowerShell\Modules")
                    .to_string_lossy(),
            );
        }
    }
    OsString::from(path)
}

fn shell_environment(vars: impl IntoIterator<Item = (OsString, OsString)>) -> Vec<u16> {
    let mut vars: Vec<(OsString, OsString)> = vars
        .into_iter()
        .filter(|(name, _)| !name.to_str().is_some_and(loads_code))
        .filter(|(name, _)| {
            !name
                .to_string_lossy()
                .eq_ignore_ascii_case("__COMPAT_LAYER")
        })
        .filter(|(name, _)| !name.to_string_lossy().eq_ignore_ascii_case("PSModulePath"))
        .collect();
    vars.push((
        OsString::from("PSModulePath"),
        system_powershell_module_path(),
    ));
    vars.push((
        OsString::from("__COMPAT_LAYER"),
        OsString::from("RunAsInvoker"),
    ));
    vars.sort_by_key(|(name, _)| name.to_string_lossy().to_ascii_uppercase());
    let mut block = Vec::new();
    for (name, value) in vars {
        block.extend(name.encode_wide());
        block.push(u16::from(b'='));
        block.extend(value.encode_wide());
        block.push(0);
    }
    block.push(0);
    block
}

/// Starts `cmd.exe` in a classic `conhost.exe` console whose standard handles
/// are that console's, not GoodGood's redirected ones.
fn spawn_shell(program: &Path, line: &str) -> Result<Process, Miss> {
    let host = system_file("conhost.exe");
    let application = wide(&host.to_string_lossy());
    let command = format!(
        "\"{}\" \"{}\" /d /k {line}",
        host.display(),
        program.display()
    );
    let mut command = wide(&command);
    let mut environment = shell_environment(std::env::vars_os());
    let current = wide(&system_file("").to_string_lossy());
    let startup = STARTUPINFOW {
        cb: size_of::<STARTUPINFOW>() as u32,
        ..Default::default()
    };
    let mut info = PROCESS_INFORMATION::default();
    unsafe {
        CreateProcessW(
            PCWSTR(application.as_ptr()),
            Some(PWSTR(command.as_mut_ptr())),
            None,
            None,
            false,
            CREATE_NEW_CONSOLE | CREATE_UNICODE_ENVIRONMENT,
            Some(environment.as_mut_ptr().cast()),
            PCWSTR(current.as_ptr()),
            &startup,
            &mut info,
        )
    }
    .map_err(|_| Miss::NoProgram)?;
    let _ = unsafe { CloseHandle(info.hThread) };
    Ok(Process::Native {
        handle: info.hProcess,
        pid: info.dwProcessId,
    })
}

pub(super) struct Console<'a> {
    reader: &'a Reader,
    window: HWND,
    watch: Arc<Watch>,
    process: Process,
    /// Fixed drives named by the command of a `Shell::Volumes` session.
    drives: Vec<char>,
    /// Its window belongs to the console host, not to a process in the job.
    shell: bool,
    /// The process whose console the shell's output is read from.
    console_pid: u32,
    /// Its window is opened by the desktop shell for the started program.
    external: bool,
    /// Top-level windows that were open before an external window was asked for.
    baseline: Vec<isize>,
}

impl<'a> Console<'a> {
    pub(super) fn open(
        reader: &'a Reader,
        session: &Session,
        stop: &Arc<AtomicBool>,
    ) -> Result<Self, Miss> {
        let program = system_file(session.program);
        let present = |name: &&str| !name.ends_with(".msc") || system_file(name).exists();
        if !program.exists() || !session.arguments.iter().all(present) {
            return Err(Miss::NoProgram);
        }
        let drives = if session.shell == Some(Shell::Volumes) {
            fixed_drives()
        } else {
            Vec::new()
        };
        let shell_line = match session.shell {
            Some(shell) => Some(match shell {
                Shell::Volumes => {
                    if !system_file("fsutil.exe").exists() || !system_file("findstr.exe").exists() {
                        return Err(Miss::NoProgram);
                    }
                    shell_command(shell, &drives).ok_or(Miss::NoContent)?
                }
                Shell::Updates
                | Shell::Antivirus
                | Shell::Autorun
                | Shell::ServicesReview
                | Shell::Messengers
                | Shell::AutoLogon => {
                    if !system_file(r"WindowsPowerShell\v1.0\powershell.exe").exists() {
                        return Err(Miss::NoProgram);
                    }
                    shell_command(shell, &drives).ok_or(Miss::NoContent)?
                }
            }),
            None => None,
        };
        let job = Job::new().ok_or(Miss::NoView)?;
        let shell = session.shell.is_some();
        let external = session.class == SHELL_FOLDER;
        let baseline = if external || shell {
            top_level_windows().into_iter().map(window_id).collect()
        } else {
            Vec::new()
        };
        let process = if let Some(line) = &shell_line {
            spawn_shell(&program, line)?
        } else {
            let mut command = Command::new(&program);
            for argument in session.arguments {
                if argument.ends_with(".msc") {
                    command.arg(system_file(argument));
                } else {
                    // rundll32 takes its line apart itself: no quotes.
                    command.raw_arg(argument);
                }
            }
            for (name, _) in std::env::vars_os() {
                if name.to_str().is_some_and(loads_code) {
                    command.env_remove(name);
                }
            }
            let child = command
                // Not the folder GoodGood was started in, where anybody may write.
                .current_dir(system_file(""))
                // With the rights of this process: the consoles would ask for more.
                .env("__COMPAT_LAYER", "RunAsInvoker")
                .spawn()
                .map_err(|_| Miss::NoProgram)?;
            Process::Std(child)
        };
        let pid = process.id();
        let mut console = Self {
            reader,
            window: HWND::default(),
            watch: Watch::start(job, stop.clone()),
            process,
            drives,
            shell,
            console_pid: pid,
            external,
            baseline,
        };
        let handle = console.process.handle();
        if unsafe { AssignProcessToJobObject(console.watch.job.0, handle) }.is_err() {
            return Err(Miss::NoView);
        }

        if shell {
            let (window, console_pid) = console.console_window()?;
            console.window = window;
            console.console_pid = console_pid;
        } else if external {
            console.window = console.external_window(session.class)?;
        } else {
            console.window = console.wait_for(session.class)?;
            if session.class == CONSOLE {
                let dpi = unsafe { GetDpiForWindow(console.window) }.max(96) as i32;
                let _ = as_window(console.window, || unsafe {
                    SetWindowPos(
                        console.window,
                        None,
                        0,
                        0,
                        SIZE.0 * dpi / 96,
                        SIZE.1 * dpi / 96,
                        SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE,
                    )
                });
            }
            sleep(DRAWN);
        }
        Ok(console)
    }

    /// New visible windows above the shell, opened for the program started here.
    fn new_windows(&self) -> Vec<HWND> {
        top_level_windows()
            .into_iter()
            .filter(|window| {
                !self.baseline.contains(&window_id(*window))
                    && unsafe { IsWindowVisible(*window) }.as_bool()
                    && bounds(*window).is_some_and(|area| {
                        area.right - area.left > 150 && area.bottom - area.top > 100
                    })
            })
            .collect()
    }

    fn external_window(&self, class: &str) -> Result<HWND, Miss> {
        let since = Instant::now();
        while since.elapsed() < OPENS_WITHIN {
            let new = self.new_windows();
            if let Some(window) = new.into_iter().find(|window| class_of(*window) == class) {
                return Ok(window);
            }
            sleep(STEP);
        }
        Err(Miss::NoView)
    }

    /// The window of the console `cmd.exe` was given. The console host owns it,
    /// so it is reached through the console of this very process and its class.
    fn console_window(&self) -> Result<(HWND, u32), Miss> {
        let since = Instant::now();
        while since.elapsed() < OPENS_WITHIN && !self.watch.job.processes().is_empty() {
            let mut pids = self.watch.job.processes();
            if !pids.contains(&self.process.id()) {
                pids.push(self.process.id());
            }
            for pid in pids {
                if let Some(attached) = Attached::to(pid) {
                    let raw = unsafe { GetConsoleWindow() };
                    let classic = !raw.0.is_null()
                        && class_of(raw) == TERMINAL
                        && unsafe { IsWindowVisible(raw) }.as_bool()
                        && bounds(raw)
                            .is_some_and(|area| area.right > area.left && area.bottom > area.top);
                    if classic {
                        drop(attached);
                        return Ok((raw, pid));
                    }
                    let host = self
                        .new_windows()
                        .into_iter()
                        .find(|window| class_of(*window) == TERMINAL_HOST);
                    drop(attached);
                    if let Some(window) = host {
                        return Ok((window, pid));
                    }
                }
            }
            sleep(STEP);
        }
        Err(Miss::NoView)
    }

    fn windows(&self) -> Vec<HWND> {
        self.watch.job.windows()
    }

    fn wait_for(&self, class: &str) -> Result<HWND, Miss> {
        let since = Instant::now();
        while since.elapsed() < OPENS_WITHIN && !self.watch.job.processes().is_empty() {
            let found = self
                .windows()
                .into_iter()
                .find(|window| class.is_empty() || class_of(*window) == class);
            if let Some(window) = found {
                return Ok(window);
            }
            sleep(STEP);
        }
        Err(Miss::NoView)
    }

    /// Whether these are all the windows: another one tells of an error.
    fn only(&self, expected: &[HWND]) -> Result<(), Miss> {
        if self.external {
            let new = self.new_windows();
            let ok = new == [self.window] && class_of(self.window) == SHELL_FOLDER;
            return if ok { Ok(()) } else { Err(Miss::NoView) };
        }
        if self.shell {
            let running = self.watch.job.processes().contains(&self.process.id());
            let class = class_of(self.window);
            let visible = !self.window.0.is_null()
                && unsafe { IsWindowVisible(self.window) }.as_bool()
                && (class == TERMINAL || class == TERMINAL_HOST);
            return if running && visible {
                Ok(())
            } else {
                Err(Miss::NoView)
            };
        }
        let windows = self.windows();
        if windows.len() == expected.len() && windows.iter().all(|one| expected.contains(one)) {
            Ok(())
        } else {
            Err(Miss::NoView)
        }
    }

    fn alone(&self) -> Result<(), Miss> {
        self.only(&[self.window])
    }

    /// The window, unless an error came up before or while it was drawn.
    fn shoot(&self) -> Result<Picture, Miss> {
        self.shoot_focus(None)
    }

    fn shoot_focus(&self, focus: Option<RECT>) -> Result<Picture, Miss> {
        self.alone()?;
        let taken = picture_focus(self.window, focus)?;
        self.alone()?;
        Ok(taken)
    }

    pub(super) fn photograph(&self, view: &View) -> Result<Vec<Picture>, Miss> {
        self.watch.again();
        match *view {
            View::Window(sign) => {
                // A window that is still filling in may have a temporary one
                // beside it; `shoot` sees that none is left in the picture.
                if sign == Sign::WholeList {
                    self.has(Sign::List)?;
                    self.whole_list()
                } else {
                    self.has(sign)?;
                    Ok(vec![self.shoot()?])
                }
            }
            _ => {
                self.alone()?;
                self.other(view)
            }
        }
    }

    fn other(&self, view: &View) -> Result<Vec<Picture>, Miss> {
        match *view {
            View::Window(_) => unreachable!(),
            View::Page { index, of, sign } => {
                self.turn_to(index, of)?;
                let mut focus = None;
                if let Some(sign) = sign {
                    self.has(sign)?;
                    if let Sign::CheckBox(words) = sign {
                        focus = self.check_box_rect(words);
                    }
                }
                Ok(vec![self.shoot_focus(focus)?])
            }
            View::Console(expect) => {
                self.wait_for_console(expect)?;
                Ok(vec![self.shoot()?])
            }
            View::Listing { path, fit, empty } => {
                self.go_to(path)?;
                self.listing(fit, empty)
            }
            View::Place {
                path,
                rows,
                fit,
                hide,
            } => {
                self.go_to(path)?;
                self.rows(rows, fit, hide)
            }
            View::Properties { path, rows } => {
                self.go_to(path)?;
                rows.iter().map(|row| self.properties(*row)).collect()
            }
        }
    }

    /// Waits for what only the expected window has.
    fn has(&self, sign: Sign) -> Result<(), Miss> {
        let limit = if matches!(sign, Sign::List | Sign::WholeList | Sign::CheckBox(_)) {
            OPENS_WITHIN
        } else {
            SETTLES_WITHIN
        };
        let since = Instant::now();
        while since.elapsed() < limit {
            let there = match sign {
                Sign::Control(class) => child(self.window, class).is_some(),
                Sign::List | Sign::WholeList => self.list_shown(&since),
                Sign::Places(count) => self.first_place().is_ok_and(|first| {
                    let below = TreeScope_Children;
                    let places = self.reader.all(&first, below, UIA_TreeItemControlTypeId);
                    places.len() >= count
                }),
                Sign::CheckBox(words) => self.check_box(words),
            };
            if there {
                // The rest is filled in after it.
                sleep(DRAWN);
                return Ok(());
            }
            sleep(STEP);
        }
        Err(Miss::NoView)
    }

    /// A list that has rows. When the control is the usual list view its own
    /// count decides, so an empty list is not taken as filled.
    fn list_shown(&self, since: &Instant) -> bool {
        if child(self.window, "SysListView32").is_some() {
            let remaining = OPENS_WITHIN.saturating_sub(since.elapsed());
            self.list_window(remaining.max(STEP * 2)).is_some()
        } else {
            self.uia_list()
        }
    }

    /// A check box whose label names the setting, scrolled into the picture.
    fn check_box(&self, words: &[&str]) -> bool {
        self.check_box_rect(words).is_some()
    }

    /// The check box on screen, scrolled into view; the picture is cropped
    /// around it so a setting at the bottom edge stays readable.
    fn check_box_rect(&self, words: &[&str]) -> Option<RECT> {
        let root = self.reader.element(self.window)?;
        let area = bounds(self.window)?;
        for element in self.reader.everything(&root) {
            let Ok(name) = (unsafe { element.CurrentName() }) else {
                continue;
            };
            if !names_setting(&name.to_string(), words) {
                continue;
            }
            if let Some(scroll) =
                pattern::<IUIAutomationScrollItemPattern>(&element, UIA_ScrollItemPatternId)
            {
                let _ = unsafe { scroll.ScrollIntoView() };
                sleep(DRAWN);
            }
            let Ok(rect) = (unsafe { element.CurrentBoundingRectangle() }) else {
                continue;
            };
            if seen(&element)
                && rect.left >= area.left
                && rect.top >= area.top
                && rect.right <= area.right
                && rect.bottom <= area.bottom
                && rect.right > rect.left
                && rect.bottom > rect.top
            {
                return Some(rect);
            }
        }
        None
    }

    /// Waits until the visible console shows what the command was run for, and
    /// its output has stopped changing.
    fn wait_for_console(&self, expect: Expect) -> Result<(), Miss> {
        let since = Instant::now();
        let mut attached = None;
        let mut output = None;
        let mut last = String::new();
        let mut settled = Instant::now();
        let outcome = loop {
            if since.elapsed() >= OPENS_WITHIN || self.watch.job.processes().is_empty() {
                break Err(Miss::NoContent);
            }
            if attached.is_none()
                && let Some(guard) = Attached::to(self.console_pid)
            {
                match open_output() {
                    Some(handle) => {
                        attached = Some(guard);
                        output = Some(handle);
                    }
                    None => drop(guard),
                }
            }
            if let Some(handle) = output
                && let Some(text) = visible_text(handle)
            {
                let good = expected(expect, &self.drives, &text);
                if text != last {
                    last = text;
                    settled = Instant::now();
                }
                if good && settled.elapsed() >= DRAWN {
                    break Ok(());
                }
            }
            sleep(STEP);
        };
        if let Some(handle) = output {
            let _ = unsafe { CloseHandle(handle) };
        }
        drop(attached);
        outcome
    }

    /// Turns a property sheet to a page. The tab alone can move while the page
    /// stays, so the page must have changed too.
    fn turn_to(&self, index: usize, of: usize) -> Result<(), Miss> {
        let tabs = child(self.window, "SysTabControl32").ok_or(Miss::NoView)?;
        let count = ask(tabs, TCM_GETITEMCOUNT, 0, 0).ok_or(Miss::NoView)?;
        if count < of {
            return Err(Miss::NoView);
        }
        // Each page is a dialog of its own in the sheet.
        let shown = || inside(self.window, DIALOG);
        let at = || ask(tabs, TCM_GETCURSEL, 0, 0);
        let (before, was) = (shown(), at());
        // Unlike setting the selection, this tells the sheet as a click does.
        ask(tabs, TCM_SETCURFOCUS, index, 0).ok_or(Miss::NoView)?;
        sleep(DRAWN);
        let page = shown();
        let turned = was == Some(index) || page != before;
        if at() == Some(index) && !page.is_empty() && turned {
            Ok(())
        } else {
            Err(Miss::NoView)
        }
    }

    fn first_place(&self) -> Result<IUIAutomationElement, Miss> {
        let tree = child(self.window, "SysTreeView32")
            .and_then(|tree| self.reader.element(tree))
            .ok_or(Miss::NoView)?;
        let places = self
            .reader
            .all(&tree, TreeScope_Children, UIA_TreeItemControlTypeId);
        places.into_iter().next().ok_or(Miss::NoView)
    }

    fn go_to(&self, path: &[usize]) -> Result<(), Miss> {
        let children = |under: &IUIAutomationElement| {
            self.reader
                .all(under, TreeScope_Children, UIA_TreeItemControlTypeId)
        };
        let mut at = self.first_place()?;
        for index in path {
            if let Some(branch) =
                pattern::<IUIAutomationExpandCollapsePattern>(&at, UIA_ExpandCollapsePatternId)
            {
                let _ = unsafe { branch.Expand() };
            }
            let since = Instant::now();
            at = loop {
                if let Some(next) = children(&at).into_iter().nth(*index) {
                    break next;
                }
                if since.elapsed() > SETTLES_WITHIN {
                    return Err(Miss::NoView);
                }
                sleep(STEP);
            };
        }
        let item = pattern::<IUIAutomationSelectionItemPattern>(&at, UIA_SelectionItemPatternId)
            .ok_or(Miss::NoView)?;
        unsafe { item.Select() }.map_err(|_| Miss::NoView)?;
        sleep(DRAWN);
        self.alone()?;
        if unsafe { item.CurrentIsSelected() }.is_ok_and(|on| on.as_bool()) {
            Ok(())
        } else {
            Err(Miss::NoView)
        }
    }

    /// A list of rows whose count has stopped changing for a moment.
    fn list_window(&self, within: Duration) -> Option<HWND> {
        let since = Instant::now();
        let mut last = None;
        while since.elapsed() < within {
            let now = child(self.window, "SysListView32").and_then(|list| {
                let count = ask(list, LVM_GETITEMCOUNT, 0, 0).filter(|count| *count > 0)?;
                Some((list, count))
            });
            if let Some((list, _)) = now.filter(|now| last == Some(*now)) {
                return Some(list);
            }
            last = now;
            sleep(STEP * 2);
        }
        None
    }

    /// A list in the window that UI Automation shows rows for, for programs
    /// shown in another kind of control.
    fn uia_list(&self) -> bool {
        let Some(root) = self.reader.element(self.window) else {
            return false;
        };
        self.reader
            .all(&root, TreeScope_Descendants, UIA_ListItemControlTypeId)
            .iter()
            .any(seen)
    }

    /// The list beside the tree, once it no longer grows.
    fn list(&self) -> Option<(HWND, IUIAutomationElement)> {
        let list = self.list_window(SETTLES_WITHIN)?;
        Some((list, self.reader.element(list)?))
    }

    /// Every page of a filled list, from its first row to its last. A page
    /// overlaps the one before it by a row, so no row falls between pictures.
    fn whole_list(&self) -> Result<Vec<Picture>, Miss> {
        let (list_hwnd, list) = self.list().ok_or(Miss::NoView)?;
        let total = ask(list_hwnd, LVM_GETITEMCOUNT, 0, 0).ok_or(Miss::NoView)?;
        if total == 0 {
            return Err(Miss::NoView);
        }
        let rows = self
            .reader
            .all(&list, TreeScope_Descendants, UIA_ListItemControlTypeId);
        if rows.is_empty() {
            return Err(Miss::NoView);
        }
        if let Some(scroll) = pattern::<IUIAutomationScrollPattern>(&list, UIA_ScrollPatternId) {
            let _ = unsafe { scroll.SetScrollPercent(-1.0, 0.0) };
        } else {
            scroll_into_view(&rows[0]);
        }
        sleep(DRAWN);
        let mut pictures = Vec::new();
        let mut previous = None;
        let mut finished = false;
        while pictures.len() < MAX_PAGES {
            if ask(list_hwnd, LVM_GETITEMCOUNT, 0, 0) != Some(total) {
                return Err(Miss::NoView);
            }
            let viewport = bounds(list_hwnd).ok_or(Miss::NoView)?;
            let visible: Vec<usize> = rows
                .iter()
                .enumerate()
                .filter_map(|(index, row)| row_in_view(row, viewport).then_some(index))
                .collect();
            if visible.is_empty() {
                return Err(Miss::NoView);
            }
            let last = *visible.iter().max().unwrap_or(&0);
            if previous.is_some_and(|previous| last <= previous) {
                break;
            }
            pictures.push(self.shoot()?);
            previous = Some(last);
            if last + 1 >= rows.len() {
                finished = true;
                break;
            }
            let Some(target) = next_page_target(last, visible.len(), rows.len()) else {
                finished = true;
                break;
            };
            let row = rows.get(target).ok_or(Miss::NoView)?;
            scroll_into_view(row);
            sleep(DRAWN);
        }
        if pictures.is_empty() {
            return Err(Miss::NoRow);
        }
        if !finished {
            for picture in &mut pictures {
                picture.partial = true;
            }
        }
        Ok(pictures)
    }

    /// The whole list, a page at a time.
    fn listing(&self, fit: &[usize], empty: bool) -> Result<Vec<Picture>, Miss> {
        let Some((window, list)) = self.list() else {
            // Not read, or without rows: the two look the same.
            return if empty {
                Ok(vec![self.shoot()?])
            } else {
                Err(Miss::NoView)
            };
        };
        widen(window, fit);
        let rows = self
            .reader
            .all(&list, TreeScope_Children, UIA_ListItemControlTypeId);
        self.walk(&list, rows, true)
    }

    fn rows(&self, rows: &[Row], fit: &[usize], hide: &[usize]) -> Result<Vec<Picture>, Miss> {
        let (window, list) = self.list().ok_or(Miss::NoView)?;
        widen(window, fit);
        for column in hide {
            ask(window, LVM_SETCOLUMNWIDTH, *column, 0);
            if ask(window, LVM_GETCOLUMNWIDTH, *column, 0) != Some(0) {
                return Err(Miss::Names);
            }
        }
        let found: Vec<IUIAutomationElement> = rows
            .iter()
            .filter_map(|row| self.reader.row(&list, &self.reader.name(*row)?))
            .collect();
        // Policies are all there or it is not the list it should be.
        let policies = rows.iter().all(|row| matches!(row, Row::Policy(_)));
        if policies && found.len() != rows.len() {
            return Err(Miss::NoRow);
        }
        self.walk(&list, found, false)
    }

    /// Pictures until each row was seen in one. `paged` when the rows follow
    /// one another: then the last of the next page is moved to, which comes to
    /// the lower end.
    fn walk(
        &self,
        list: &IUIAutomationElement,
        mut left: Vec<IUIAutomationElement>,
        paged: bool,
    ) -> Result<Vec<Picture>, Miss> {
        if left.is_empty() {
            return Err(Miss::NoRow);
        }
        let mut pictures = Vec::new();
        let mut page = 1;
        while !left.is_empty() && pictures.len() < MAX_PER_ITEM {
            let next = &left[page.min(left.len()) - 1];
            show(next, Some(list))?;
            if !seen(next) {
                return Err(Miss::NoRow);
            }
            let names = self.shows_names(list);
            pictures.push(Picture {
                names,
                ..self.shoot()?
            });
            let before = left.len();
            left.retain(|row| !seen(row));
            if paged {
                page = (before - left.len()).max(1);
            }
        }
        for picture in &mut pictures {
            picture.partial = !left.is_empty();
        }
        Ok(pictures)
    }

    /// Whether a policy in the picture names an account or a share.
    fn shows_names(&self, list: &IUIAutomationElement) -> bool {
        let shown = |row: Row| {
            let row = self.reader.row(list, &self.reader.name(row)?)?;
            // What cannot be read may be a name.
            seen(&row).then(|| self.reader.value(&row))
        };
        let renamed = [
            (RENAME_ADMINISTRATOR, "Administrator"),
            (RENAME_GUEST, "Guest"),
        ]
        .into_iter()
        .any(|(row, usual)| shown(row).is_some_and(|value| value.as_deref() != Some(usual)));
        let nothing = |value: String| {
            let words = NOT_DEFINED
                .into_iter()
                .filter_map(|row| self.reader.name(row));
            value.trim().is_empty() || words.into_iter().any(|word| word == value)
        };
        renamed || shown(OPEN_SHARES).is_some_and(|value| !value.is_some_and(nothing))
    }

    fn sheet(&self, sheet: HWND) -> Result<Picture, Miss> {
        // An error message is a dialog too, but has no pages.
        child(sheet, "SysTabControl32").ok_or(Miss::NoView)?;
        let members = child(sheet, "SysListView32").ok_or(Miss::NoView)?;
        let partial =
            ask(members, LVM_GETITEMCOUNT, 0, 0) > ask(members, LVM_GETCOUNTPERPAGE, 0, 0);
        let taken = picture(sheet)?;
        self.only(&[sheet, self.window])?;
        Ok(Picture { partial, ..taken })
    }

    fn properties(&self, row: Row) -> Result<Picture, Miss> {
        let (window, list) = self.list().ok_or(Miss::NoView)?;
        let name = self.reader.name(row).ok_or(Miss::NoRow)?;
        let row = self.reader.row(&list, &name).ok_or(Miss::NoRow)?;
        show(&row, Some(&list))?;
        // The Enter key opens the properties of the selected row; invoking the
        // row does nothing here.
        for (message, flags) in [(WM_KEYDOWN, 0x001c_0001), (WM_KEYUP, 0xc01c_0001)] {
            let key = WPARAM(VK_RETURN.0.into());
            unsafe { PostMessageW(Some(window), message, key, LPARAM(flags)) }
                .map_err(|_| Miss::NoView)?;
        }
        let sheet = self.wait_for(DIALOG)?;
        sleep(DRAWN);
        let taken = self.sheet(sheet);
        // Closed as with its cross: nothing is applied.
        let _ = unsafe { PostMessageW(Some(sheet), WM_CLOSE, WPARAM(0), LPARAM(0)) };
        let since = Instant::now();
        while self.alone().is_err() && since.elapsed() < SETTLES_WITHIN {
            sleep(STEP);
        }
        taken
    }
}

impl Drop for Console<'_> {
    fn drop(&mut self) {
        self.watch.over.store(true, Ordering::Relaxed);
        if !self.window.0.is_null()
            && (self.external || (self.shell && class_of(self.window) == TERMINAL_HOST))
        {
            let _ = unsafe { PostMessageW(Some(self.window), WM_CLOSE, WPARAM(0), LPARAM(0)) };
            let since = Instant::now();
            while since.elapsed() < SETTLES_WITHIN && top_level_windows().contains(&self.window) {
                sleep(STEP);
            }
        }
        // The job ends what the program may have started.
        self.process.end();
    }
}

fn widen(list: HWND, columns: &[usize]) {
    for column in columns {
        ask(list, LVM_SETCOLUMNWIDTH, *column, LVSCW_AUTOSIZE);
    }
}

fn scroll_into_view(row: &IUIAutomationElement) {
    if let Some(scroll) = pattern::<IUIAutomationScrollItemPattern>(row, UIA_ScrollItemPatternId) {
        let _ = unsafe { scroll.ScrollIntoView() };
    }
}

/// Whether the row's rectangle lies within the visible part of its list.
fn row_in_view(row: &IUIAutomationElement, view: RECT) -> bool {
    let Ok(rect) = (unsafe { row.CurrentBoundingRectangle() }) else {
        return false;
    };
    rect.right > rect.left
        && rect.bottom > rect.top
        && rect.bottom > view.top
        && rect.top < view.bottom
        && rect.right > view.left
        && rect.left < view.right
}

/// The item to scroll to for the next page. Moving one row short of the
/// visible count keeps a row of overlap and still advances a whole page.
fn next_page_target(last_visible: usize, visible: usize, total: usize) -> Option<usize> {
    if total == 0 || last_visible + 1 >= total {
        return None;
    }
    let step = visible.saturating_sub(1).max(1);
    Some((last_visible + step).min(total - 1))
}

/// Vertical scroll percent that moves the row to the middle of the visible
/// list. `None` when the list does not scroll or the row is already centered.
fn center_percent(row: RECT, view: RECT, current: f64, view_size: f64) -> Option<f64> {
    let height = f64::from(view.bottom - view.top);
    if height <= 0.0 || current < 0.0 || view_size <= 0.0 || view_size >= 100.0 {
        return None;
    }
    let row_center = (f64::from(row.top) + f64::from(row.bottom)) / 2.0;
    let view_center = (f64::from(view.top) + f64::from(view.bottom)) / 2.0;
    let distance = row_center - view_center;
    if distance.abs() < 1.0 {
        return None;
    }
    Some((current + distance * view_size / height).clamp(0.0, 100.0))
}

fn center_row(row: &IUIAutomationElement, container: &IUIAutomationElement) {
    let Some(scroll) = pattern::<IUIAutomationScrollPattern>(container, UIA_ScrollPatternId) else {
        return;
    };
    let Ok(row_rect) = (unsafe { row.CurrentBoundingRectangle() }) else {
        return;
    };
    let Ok(view) = (unsafe { container.CurrentBoundingRectangle() }) else {
        return;
    };
    let Ok(current) = (unsafe { scroll.CurrentVerticalScrollPercent() }) else {
        return;
    };
    let Ok(view_size) = (unsafe { scroll.CurrentVerticalViewSize() }) else {
        return;
    };
    if let Some(percent) = center_percent(row_rect, view, current, view_size) {
        let _ = unsafe { scroll.SetScrollPercent(-1.0, percent) };
    }
}

fn show(row: &IUIAutomationElement, container: Option<&IUIAutomationElement>) -> Result<(), Miss> {
    scroll_into_view(row);
    let item = pattern::<IUIAutomationSelectionItemPattern>(row, UIA_SelectionItemPatternId)
        .ok_or(Miss::NoRow)?;
    unsafe { item.Select() }.map_err(|_| Miss::NoRow)?;
    if let Some(container) = container {
        center_row(row, container);
    }
    sleep(DRAWN);
    Ok(())
}

// ---- the picture -------------------------------------------------------------

struct Canvas {
    dc: HDC,
    bitmap: HBITMAP,
    bits: *const u8,
}

impl Canvas {
    fn new(width: i32, height: i32) -> Option<Self> {
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width,
                // Top row first.
                biHeight: -height,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        unsafe {
            let dc = CreateCompatibleDC(None);
            if dc.is_invalid() {
                return None;
            }
            let mut bits = std::ptr::null_mut();
            let bitmap = CreateDIBSection(Some(dc), &info, DIB_RGB_COLORS, &mut bits, None, 0);
            match bitmap {
                Ok(bitmap) if !bits.is_null() => {
                    SelectObject(dc, bitmap.into());
                    Some(Self {
                        dc,
                        bitmap,
                        bits: bits.cast(),
                    })
                }
                _ => {
                    let _ = DeleteDC(dc);
                    None
                }
            }
        }
    }
}

impl Drop for Canvas {
    fn drop(&mut self) {
        unsafe {
            let _ = DeleteDC(self.dc);
            let _ = DeleteObject(self.bitmap.into());
        }
    }
}

/// The window as it draws itself, whatever lies over it, without the
/// invisible border Windows counts to its size.
fn picture(window: HWND) -> Result<Picture, Miss> {
    picture_focus(window, None)
}

fn picture_focus(window: HWND, focus: Option<RECT>) -> Result<Picture, Miss> {
    let whole = bounds(window).ok_or(Miss::NoView)?;
    let own = as_window(window, || bounds(window)).ok_or(Miss::NoView)?;
    let (width, height) = (own.right - own.left, own.bottom - own.top);
    if !(1..=8000).contains(&width) || !(1..=8000).contains(&height) {
        return Err(Miss::NoView);
    }
    let canvas = Canvas::new(width, height).ok_or(Miss::Blank)?;
    let size = width as usize * height as usize * 4;
    let mut tries = 0;
    let pixels = loop {
        tries += 1;
        let pixels = unsafe {
            // The tabs of a dialog are missing from what it last drew; a console
            // surface is what the console host last drew.
            let how = if class_of(window) == CONSOLE {
                let all = RDW_INVALIDATE | RDW_FRAME | RDW_ALLCHILDREN | RDW_UPDATENOW;
                let _ = RedrawWindow(Some(window), None, None, all);
                sleep(DRAWN);
                LAST_DRAWN
            } else if class_of(window) == TERMINAL || class_of(window) == TERMINAL_HOST {
                LAST_DRAWN
            } else {
                REDRAWN
            };
            let drawn = as_window(window, || PrintWindow(window, canvas.dc, how));
            if !drawn.as_bool() {
                return Err(Miss::Blank);
            }
            let _ = GdiFlush();
            std::slice::from_raw_parts(canvas.bits, size)
        };
        // A console draws its menu and buttons when it has nothing else to do.
        let undrawn = |bar: &HWND| {
            bounds(*bar).is_some_and(|bar| {
                let within = RECT {
                    left: bar.left - whole.left,
                    top: bar.top - whole.top,
                    right: bar.right - whole.left,
                    bottom: bar.bottom - whole.top,
                };
                let area = scaled(within, whole, (width, height));
                fits(area, width, height) && blank(&crop(pixels, width as usize, area).0)
            })
        };
        if tries == DRAW_TRIES || !inside(window, "ToolbarWindow32").iter().any(undrawn) {
            break pixels;
        }
    };
    let mut frame = RECT::default();
    let framed = unsafe {
        DwmGetWindowAttribute(
            window,
            DWMWA_EXTENDED_FRAME_BOUNDS,
            (&raw mut frame).cast(),
            size_of::<RECT>() as u32,
        )
    }
    .is_ok();
    let area = scaled(
        visible(whole, framed.then_some(frame)),
        whole,
        (width, height),
    );
    let (mut rgb, mut size) = crop(pixels, width as usize, area);
    if let Some(rect) = focus {
        let relative = RECT {
            left: rect.left - whole.left,
            top: rect.top - whole.top,
            right: rect.right - whole.left,
            bottom: rect.bottom - whole.top,
        };
        let target = scaled(relative, whole, (width, height));
        let height = size.1 as i32;
        let top = (target.top - 56 - area.top)
            .max(0)
            .min((height - 160).max(0));
        let bottom = (target.bottom + 56 - area.top).min(height);
        let focus_px = RECT {
            left: 0,
            top,
            right: size.0 as i32,
            bottom: (top + 160).max(bottom).min(height),
        };
        if focus_px.bottom > focus_px.top {
            let (cropped, cropped_size) = crop(&rgb, size.0, focus_px);
            rgb = cropped;
            size = cropped_size;
        }
    }
    if blank(&rgb) {
        return Err(Miss::Blank);
    }
    let png = encode(size.0 as u32, size.1 as u32, png::ColorType::Rgb, &rgb).ok_or(Miss::Blank)?;
    Ok(Picture {
        png,
        names: false,
        partial: false,
    })
}

/// The part to keep, in the picture's own coordinates: the frame that is seen
/// when Windows knows it and it lies within the window.
fn visible(whole: RECT, frame: Option<RECT>) -> RECT {
    let within = |frame: &RECT| {
        frame.left >= whole.left
            && frame.top >= whole.top
            && frame.right <= whole.right
            && frame.bottom <= whole.bottom
            && frame.right > frame.left
            && frame.bottom > frame.top
    };
    let kept = frame.filter(within).unwrap_or(whole);
    RECT {
        left: kept.left - whole.left,
        top: kept.top - whole.top,
        right: kept.right - whole.left,
        bottom: kept.bottom - whole.top,
    }
}

/// From real pixels to those the window draws in: Windows enlarges the windows
/// of programs that do not know the scale of the screen.
fn scaled(area: RECT, whole: RECT, own: (i32, i32)) -> RECT {
    let (width, height) = (whole.right - whole.left, whole.bottom - whole.top);
    let up = |value: i32, to: i32, from: i32| (value * to + from - 1) / from.max(1);
    RECT {
        left: up(area.left, own.0, width),
        top: up(area.top, own.1, height),
        right: area.right * own.0 / width.max(1),
        bottom: area.bottom * own.1 / height.max(1),
    }
}

fn fits(area: RECT, width: i32, height: i32) -> bool {
    area.left >= 0
        && area.top >= 0
        && area.right <= width
        && area.bottom <= height
        && area.left < area.right
        && area.top < area.bottom
}

/// BGRA rows to RGB.
fn crop(pixels: &[u8], width: usize, area: RECT) -> (Vec<u8>, (usize, usize)) {
    let (left, right) = (area.left as usize, area.right as usize);
    let (top, bottom) = (area.top as usize, area.bottom as usize);
    let mut rgb = Vec::with_capacity((right - left) * (bottom - top) * 3);
    for row in pixels.chunks_exact(width * 4).take(bottom).skip(top) {
        for pixel in row[left * 4..right * 4].as_chunks::<4>().0 {
            rgb.extend([pixel[2], pixel[1], pixel[0]]);
        }
    }
    (rgb, (right - left, bottom - top))
}

/// One color all over: the session is locked, or nothing was drawn.
fn blank(rgb: &[u8]) -> bool {
    let pixels = rgb.as_chunks::<3>().0;
    pixels
        .first()
        .is_none_or(|first| pixels.iter().all(|pixel| pixel == first))
}

#[cfg(test)]
mod tests {
    use super::*;

    const fn area(left: i32, top: i32, right: i32, bottom: i32) -> RECT {
        RECT {
            left,
            top,
            right,
            bottom,
        }
    }

    #[test]
    fn the_unseen_border_is_cut_off_only_where_it_makes_sense() {
        let whole = area(100, 100, 200, 180);
        assert_eq!(
            visible(whole, Some(area(108, 100, 192, 172))),
            area(8, 0, 92, 72)
        );
        for frame in [
            None,
            Some(area(0, 0, 300, 300)),
            Some(area(150, 150, 150, 160)),
        ] {
            assert_eq!(visible(whole, frame), area(0, 0, 100, 80));
        }
    }

    #[test]
    fn a_window_enlarged_by_windows_is_cut_in_its_own_pixels() {
        let whole = area(0, 0, 150, 90);
        assert_eq!(
            scaled(area(11, 0, 139, 79), whole, (100, 60)),
            area(8, 0, 92, 52)
        );
        assert_eq!(scaled(area(0, 0, 150, 90), whole, (150, 90)), whole);
    }

    #[test]
    fn a_cropped_picture_keeps_its_colors_and_one_color_is_no_picture() {
        // Three by two, BGRA.
        let pixels: Vec<u8> = (0..6u8).flat_map(|n| [n, n + 10, n + 20, 0]).collect();
        let (rgb, size) = crop(&pixels, 3, area(1, 1, 3, 2));
        assert_eq!(size, (2, 1));
        assert_eq!(rgb, [24, 14, 4, 25, 15, 5]);
        assert!(!blank(&rgb));
        assert!(blank(&[7, 7, 7, 7, 7, 7]));
        assert!(blank(&[]));
    }

    #[test]
    fn code_the_user_chose_is_not_loaded() {
        for name in ["COR_PROFILER", "cor_enable_profiling", "CORECLR_PROFILER"] {
            assert!(loads_code(name), "{name}");
        }
        assert!(!loads_code("SystemRoot") && !loads_code("CORPORATE"));
    }

    #[test]
    fn a_program_ends_when_stopped() {
        let stop = Arc::new(AtomicBool::new(false));
        let watch = Watch::start(Job::new().unwrap(), stop.clone());
        let mut child = Command::new(system_file("cmd.exe"))
            .args(["/d", "/c", "ping -n 60 127.0.0.1 >nul"])
            .creation_flags(0x0800_0000)
            .spawn()
            .unwrap();
        let handle = HANDLE(child.as_raw_handle());
        unsafe { AssignProcessToJobObject(watch.job.0, handle) }.unwrap();
        assert!(!watch.job.processes().is_empty());
        stop.store(true, Ordering::Relaxed);
        let since = Instant::now();
        while child.try_wait().unwrap().is_none() {
            assert!(since.elapsed() < Duration::from_secs(20));
            sleep(STEP);
        }
    }

    #[test]
    fn names_come_from_windows() {
        let administrators = group_name(544).unwrap();
        assert!(!administrators.is_empty());
        assert!(privilege_name("SeRemoteShutdownPrivilege").is_some());
        assert!(privilege_name("SeNoSuchPrivilege").is_none());
        assert!(service_name("EventLog").is_some());
        assert!(service_name("GoodGoodNoSuchService").is_none());
    }

    #[test]
    fn the_visible_console_span_stays_in_the_buffer() {
        assert_eq!(visible_span(80, 25, 0, 3, 79, 20), Some((0, 3, 80, 20)));
        assert_eq!(visible_span(80, 25, -1, -2, 90, 40), Some((0, 0, 80, 24)));
        assert_eq!(visible_span(80, 25, 70, 5, 60, 3), Some((70, 5, 1, 5)));
        assert_eq!(visible_span(0, 25, 0, 0, 0, 0), None);
    }

    #[test]
    fn each_fixed_drive_needs_its_own_file_system_line() {
        let drives = ['C', 'D'];
        let good =
            "Microsoft Windows\n[C:]\nFile System Name : NTFS\n[D:]\nFile System Name : ReFS\n";
        assert!(expected(Expect::Volumes, &drives, good));
        let denied = "[C:]\nAccess is denied.\n[D:]\nFile System Name : NTFS\n";
        assert!(!expected(Expect::Volumes, &drives, denied));
        let one = "[C:]\nFile System Name : NTFS\n";
        assert!(!expected(Expect::Volumes, &drives, one));
        assert!(!expected(Expect::Volumes, &[], good));
        let echoed = "echo [C:] & fsutil [D:]\n[C:]\nFile System Name : NTFS\n[D:]\nFile System Name : FAT32\n";
        assert!(expected(Expect::Volumes, &drives, echoed));
        // Console text arrives as UTF-16 already; the localized label keeps the
        // ASCII file system name on the same line.
        let korean = "[C:]\r\n파일 시스템 이름: NTFS\r\n[D:]\r\n파일 시스템 이름: NTFS\r\n";
        assert!(expected(Expect::Volumes, &drives, korean));
        // An echoed command line names every pattern but does not stand for a
        // drive whose file system line is missing.
        let wrapped = "C:\\> ... findstr.exe /i\n\"NTFS ReFS FAT UDF\"\n[C:]\n파일 시스템 이름: NTFS\n[D:]\n액세스가 거부되었습니다.\n";
        assert!(!expected(Expect::Volumes, &drives, wrapped));
    }

    #[test]
    fn updates_need_a_hotfix_identifier() {
        let table = "HotFixID Description InstalledOn\n-------- ----------- -----------\nKB5063878 Security Update 2026-12-01";
        assert!(expected(Expect::Updates, &[], table));
        assert!(!expected(
            Expect::Updates,
            &[],
            "Get-HotFix : The term 'Get-HotFix' is not recognized"
        ));
        // An echoed command line with encoded text is not a hotfix row.
        assert!(!expected(
            Expect::Updates,
            &[],
            "powershell.exe -EncodedCommand A0KB123456"
        ));
        assert!(has_hotfix("KB12345"));
        assert!(!has_hotfix("KB12") && !has_hotfix("KBA12345"));
    }

    #[test]
    fn console_commands_are_built_from_system_tools() {
        let volumes = shell_command(Shell::Volumes, &['C', 'D']).unwrap();
        assert!(volumes.contains("fsutil.exe"));
        assert!(volumes.contains("findstr.exe"));
        assert!(volumes.contains("volumeinfo C:"));
        assert!(volumes.contains("volumeinfo D:"));
        assert!(volumes.contains("[D:]"));
        assert!(shell_command(Shell::Volumes, &[]).is_none());
        let updates = shell_command(Shell::Updates, &[]).unwrap();
        assert!(updates.contains("powershell.exe"));
        assert!(updates.contains("-EncodedCommand"));
        for shell in [
            Shell::Antivirus,
            Shell::Autorun,
            Shell::ServicesReview,
            Shell::Messengers,
            Shell::AutoLogon,
        ] {
            let command = shell_command(shell, &[]).unwrap();
            assert!(command.contains("powershell.exe"));
            assert!(command.contains("-EncodedCommand"));
        }
        assert_eq!(encode_utf16_base64("A"), "QQA=");
    }

    #[test]
    fn antivirus_and_autorun_lines_are_checked() {
        let status = "Product: Microsoft Defender Antivirus  State: 0x41000\nDefender Enabled: True\nRealTimeProtectionEnabled: True\nAntivirusSignatureVersion: 1.2.3\nAntivirusSignatureLastUpdated: 2026-12-15\nAntivirusSignatureAge: 0";
        assert!(expected(Expect::AntivirusUpdates, &[], status));
        assert!(expected(Expect::AntivirusRealtime, &[], status));
        assert!(!expected(
            Expect::AntivirusUpdates,
            &[],
            "Product: Windows Defender\nRealTimeProtectionEnabled: True"
        ));
        assert!(!expected(
            Expect::AntivirusRealtime,
            &[],
            "Product: Windows Defender\nAntivirusSignatureVersion: 1.2.3\nAntivirusSignatureAge: 0"
        ));
        let autorun = "HKLM NoDriveTypeAutoRun: 145 (0x91)\nHKCU NoDriveTypeAutoRun: (not set)\nHKCU DisableAutoplay: 1";
        assert!(expected(Expect::Autorun, &[], autorun));
        assert!(!expected(
            Expect::Autorun,
            &[],
            "HKLM NoDriveTypeAutoRun: 145 (0x91)"
        ));
    }

    #[test]
    fn pages_and_centering_move_by_the_visible_rows() {
        assert_eq!(next_page_target(14, 15, 31), Some(28));
        assert_eq!(next_page_target(28, 15, 31), Some(30));
        assert_eq!(next_page_target(30, 15, 31), None);
        assert_eq!(next_page_target(0, 1, 3), Some(1));
        assert_eq!(next_page_target(0, 1, 1), None);

        let view = area(0, 100, 800, 600);
        // View center is 350, height 500. Half the content is visible.
        assert_eq!(
            center_percent(area(0, 440, 200, 460), view, 40.0, 50.0),
            Some(50.0)
        );
        assert_eq!(
            center_percent(area(0, 240, 200, 260), view, 40.0, 50.0),
            Some(30.0)
        );
        assert_eq!(
            center_percent(area(0, 590, 200, 610), view, 95.0, 50.0),
            Some(100.0)
        );
        assert_eq!(
            center_percent(area(0, 340, 200, 360), view, 40.0, 50.0),
            None
        );
        assert_eq!(
            center_percent(area(0, 440, 200, 460), view, -1.0, 50.0),
            None
        );
        assert_eq!(
            center_percent(area(0, 440, 200, 460), view, 40.0, 100.0),
            None
        );
        assert_eq!(
            center_percent(area(0, 440, 200, 460), area(0, 100, 800, 100), 40.0, 50.0),
            None
        );
    }

    #[test]
    fn a_setting_is_found_by_its_words_in_any_language() {
        let words = [
            "Empty Temporary Internet Files folder when browser is closed",
            "브라우저를 닫을 때 임시 인터넷 파일 폴더 비우기",
            "一時インターネット ファイルのフォルダーを空にする",
            "Ordner „Temporäre Internetdateien“ beim Schließen des Browsers leeren",
            "Vaciar la carpeta Archivos temporales de Internet al cerrar el explorador",
            "Vider le dossier Fichiers Internet temporaires à la fermeture du navigateur",
            "Очищать папку временных файлов Интернета при закрытии обозревателя",
        ];
        for word in words {
            assert!(
                names_setting(
                    word,
                    &[
                        "temporary internet files",
                        "임시 인터넷 파일",
                        "一時インターネット",
                        "internetdateien",
                        "temporales de internet",
                        "internet temporaires",
                        "файлов интернета"
                    ]
                ),
                "{word}"
            );
        }
        assert!(!names_setting("Use TLS 1.2", &["temporary internet files"]));
    }

    #[test]
    fn shell_environment_drops_code_loading_variables() {
        let user_modules = r"C:\Users\attacker\Documents\WindowsPowerShell\Modules";
        let vars = [
            (OsString::from("COR_PROFILER"), OsString::from("x")),
            (OsString::from("DOTNET_STARTUP_HOOKS"), OsString::from("y")),
            (OsString::from("__COMPAT_LAYER"), OsString::from("old")),
            (OsString::from("KEEP"), OsString::from("1")),
            (OsString::from("PSModulePath"), OsString::from(user_modules)),
            (OsString::from("psmodulepath"), OsString::from("ignored")),
        ];
        let block = shell_environment(vars);
        let text = String::from_utf16_lossy(&block);
        assert!(!text.contains("COR_PROFILER"));
        assert!(!text.contains("DOTNET_STARTUP_HOOKS"));
        assert!(text.contains("KEEP=1"));
        assert!(text.contains("__COMPAT_LAYER=RunAsInvoker"));
        assert!(!text.contains("old"));
        assert!(!text.contains(user_modules));
        assert!(!text.contains("ignored"));
        let modules: Vec<&str> = text
            .split('\0')
            .filter(|entry| {
                entry
                    .get(..13)
                    .is_some_and(|name| name.eq_ignore_ascii_case("PSModulePath="))
            })
            .collect();
        assert_eq!(modules.len(), 1);
        assert_eq!(
            &modules[0][13..],
            system_powershell_module_path().to_string_lossy()
        );
        let system_modules = system_file(r"WindowsPowerShell\v1.0\Modules")
            .to_string_lossy()
            .into_owned();
        assert!(modules[0][13..].contains(&system_modules));
        if let Ok(raw) =
            unsafe { SHGetKnownFolderPath(&FOLDERID_ProgramFiles, KF_FLAG_DEFAULT, None) }
        {
            let program_files = unsafe { raw.to_string() };
            unsafe { CoTaskMemFree(Some(raw.0.cast())) };
            if let Ok(program_files) = program_files {
                let expected = Path::new(&program_files)
                    .join(r"WindowsPowerShell\Modules")
                    .to_string_lossy()
                    .into_owned();
                assert!(modules[0].contains(&expected));
            }
        }
        assert!(block.ends_with(&[0, 0]));
    }
}
