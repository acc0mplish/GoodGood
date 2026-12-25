//! The Win32 reads of the security checks. Nothing here judges or writes.

use std::ffi::c_void;
use std::os::windows::fs::MetadataExt;
use std::ptr::null_mut;

use windows::Win32::Foundation::{
    CloseHandle, ERROR_NO_MORE_ITEMS, ERROR_SUCCESS, HANDLE, HLOCAL, LocalFree,
};
use windows::Win32::NetworkManagement::WindowsFirewall::{
    INetFwPolicy2, NET_FW_PROFILE_TYPE2, NET_FW_PROFILE2_DOMAIN, NET_FW_PROFILE2_PRIVATE,
    NET_FW_PROFILE2_PUBLIC, NetFwPolicy2,
};
use windows::Win32::Security::Authentication::Identity::{
    LSA_ENUMERATION_INFORMATION, LSA_HANDLE, LSA_OBJECT_ATTRIBUTES, LSA_UNICODE_STRING, LsaClose,
    LsaEnumerateAccountsWithUserRight, LsaFreeMemory, LsaNtStatusToWinError, LsaOpenPolicy,
    LsaQueryDomainInformationPolicy, POLICY_DOMAIN_KERBEROS_TICKET_INFO, POLICY_LOOKUP_NAMES,
    POLICY_VIEW_LOCAL_INFORMATION, PolicyDomainKerberosTicketInformation,
};
use windows::Win32::Security::Authorization::{
    ConvertSidToStringSidW, GetNamedSecurityInfoW, SE_FILE_OBJECT,
};
use windows::Win32::Security::{
    ACCESS_ALLOWED_ACE, ACE_HEADER, ACL, DACL_SECURITY_INFORMATION, GetAce, GetTokenInformation,
    PSECURITY_DESCRIPTOR, PSID, TOKEN_QUERY, TOKEN_USER, TokenUser,
};
use windows::Win32::Storage::FileSystem::{GetDriveTypeW, GetLogicalDrives, GetVolumeInformationW};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize,
};
use windows::Win32::System::Environment::ExpandEnvironmentStringsW;
use windows::Win32::System::Registry::{HKEY, KEY_READ, RegCloseKey, RegEnumValueW, RegOpenKeyExW};
use windows::Win32::System::SecurityCenter::{
    IWSCProductList, WSC_SECURITY_PRODUCT_OUT_OF_DATE, WSC_SECURITY_PRODUCT_STATE_EXPIRED,
    WSC_SECURITY_PRODUCT_STATE_OFF, WSC_SECURITY_PRODUCT_STATE_ON,
    WSC_SECURITY_PRODUCT_STATE_SNOOZED, WSC_SECURITY_PRODUCT_UP_TO_DATE, WSC_SECURITY_PROVIDER,
    WSCProductList,
};
use windows::Win32::System::SystemInformation::GetSystemWindowsDirectoryW;
use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
use windows::core::{PCWSTR, PWSTR};

use super::super::super::registry::{self, Read};
use crate::util::{from_wide, wide};

const DRIVE_FIXED: u32 = 3;
const PROFILE_LIST: &str = r"SOFTWARE\Microsoft\Windows NT\CurrentVersion\ProfileList";

/// Win32 code of a failed call, unwrapped from its HRESULT.
fn code(error: &windows::core::Error) -> u32 {
    let result = error.code().0 as u32;
    if result & 0xffff_0000 == 0x8007_0000 {
        result & 0xffff
    } else {
        result
    }
}

fn io_code(error: &std::io::Error) -> u32 {
    error.raw_os_error().unwrap_or(0) as u32
}

// Access control lists.

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Ace {
    pub sid: String,
    pub mask: u32,
    /// Applies to children only, not to the object itself.
    pub inherit_only: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct Dacl {
    /// No list at all: everyone has full access.
    pub null: bool,
    pub allow: Vec<Ace>,
    /// Holds an entry type this code does not interpret.
    pub unknown: bool,
}

pub(super) fn dacl(path: &str) -> Result<Dacl, u32> {
    let path = wide(path);
    let mut acl: *mut ACL = null_mut();
    let mut descriptor = PSECURITY_DESCRIPTOR::default();
    let result = unsafe {
        GetNamedSecurityInfoW(
            PCWSTR(path.as_ptr()),
            SE_FILE_OBJECT,
            DACL_SECURITY_INFORMATION,
            None,
            None,
            Some(&mut acl),
            None,
            &mut descriptor,
        )
    };
    if result != ERROR_SUCCESS {
        return Err(result.0);
    }
    // `acl` points into `descriptor`, which is freed after the walk.
    let dacl = unsafe { entries(acl) };
    unsafe {
        LocalFree(Some(HLOCAL(descriptor.0)));
    }
    dacl
}

unsafe fn entries(acl: *const ACL) -> Result<Dacl, u32> {
    let mut dacl = Dacl::default();
    if acl.is_null() {
        dacl.null = true;
        return Ok(dacl);
    }
    for index in 0..u32::from(unsafe { (*acl).AceCount }) {
        let mut pointer: *mut c_void = null_mut();
        unsafe { GetAce(acl, index, &mut pointer) }.map_err(|error| code(&error))?;
        let header = unsafe { &*pointer.cast::<ACE_HEADER>() };
        match header.AceType {
            // Allowed and allowed-callback share this layout.
            0 | 9 if usize::from(header.AceSize) >= size_of::<ACCESS_ALLOWED_ACE>() => {
                let ace = pointer.cast::<ACCESS_ALLOWED_ACE>();
                let sid = unsafe { &raw mut (*ace).SidStart };
                dacl.allow.push(Ace {
                    sid: sid_string(PSID(sid.cast()))?,
                    mask: unsafe { (*ace).Mask },
                    inherit_only: header.AceFlags & 0x08 != 0,
                });
            }
            // Denials only narrow access.
            1 | 6 | 10 | 12 => {}
            _ => dacl.unknown = true,
        }
    }
    Ok(dacl)
}

fn sid_string(sid: PSID) -> Result<String, u32> {
    let mut text = PWSTR::null();
    unsafe { ConvertSidToStringSidW(sid, &mut text) }.map_err(|error| code(&error))?;
    let value = unsafe { String::from_utf16_lossy(text.as_wide()) };
    unsafe {
        LocalFree(Some(HLOCAL(text.0.cast())));
    }
    Ok(value)
}

// The account running the check and the others on this machine.

pub(super) fn current_sid() -> Option<String> {
    let mut token = HANDLE::default();
    unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) }.ok()?;
    // TOKEN_USER holds a pointer, so the buffer must be aligned for one.
    let mut buffer = [0u64; 32];
    let mut length = 0u32;
    let read = unsafe {
        GetTokenInformation(
            token,
            TokenUser,
            Some(buffer.as_mut_ptr().cast()),
            size_of_val(&buffer) as u32,
            &mut length,
        )
    };
    unsafe {
        let _ = CloseHandle(token);
    }
    read.ok()?;
    let user = unsafe { &*buffer.as_ptr().cast::<TOKEN_USER>() };
    sid_string(user.User.Sid).ok()
}

/// SIDs that have a profile here: local and domain (S-1-5-21) and Microsoft
/// Entra (S-1-12-1) accounts.
pub(super) fn profile_sids() -> Option<Vec<String>> {
    match registry::subkeys(PROFILE_LIST) {
        Read::Value(names) => Some(
            names
                .into_iter()
                .filter(|name| name.starts_with("S-1-5-21-") || name.starts_with("S-1-12-1-"))
                .collect(),
        ),
        _ => None,
    }
}

// Local security authority.

struct Policy(LSA_HANDLE);

impl Drop for Policy {
    fn drop(&mut self) {
        unsafe {
            let _ = LsaClose(self.0);
        }
    }
}

fn open_policy() -> Result<Policy, u32> {
    let attributes = LSA_OBJECT_ATTRIBUTES {
        Length: size_of::<LSA_OBJECT_ATTRIBUTES>() as u32,
        ..Default::default()
    };
    let mut handle = LSA_HANDLE::default();
    let status = unsafe {
        LsaOpenPolicy(
            None,
            &attributes,
            (POLICY_VIEW_LOCAL_INFORMATION | POLICY_LOOKUP_NAMES) as u32,
            &mut handle,
        )
    };
    if status.0 == 0 {
        Ok(Policy(handle))
    } else {
        Err(unsafe { LsaNtStatusToWinError(status) })
    }
}

/// SIDs that hold a user right. Names are not looked up: that may ask a domain
/// controller.
pub(super) fn accounts_with_right(right: &str) -> Result<Vec<String>, u32> {
    const NO_MORE_ENTRIES: i32 = 0x8000_001a_u32 as i32;
    let policy = open_policy()?;
    let mut name = wide(right);
    let right = LSA_UNICODE_STRING {
        Length: ((name.len() - 1) * 2) as u16,
        MaximumLength: (name.len() * 2) as u16,
        Buffer: PWSTR(name.as_mut_ptr()),
    };
    let mut buffer: *mut c_void = null_mut();
    let mut count = 0u32;
    let status = unsafe {
        LsaEnumerateAccountsWithUserRight(policy.0, Some(&right), &mut buffer, &mut count)
    };
    if status.0 == NO_MORE_ENTRIES {
        return Ok(Vec::new());
    }
    if status.0 != 0 {
        return Err(unsafe { LsaNtStatusToWinError(status) });
    }
    let accounts = if buffer.is_null() {
        &[]
    } else {
        unsafe {
            std::slice::from_raw_parts(buffer.cast::<LSA_ENUMERATION_INFORMATION>(), count as usize)
        }
    };
    let sids = accounts.iter().map(|entry| sid_string(entry.Sid)).collect();
    unsafe {
        let _ = LsaFreeMemory(Some(buffer));
    }
    sids
}

/// The Kerberos clock tolerance of the domain, in 100 ns units.
pub(super) fn clock_skew() -> Read<i64> {
    const NAME_NOT_FOUND: i32 = 0xc000_0034_u32 as i32;
    let policy = match open_policy() {
        Ok(policy) => policy,
        Err(code) => return Read::Failed(code),
    };
    let mut buffer: *mut c_void = null_mut();
    let status = unsafe {
        LsaQueryDomainInformationPolicy(
            policy.0,
            PolicyDomainKerberosTicketInformation,
            &mut buffer,
        )
    };
    if status.0 == NAME_NOT_FOUND {
        return Read::Missing;
    }
    if status.0 != 0 || buffer.is_null() {
        return Read::Failed(unsafe { LsaNtStatusToWinError(status) });
    }
    let skew = unsafe { (*buffer.cast::<POLICY_DOMAIN_KERBEROS_TICKET_INFO>()).MaxClockSkew };
    unsafe {
        let _ = LsaFreeMemory(Some(buffer));
    }
    Read::Value(skew)
}

// Files and volumes.

pub(super) fn sam_path() -> Option<String> {
    let mut buffer = [0u16; 260];
    let length = unsafe { GetSystemWindowsDirectoryW(Some(&mut buffer)) } as usize;
    (length > 0 && length < buffer.len())
        .then(|| format!(r"{}\System32\config\SAM", from_wide(&buffer)))
}

/// A path on a fixed drive of this machine; anything else may be a share that
/// never answers.
fn local(path: &str) -> bool {
    let bytes = path.as_bytes();
    if bytes.len() < 3 || !bytes[0].is_ascii_alphabetic() || &bytes[1..3] != b":\\" {
        return false;
    }
    let root = wide(&path[..3]);
    unsafe { GetDriveTypeW(PCWSTR(root.as_ptr())) == DRIVE_FIXED }
}

fn expand(text: &str) -> Option<String> {
    let source = wide(text);
    let mut buffer = vec![0u16; 1024];
    let length =
        unsafe { ExpandEnvironmentStringsW(PCWSTR(source.as_ptr()), Some(&mut buffer)) } as usize;
    (length > 0 && length <= buffer.len()).then(|| from_wide(&buffer))
}

pub(super) struct Directories {
    pub entries: Vec<(String, Result<Dacl, u32>)>,
    /// More than the cap were there.
    pub truncated: bool,
}

/// The access lists of the user folders under the profiles directory.
pub(super) fn home_directories() -> Result<Directories, u32> {
    const CAP: usize = 256;
    const REPARSE_POINT: u32 = 0x400;
    // Not one user's folder.
    const SHARED: [&str; 4] = ["All Users", "Default", "Default User", "Public"];
    let root = match registry::text(PROFILE_LIST, "ProfilesDirectory") {
        Read::Value(root) => root,
        Read::Missing => r"%SystemDrive%\Users".to_owned(),
        Read::Failed(code) => return Err(code),
    };
    let root = expand(&root).filter(|root| local(root)).ok_or(0u32)?;
    let mut found = Directories {
        entries: Vec::new(),
        truncated: false,
    };
    for entry in std::fs::read_dir(&root).map_err(|error| io_code(&error))? {
        let entry = entry.map_err(|error| io_code(&error))?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if SHARED
            .iter()
            .any(|shared| name.eq_ignore_ascii_case(shared))
        {
            continue;
        }
        let metadata = entry.metadata().map_err(|error| io_code(&error))?;
        // Junctions can lead anywhere, including off this machine.
        if !metadata.is_dir() || metadata.file_attributes() & REPARSE_POINT != 0 {
            continue;
        }
        if found.entries.len() == CAP {
            found.truncated = true;
            break;
        }
        let path = entry.path().to_string_lossy().into_owned();
        let access = dacl(&path);
        found.entries.push((path, access));
    }
    Ok(found)
}

/// Drive letter and file system of every fixed drive that has a letter.
pub(super) fn fixed_volumes() -> Vec<(String, Result<String, u32>)> {
    let mask = unsafe { GetLogicalDrives() };
    (0..26u8)
        .filter(|index| mask & (1 << index) != 0)
        .filter_map(|index| {
            let drive = format!("{}:", char::from(b'A' + index));
            let root = wide(&format!(r"{drive}\"));
            if unsafe { GetDriveTypeW(PCWSTR(root.as_ptr())) } != DRIVE_FIXED {
                return None;
            }
            let mut name = [0u16; 64];
            let read = unsafe {
                GetVolumeInformationW(
                    PCWSTR(root.as_ptr()),
                    None,
                    None,
                    None,
                    None,
                    Some(&mut name),
                )
            };
            let system = read
                .map(|()| from_wide(&name))
                .map_err(|error| code(&error));
            Some((drive, system))
        })
        .collect()
}

// Startup entries.

struct Key(HKEY);

impl Drop for Key {
    fn drop(&mut self) {
        unsafe {
            let _ = RegCloseKey(self.0);
        }
    }
}

/// Value names only: what they run may carry secrets.
pub(super) fn value_names(root: HKEY, path: &str) -> Read<Vec<String>> {
    let path = wide(path);
    let mut handle = HKEY::default();
    let result = unsafe { RegOpenKeyExW(root, PCWSTR(path.as_ptr()), None, KEY_READ, &mut handle) };
    if result.0 == 2 {
        return Read::Missing;
    }
    if result != ERROR_SUCCESS {
        return Read::Failed(result.0);
    }
    let key = Key(handle);
    let mut names = Vec::new();
    // A value name has at most 16383 characters.
    let mut name = vec![0u16; 16384];
    for index in 0..1024 {
        let mut length = name.len() as u32;
        let result = unsafe {
            RegEnumValueW(
                key.0,
                index,
                Some(PWSTR(name.as_mut_ptr())),
                &mut length,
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
            return Read::Failed(result.0);
        }
        names.push(String::from_utf16_lossy(&name[..length as usize]));
    }
    Read::Value(names)
}

/// File names in the Startup folder below the directory an environment
/// variable names.
pub(super) fn startup_folder(variable: &str) -> Read<Vec<String>> {
    let Ok(base) = std::env::var(variable) else {
        return Read::Failed(0);
    };
    if !local(&base) {
        return Read::Failed(0);
    }
    let folder = format!(r"{base}\Microsoft\Windows\Start Menu\Programs\Startup");
    let entries = match std::fs::read_dir(folder) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Read::Missing,
        Err(error) => return Read::Failed(io_code(&error)),
    };
    let mut names = Vec::new();
    for entry in entries.take(1024) {
        match entry {
            Ok(entry) => {
                let name = entry.file_name().to_string_lossy().into_owned();
                if !name.eq_ignore_ascii_case("desktop.ini") {
                    names.push(name);
                }
            }
            Err(error) => return Read::Failed(io_code(&error)),
        }
    }
    Read::Value(names)
}

// Firewall and Windows Security Center.

/// Uninitializes COM only if this call initialized it.
struct Com(bool);

impl Com {
    fn new() -> Self {
        Self(unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_ok())
    }
}

impl Drop for Com {
    fn drop(&mut self) {
        if self.0 {
            unsafe { CoUninitialize() };
        }
    }
}

/// Whether Windows Firewall is on for the domain, private and public profiles,
/// as its local store says. Group policy is read separately.
pub(super) fn firewall_profiles() -> [Option<bool>; 3] {
    let _com = Com::new();
    let policy: Option<INetFwPolicy2> =
        unsafe { CoCreateInstance(&NetFwPolicy2, None, CLSCTX_INPROC_SERVER) }.ok();
    let enabled = |profile: NET_FW_PROFILE_TYPE2| {
        let policy = policy.as_ref()?;
        unsafe { policy.get_FirewallEnabled(profile) }
            .ok()
            .map(|on| on.as_bool())
    };
    [
        enabled(NET_FW_PROFILE2_DOMAIN),
        enabled(NET_FW_PROFILE2_PRIVATE),
        enabled(NET_FW_PROFILE2_PUBLIC),
    ]
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ProductState {
    On,
    Off,
    Snoozed,
    Expired,
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Product {
    pub name: String,
    pub state: ProductState,
    pub up_to_date: Option<bool>,
}

/// Products registered with the Security Center, which Windows Server lacks.
pub(super) fn products(provider: WSC_SECURITY_PROVIDER) -> Result<Vec<Product>, u32> {
    let _com = Com::new();
    let list: IWSCProductList =
        unsafe { CoCreateInstance(&WSCProductList, None, CLSCTX_INPROC_SERVER) }
            .map_err(|error| code(&error))?;
    unsafe { list.Initialize(provider) }.map_err(|error| code(&error))?;
    let count = unsafe { list.Count() }.map_err(|error| code(&error))?;
    (0..count.clamp(0, 64) as u32)
        .map(|index| {
            let product = unsafe { list.get_Item(index) }.map_err(|error| code(&error))?;
            let state = match unsafe { product.ProductState() } {
                Ok(WSC_SECURITY_PRODUCT_STATE_ON) => ProductState::On,
                Ok(WSC_SECURITY_PRODUCT_STATE_OFF) => ProductState::Off,
                Ok(WSC_SECURITY_PRODUCT_STATE_SNOOZED) => ProductState::Snoozed,
                Ok(WSC_SECURITY_PRODUCT_STATE_EXPIRED) => ProductState::Expired,
                _ => ProductState::Unknown,
            };
            Ok(Product {
                name: unsafe { product.ProductName() }
                    .map(|name| name.to_string())
                    .unwrap_or_default(),
                state,
                up_to_date: match unsafe { product.SignatureStatus() } {
                    Ok(WSC_SECURITY_PRODUCT_UP_TO_DATE) => Some(true),
                    Ok(WSC_SECURITY_PRODUCT_OUT_OF_DATE) => Some(false),
                    _ => None,
                },
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_drive_letter_paths_can_be_local() {
        assert!(!local(r"\\server\share\Users"));
        assert!(!local("Users"));
        assert!(!local(""));
        assert!(local(&format!(
            r"{}\",
            std::env::var("SystemDrive").unwrap()
        )));
    }

    #[test]
    fn the_access_list_of_the_windows_directory_is_read() {
        let windows = std::env::var("SystemRoot").unwrap();
        let access = dacl(&windows).unwrap();
        assert!(!access.null);
        assert!(access.allow.iter().any(|ace| ace.sid == "S-1-5-32-544"));
    }
}
