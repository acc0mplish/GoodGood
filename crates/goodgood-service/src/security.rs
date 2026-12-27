use std::ffi::c_void;
use std::path::{Path, PathBuf};

use windows::Win32::Security::{LookupAccountNameW, SID_NAME_USE, SidTypeDomain, SidTypeUser};

use windows::Win32::Foundation::{HANDLE, HLOCAL, LocalFree};
use windows::Win32::Security::Authorization::{
    ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW,
    ConvertStringSidToSidW, GetSecurityInfo, SE_FILE_OBJECT, SE_KERNEL_OBJECT, SetSecurityInfo,
};
use windows::Win32::Security::{
    ACCESS_ALLOWED_ACE, ACE_HEADER, ACL, DACL_SECURITY_INFORMATION, GetAce,
    GetSecurityDescriptorControl, GetSecurityDescriptorDacl, GetSecurityDescriptorOwner,
    GetSidSubAuthority, GetSidSubAuthorityCount, GetTokenInformation, IsTokenRestricted,
    OWNER_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, PSID, RevertToSelf, SE_DACL_PROTECTED,
    SECURITY_ATTRIBUTES, TOKEN_MANDATORY_LABEL, TOKEN_QUERY, TOKEN_USER, TokenIntegrityLevel,
    TokenIsAppContainer, TokenUser,
};
use windows::Win32::Storage::FileSystem::{
    BY_HANDLE_FILE_INFORMATION, CreateDirectoryW, CreateFileW, FILE_ATTRIBUTE_DIRECTORY,
    FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
    FILE_READ_ATTRIBUTES, FILE_SHARE_READ, FILE_SHARE_WRITE, GetFileInformationByHandle,
    OPEN_EXISTING,
};
use windows::Win32::System::Pipes::{GetNamedPipeClientProcessId, ImpersonateNamedPipeClient};
use windows::Win32::System::Threading::{
    GetCurrentProcess, GetCurrentThread, OpenProcess, OpenProcessToken, OpenThreadToken,
    PROCESS_QUERY_INFORMATION, PROCESS_SYNCHRONIZE,
};
use windows::core::{PCWSTR, PWSTR};

use crate::util::{Handle, Result, UNSAFE_PATH, wide, win};

// Windows Resource Protection uses this fixed service SID on every machine.
// Trust the identity directly: name lookup can fail under a restricted token.
const TRUSTED_INSTALLER_SID: &str =
    "S-1-5-80-956008885-3418522649-1831038044-1853292631-2271478464";

pub struct Descriptor(pub PSECURITY_DESCRIPTOR);
impl Descriptor {
    pub fn new(sddl: &str) -> Result<Self> {
        let mut sd = PSECURITY_DESCRIPTOR::default();
        let s = wide(sddl);
        unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                PCWSTR(s.as_ptr()),
                1,
                &mut sd,
                None,
            )
        }
        .map_err(win)?;
        Ok(Self(sd))
    }

    pub fn attributes(&self) -> SECURITY_ATTRIBUTES {
        SECURITY_ATTRIBUTES {
            nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: self.0.0,
            bInheritHandle: false.into(),
        }
    }
}
impl Drop for Descriptor {
    fn drop(&mut self) {
        unsafe {
            let _ = LocalFree(Some(HLOCAL(self.0.0)));
        }
    }
}

fn sid_string(sid: PSID) -> Result<String> {
    let mut p = PWSTR::null();
    unsafe { ConvertSidToStringSidW(sid, &mut p) }.map_err(win)?;
    let text = unsafe { p.to_string() }.map_err(|_| 87u32);
    unsafe {
        let _ = LocalFree(Some(HLOCAL(p.0.cast())));
    }
    text
}

pub fn validate_sid(sid: &str) -> Result<()> {
    if sid.len() > 184 || sid.contains('\0') {
        return Err(87);
    }
    let mut p = PSID::default();
    unsafe { ConvertStringSidToSidW(PCWSTR(wide(sid).as_ptr()), &mut p) }.map_err(win)?;
    let canonical = sid_string(p);
    unsafe {
        let _ = LocalFree(Some(HLOCAL(p.0)));
    }
    if canonical? != sid {
        return Err(87);
    }
    // Only a person's account may be authorized: local and domain accounts
    // (S-1-5-21-…) and Microsoft Entra accounts (S-1-12-1-…). Never a group
    // or well-known SID such as Everyone, Anonymous or SYSTEM.
    if !(sid.starts_with("S-1-5-21-") || sid.starts_with("S-1-12-1-")) {
        return Err(87);
    }
    Ok(())
}

pub(crate) fn token_user(token: HANDLE) -> Result<String> {
    let mut size = 0;
    unsafe {
        let _ = GetTokenInformation(token, TokenUser, None, 0, &mut size);
    }
    if size == 0 || size > 4096 {
        return Err(87);
    }
    let mut data = vec![0u64; (size as usize).div_ceil(8)];
    unsafe {
        GetTokenInformation(
            token,
            TokenUser,
            Some(data.as_mut_ptr().cast()),
            size,
            &mut size,
        )
    }
    .map_err(win)?;
    sid_string(unsafe { (*data.as_ptr().cast::<TOKEN_USER>()).User.Sid })
}

pub fn current_sid() -> Result<String> {
    let mut token = HANDLE::default();
    unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) }.map_err(win)?;
    token_user(Handle(token).0)
}

/// Task Scheduler may normalize a principal SID to its local account name.
pub(crate) fn account_sid(name: &str) -> Result<String> {
    if validate_sid(name).is_ok() {
        return Ok(name.into());
    }
    let (sid, domain, kind) = lookup_account(name)?;
    if kind == SidTypeUser {
        return Ok(sid);
    }
    // A bare user name matching the computer can resolve to its domain SID.
    // Qualify only that ambiguity, and still require a user account result.
    if kind == SidTypeDomain && !domain.is_empty() && !name.contains(['\\', '@']) {
        let (sid, _, kind) = lookup_account(&format!("{domain}\\{name}"))?;
        if kind == SidTypeUser {
            return Ok(sid);
        }
    }
    Err(13)
}

fn lookup_account(name: &str) -> Result<(String, String, SID_NAME_USE)> {
    let mut bytes = [0u64; 32];
    let mut size = size_of_val(&bytes) as u32;
    let mut domain = [0u16; 256];
    let mut domain_size = domain.len() as u32;
    let mut kind = SID_NAME_USE::default();
    let sid = PSID(bytes.as_mut_ptr().cast());
    unsafe {
        LookupAccountNameW(
            None,
            PCWSTR(wide(name).as_ptr()),
            Some(sid),
            &mut size,
            Some(PWSTR(domain.as_mut_ptr())),
            &mut domain_size,
            &mut kind,
        )
    }
    .map_err(win)?;
    let end = domain.iter().position(|c| *c == 0).unwrap_or(domain.len());
    let domain = String::from_utf16(&domain[..end]).map_err(|_| 13u32)?;
    Ok((sid_string(sid)?, domain, kind))
}

/// A sandboxed process of the owner (restricted or AppContainer token) runs
/// with less than the owner's rights and must not borrow them from the service.
pub(crate) fn sandboxed(token: HANDLE) -> Result<bool> {
    // The bindings map the BOOL to a Result: Ok means restricted.
    if unsafe { IsTokenRestricted(token) }.is_ok() {
        return Ok(true);
    }
    let mut app_container = 0u32;
    let mut size = 0;
    unsafe {
        GetTokenInformation(
            token,
            TokenIsAppContainer,
            Some((&raw mut app_container).cast()),
            size_of::<u32>() as u32,
            &mut size,
        )
    }
    .map_err(win)?;
    Ok(app_container != 0)
}

fn integrity(token: HANDLE) -> Result<u32> {
    let mut data = [0u64; 64];
    let mut size = 0;
    unsafe {
        GetTokenInformation(
            token,
            TokenIntegrityLevel,
            Some(data.as_mut_ptr().cast()),
            std::mem::size_of_val(&data) as u32,
            &mut size,
        )
    }
    .map_err(win)?;
    let sid = unsafe { (*data.as_ptr().cast::<TOKEN_MANDATORY_LABEL>()).Label.Sid };
    let count = unsafe { *GetSidSubAuthorityCount(sid) };
    if count == 0 {
        return Err(5);
    }
    Ok(unsafe { *GetSidSubAuthority(sid, u32::from(count) - 1) })
}

fn unconfined_level(sandboxed: bool, integrity: u32) -> bool {
    !sandboxed && integrity >= 0x2000
}

/// Not sandboxed and at medium integrity or above: what the owner's pipes
/// accept on either end.
fn unconfined(token: HANDLE) -> Result<bool> {
    Ok(unconfined_level(sandboxed(token)?, integrity(token)?))
}

/// Whether a token is the owner's, not sandboxed, at medium integrity or
/// above.
pub(crate) fn owners_peer(token: HANDLE, owner: &str) -> Result<bool> {
    Ok(token_user(token)? == owner && unconfined(token)?)
}

/// Pin the connecting process before queueing it and check its own token
/// here. The sender's token is checked again in `authenticate` after reading
/// the frame. Low-integrity and sandboxed processes are turned away before
/// they can hold a worker slot.
pub(crate) fn client_process(pipe: HANDLE, owner: &str) -> Result<(u32, Handle)> {
    let mut pid = 0;
    unsafe { GetNamedPipeClientProcessId(pipe, &mut pid) }.map_err(win)?;
    let process = Handle(
        unsafe { OpenProcess(PROCESS_QUERY_INFORMATION | PROCESS_SYNCHRONIZE, false, pid) }
            .map_err(win)?,
    );
    let mut token = HANDLE::default();
    unsafe { OpenProcessToken(process.0, TOKEN_QUERY, &mut token) }.map_err(win)?;
    if !owners_peer(Handle(token).0, owner)? {
        return Err(5);
    }
    Ok((pid, process))
}

/// Identification-only impersonation is enough to read the token. Always
/// revert before executing an operation, including every error path.
pub fn authenticate(pipe: HANDLE, owner: &str) -> Result<u32> {
    unsafe { ImpersonateNamedPipeClient(pipe) }.map_err(win)?;
    let result = (|| {
        let mut token = HANDLE::default();
        unsafe { OpenThreadToken(GetCurrentThread(), TOKEN_QUERY, true, &mut token) }
            .map_err(win)?;
        let token = Handle(token);
        if token_user(token.0)? != owner || !unconfined(token.0)? {
            return Err(5);
        }
        let mut pid = 0;
        unsafe { GetNamedPipeClientProcessId(pipe, &mut pid) }.map_err(win)?;
        Ok(pid)
    })();
    // Continuing under an unknown impersonation token is never safe.
    if unsafe { RevertToSelf() }.is_err() {
        std::process::abort();
    }
    result
}

pub fn pipe_descriptor(owner: &str) -> Result<Descriptor> {
    validate_sid(owner)?;
    // FILE_WRITE_DATA, not GENERIC_WRITE (which grants CREATE_PIPE_INSTANCE).
    Descriptor::new(&format!(
        "D:P(A;;GA;;;SY)(A;;GA;;;BA)(A;;0x00100083;;;{owner})S:(ML;;NW;;;ME)"
    ))
}

pub fn directory_descriptor() -> Result<Descriptor> {
    Descriptor::new("O:BAG:BAD:P(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)(A;OICI;FRFX;;;BU)")
}

/// The standard-permission client pins the SCM-reported process while checking
/// the pipe PID. Grant only query/synchronize on this process, never injection
/// or termination rights.
pub fn allow_process_query(owner: &str) -> Result<()> {
    validate_sid(owner)?;
    let sd = Descriptor::new(&format!(
        "D:P(A;;GA;;;SY)(A;;GA;;;BA)(A;;0x00101000;;;{owner})"
    ))?;
    let mut present = false.into();
    let mut defaulted = false.into();
    let mut dacl = std::ptr::null_mut();
    unsafe { GetSecurityDescriptorDacl(sd.0, &mut present, &mut dacl, &mut defaulted) }
        .map_err(win)?;
    unsafe {
        SetSecurityInfo(
            GetCurrentProcess(),
            SE_KERNEL_OBJECT,
            DACL_SECURITY_INFORMATION,
            None,
            None,
            Some(dacl),
            None,
        )
    }
    .ok()
    .map_err(win)
}

/// Pin the directory against renaming, reject reparse points, and refuse any
/// owner/allow ACE that could let an unprivileged account replace service code.
pub fn protect_directory(path: &Path) -> Result<Handle> {
    let mut trace = PathInspection::default();
    inspect_path_with(path, &mut trace).map_err(|error| {
        goodgood_core::diagnostics::warn(
            "protected path rejected",
            format!(
                "{}; path={}; check={trace:?}",
                goodgood_core::diagnostics::code(error.code()),
                crate::util::log_path(path)
            ),
        );
        error.code()
    })
}

/// SYSTEM and Administrators, inherited by everything inside, and nothing from
/// the parent. No other account may even read.
const PRIVATE_SDDL: &str = "O:BAG:BAD:P(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)";

/// The folder that keeps the values a remedy replaced, under Program Files and
/// apart from the service's own, which its removal deletes. Created on first
/// use and verified every time; only an elevated process gets it. The second
/// value pins the folder and its parent while it is held.
pub fn remedy_directory() -> Result<(PathBuf, impl Sized)> {
    if !goodgood_core::privilege::is_elevated() {
        return Err(5);
    }
    // The KnownFolder lookup, not the environment variable.
    let service = crate::install::directory()?;
    let program_files = service.parent().ok_or(87u32)?;
    let parent = protect_directory(program_files)?;
    let path = program_files.join(if cfg!(debug_assertions) {
        "GoodGood Remedy Dev"
    } else {
        "GoodGood Remedy"
    });
    let descriptor = Descriptor::new(PRIVATE_SDDL)?;
    if let Err(error) = unsafe {
        CreateDirectoryW(
            PCWSTR(wide(&path.to_string_lossy()).as_ptr()),
            Some(&descriptor.attributes()),
        )
    } {
        let code = win(error);
        // ERROR_ALREADY_EXISTS: what is there is judged below.
        if code != 183 {
            return Err(code);
        }
    }
    let folder = private_directory(&path)?;
    Ok((path, (parent, folder)))
}

/// Accepts only a folder that already is what `remedy_directory` creates: one
/// someone else made, or whose permissions were widened, is not repaired.
fn private_directory(path: &Path) -> Result<Handle> {
    let mut trace = PathInspection::default();
    inspect_path_with(path, &mut trace)
        .and_then(|handle| {
            trace.stage = "directory attribute";
            if trace.attributes.unwrap_or(0) & FILE_ATTRIBUTE_DIRECTORY.0 == 0 {
                return Err(PathError::Permissions);
            }
            let mut sd = PSECURITY_DESCRIPTOR::default();
            trace.stage = "GetSecurityInfo (private folder)";
            unsafe {
                GetSecurityInfo(
                    handle.0,
                    SE_FILE_OBJECT,
                    OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION,
                    None,
                    None,
                    None,
                    None,
                    Some(&mut sd),
                )
            }
            .ok()
            .map_err(win)?;
            trace.stage = "private folder permissions";
            check_private(&Descriptor(sd))?;
            Ok(handle)
        })
        .map_err(|error| {
            goodgood_core::diagnostics::warn(
                "private folder rejected",
                format!(
                    "{}; path={}; check={trace:?}",
                    goodgood_core::diagnostics::code(error.code()),
                    crate::util::log_path(path)
                ),
            );
            error.code()
        })
}

/// Stricter than the service's folders, which anyone may read: the owner and
/// every grant must be SYSTEM or Administrators, inherited by new files, and
/// the parent's entries must be cut off.
fn check_private(descriptor: &Descriptor) -> std::result::Result<(), PathError> {
    let private = |sid: &str| matches!(sid, "S-1-5-18" | "S-1-5-32-544");
    let (mut owner, mut defaulted) = (PSID::default(), false.into());
    unsafe { GetSecurityDescriptorOwner(descriptor.0, &mut owner, &mut defaulted) }.map_err(win)?;
    if owner.is_invalid() || !private(&sid_string(owner)?) {
        return Err(PathError::Owner);
    }
    let (mut control, mut revision) = (0u16, 0u32);
    unsafe { GetSecurityDescriptorControl(descriptor.0, &mut control, &mut revision) }
        .map_err(win)?;
    let mut present = false.into();
    let mut dacl = std::ptr::null_mut::<ACL>();
    unsafe { GetSecurityDescriptorDacl(descriptor.0, &mut present, &mut dacl, &mut defaulted) }
        .map_err(win)?;
    // A missing DACL grants everyone everything.
    if control & SE_DACL_PROTECTED.0 == 0 || !present.as_bool() || dacl.is_null() {
        return Err(PathError::Permissions);
    }
    for index in 0..unsafe { (*dacl).AceCount } {
        let mut ace: *mut c_void = std::ptr::null_mut();
        unsafe { GetAce(dacl, u32::from(index), &mut ace) }.map_err(win)?;
        let header = unsafe { &*ace.cast::<ACE_HEADER>() };
        // Object and file inheritance, neither limited nor inherit-only.
        if header.AceType != 0 || header.AceFlags & 0x0f != 0x03 {
            return Err(PathError::Permissions);
        }
        let allow = unsafe { &*ace.cast::<ACCESS_ALLOWED_ACE>() };
        let sid = PSID((&allow.SidStart as *const u32).cast_mut().cast());
        if !private(&sid_string(sid)?) {
            return Err(PathError::Permissions);
        }
    }
    Ok(())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PathError {
    Os(u32),
    ReparsePoint,
    Owner,
    Permissions,
    Writable,
}

/// Facts from the handle/ACE that actually failed; never account names or
/// arbitrary security-descriptor text. Callers supply the affected path.
#[derive(Debug, Default)]
pub(crate) struct PathInspection {
    pub stage: &'static str,
    pub reason: Option<PathError>,
    pub owner: &'static str,
    pub attributes: Option<u32>,
    pub ace_index: Option<u16>,
    pub ace_type: Option<u8>,
    pub ace_flags: Option<u8>,
    pub access_mask: Option<u32>,
    pub trustee: &'static str,
}

fn principal_name(sid: &str) -> &'static str {
    match sid {
        "S-1-5-18" => "SYSTEM",
        "S-1-5-32-544" => "Administrators",
        "S-1-5-32-545" => "Users",
        "S-1-1-0" => "Everyone",
        "S-1-5-11" => "Authenticated Users",
        "S-1-5-13" => "Terminal Server User",
        "S-1-3-0" => "Creator Owner",
        "S-1-15-2-1" => "All Application Packages",
        "S-1-15-2-2" => "All Restricted Application Packages",
        TRUSTED_INSTALLER_SID => "TrustedInstaller",
        _ => "other account or group",
    }
}

impl PathError {
    pub(crate) fn code(self) -> u32 {
        match self {
            Self::Os(code) => code,
            _ => UNSAFE_PATH,
        }
    }
}

impl From<u32> for PathError {
    fn from(code: u32) -> Self {
        Self::Os(code)
    }
}

pub(crate) fn inspect_path_with(
    path: &Path,
    trace: &mut PathInspection,
) -> std::result::Result<Handle, PathError> {
    let result = inspect_path_inner(path, trace);
    trace.reason = result.as_ref().err().copied();
    result
}

fn inspect_path_inner(
    path: &Path,
    trace: &mut PathInspection,
) -> std::result::Result<Handle, PathError> {
    let path = wide(&path.to_string_lossy());
    trace.stage = "CreateFileW (READ_CONTROL | FILE_READ_ATTRIBUTES, open reparse point)";
    let h = unsafe {
        CreateFileW(
            PCWSTR(path.as_ptr()),
            0x20000 | FILE_READ_ATTRIBUTES.0,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            None,
            OPEN_EXISTING,
            FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT,
            None,
        )
    }
    .map_err(win)?;
    let handle = Handle(h);
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    trace.stage = "GetFileInformationByHandle";
    unsafe { GetFileInformationByHandle(h, &mut info) }.map_err(win)?;
    trace.attributes = Some(info.dwFileAttributes);
    if info.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0 {
        return Err(PathError::ReparsePoint);
    }
    let mut owner = PSID::default();
    let mut dacl = std::ptr::null_mut::<ACL>();
    let mut sd = PSECURITY_DESCRIPTOR::default();
    trace.stage = "GetSecurityInfo (owner and DACL)";
    unsafe {
        GetSecurityInfo(
            h,
            SE_FILE_OBJECT,
            OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION,
            Some(&mut owner),
            None,
            Some(&mut dacl),
            None,
            Some(&mut sd),
        )
    }
    .ok()
    .map_err(win)?;
    let _sd = Descriptor(sd);
    check_acl_with(owner, dacl, 0x520d_0156, trace)?;
    Ok(handle)
}

pub(crate) fn inspect_registry_key(
    key: windows::Win32::System::Registry::HKEY,
    trace: &mut PathInspection,
) -> std::result::Result<(), PathError> {
    let mut owner = PSID::default();
    let mut dacl = std::ptr::null_mut::<ACL>();
    let mut sd = PSECURITY_DESCRIPTOR::default();
    trace.stage = "GetSecurityInfo (registry owner and DACL)";
    unsafe {
        GetSecurityInfo(
            HANDLE(key.0),
            windows::Win32::Security::Authorization::SE_REGISTRY_KEY,
            OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION,
            Some(&mut owner),
            None,
            Some(&mut dacl),
            None,
            Some(&mut sd),
        )
    }
    .ok()
    .map_err(win)?;
    let _sd = Descriptor(sd);
    // Registry writes are SET_VALUE/CREATE_SUB_KEY, not file write bits.
    let result = check_acl_with(owner, dacl, 0x520d_0006, trace);
    trace.reason = result.as_ref().err().copied();
    result
}

fn check_acl_with(
    owner: PSID,
    dacl: *mut ACL,
    write_mask: u32,
    trace: &mut PathInspection,
) -> std::result::Result<(), PathError> {
    trace.stage = "owner SID validation";
    let owner = sid_string(owner)?;
    trace.owner = principal_name(&owner);
    if !trusted(&owner) {
        return Err(PathError::Owner);
    }
    trace.stage = "DACL presence";
    if dacl.is_null() {
        return Err(PathError::Permissions);
    }
    for index in 0..unsafe { (*dacl).AceCount } {
        trace.stage = "GetAce";
        trace.ace_index = Some(index);
        let mut ace: *mut c_void = std::ptr::null_mut();
        unsafe { GetAce(dacl, u32::from(index), &mut ace) }.map_err(win)?;
        let header = unsafe { &*ace.cast::<ACE_HEADER>() };
        trace.ace_type = Some(header.AceType);
        trace.ace_flags = Some(header.AceFlags);
        trace.access_mask = None;
        trace.trustee = "";
        // Inherit-only entries do not apply to this object. Service files are
        // created with their own protected DACL, not the parent's template.
        if header.AceFlags & 0x08 != 0 {
            continue;
        }
        if header.AceType == 1 {
            continue;
        } // Deny ACEs cannot grant write access.
        if header.AceType != 0 {
            trace.stage = "unsupported ACE type";
            return Err(PathError::Permissions);
        }
        let allow = unsafe { &*ace.cast::<ACCESS_ALLOWED_ACE>() };
        let sid = PSID((&allow.SidStart as *const u32).cast_mut().cast());
        trace.stage = "allow ACE write permissions";
        trace.access_mask = Some(allow.Mask);
        if allow.Mask & write_mask != 0 {
            let sid = sid_string(sid)?;
            trace.trustee = principal_name(&sid);
            if !trusted(&sid) {
                return Err(PathError::Writable);
            }
        }
    }
    Ok(())
}

fn trusted(sid: &str) -> bool {
    matches!(sid, "S-1-5-18" | "S-1-5-32-544" | TRUSTED_INSTALLER_SID)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn inspect_acl(sddl: &str) -> std::result::Result<(), PathError> {
        inspect_acl_mask(sddl, 0x520d_0156)
    }

    fn inspect_acl_mask(sddl: &str, mask: u32) -> std::result::Result<(), PathError> {
        inspect_acl_details(sddl, mask, &mut PathInspection::default())
    }

    fn inspect_acl_details(
        sddl: &str,
        mask: u32,
        trace: &mut PathInspection,
    ) -> std::result::Result<(), PathError> {
        let descriptor = Descriptor::new(sddl).unwrap();
        let mut owner = PSID::default();
        let mut defaulted = false.into();
        let mut present = false.into();
        let mut dacl = std::ptr::null_mut();
        unsafe {
            windows::Win32::Security::GetSecurityDescriptorOwner(
                descriptor.0,
                &mut owner,
                &mut defaulted,
            )
        }
        .unwrap();
        unsafe { GetSecurityDescriptorDacl(descriptor.0, &mut present, &mut dacl, &mut defaulted) }
            .unwrap();
        check_acl_with(owner, dacl, mask, trace)
    }

    #[test]
    fn unsafe_acl_diagnostics_identify_the_exact_owner_or_grant() {
        let mut trace = PathInspection::default();
        assert_eq!(
            inspect_acl_details(
                "O:BAG:BAD:(A;;FA;;;SY)(A;OICIID;FA;;;WD)",
                0x520d_0156,
                &mut trace
            ),
            Err(PathError::Writable)
        );
        assert_eq!(trace.owner, "Administrators");
        assert_eq!(trace.trustee, "Everyone");
        assert_eq!(trace.ace_index, Some(1));
        assert_eq!(trace.access_mask, Some(0x1f01ff));
        assert_eq!(trace.ace_flags, Some(0x13));
        let mut trace = PathInspection::default();
        assert_eq!(
            inspect_acl_details("O:BUG:BUD:(A;;FR;;;BU)", 0x520d_0156, &mut trace),
            Err(PathError::Owner)
        );
        assert_eq!(trace.owner, "Users");
        assert_eq!(trace.stage, "owner SID validation");
    }

    #[test]
    fn missing_path_preserves_the_api_and_native_failure() {
        let path = std::env::temp_dir().join(format!(
            "goodgood-missing-{:?}",
            unsafe { windows::Win32::System::Com::CoCreateGuid() }.unwrap()
        ));
        let mut trace = PathInspection::default();
        let error = inspect_path_with(&path, &mut trace).err().unwrap();
        assert!(matches!(error, PathError::Os(2 | 3)));
        assert_eq!(trace.reason, Some(error));
        assert!(trace.stage.starts_with("CreateFileW"));
    }

    #[test]
    fn uninstall_registry_metadata_must_not_be_user_writable() {
        assert_eq!(
            inspect_acl_mask(
                "O:BAG:BAD:(A;;KA;;;SY)(A;;KA;;;BA)(A;;KR;;;BU)",
                0x520d_0006
            ),
            Ok(())
        );
        for mask in [0x2, 0x4, 0x10000, 0x40000, 0x80000, 0x10000000, 0x40000000] {
            let sddl = format!("O:BAG:BAD:(A;;KA;;;SY)(A;;0x{mask:x};;;BU)");
            assert_eq!(
                inspect_acl_mask(&sddl, 0x520d_0006),
                Err(PathError::Writable)
            );
        }
    }

    #[test]
    fn driver_store_full_control_is_rejected_but_inherited_read_access_is_safe() {
        // The failing machine grants Everyone full control on FileRepository,
        // even though its driver package and the driver itself are read-only.
        assert_eq!(
            inspect_acl(
                "O:BAG:BAD:(A;OICIID;FA;;;SY)(A;OICIID;FA;;;WD)(A;OICIID;0x1200a9;;;AC)(A;OICIID;0x1200a9;;;S-1-15-2-2)"
            ),
            Err(PathError::Writable)
        );
        assert_eq!(
            inspect_acl(
                "O:BAG:BAD:AI(A;OICIID;FA;;;SY)(A;OICIID;0x1200a9;;;WD)(A;OICIID;0x1200a9;;;AC)(A;OICIID;0x1200a9;;;S-1-15-2-2)"
            ),
            Ok(())
        );
        assert_eq!(
            inspect_acl(
                "O:SYG:SYD:AI(A;ID;FA;;;SY)(A;ID;0x1200a9;;;WD)(A;ID;0x1200a9;;;AC)(A;ID;0x1200a9;;;S-1-15-2-2)"
            ),
            Ok(())
        );
    }

    #[test]
    fn path_failures_preserve_the_existing_service_error_codes() {
        assert_eq!(PathError::Os(5).code(), 5);
        for error in [
            PathError::Owner,
            PathError::Permissions,
            PathError::Writable,
            PathError::ReparsePoint,
        ] {
            assert_eq!(error.code(), UNSAFE_PATH);
        }
    }

    #[test]
    fn descriptor_uses_current_account_and_rejects_sddl_injection() {
        let sid = current_sid().unwrap();
        assert!(pipe_descriptor(&sid).is_ok());
        assert!(pipe_descriptor("S-1-1-0)(A;;GA;;;WD)").is_err());
    }

    #[test]
    fn only_user_accounts_can_be_authorized() {
        assert!(validate_sid("S-1-5-21-1004336348-1177238915-682003330-1001").is_ok());
        assert!(validate_sid("S-1-12-1-1234567890-1234567890-1234567890-1234567890").is_ok());
        // Everyone, Anonymous, SYSTEM, Administrators, Authenticated Users.
        for sid in ["S-1-1-0", "S-1-5-7", "S-1-5-18", "S-1-5-32-544", "S-1-5-11"] {
            assert!(validate_sid(sid).is_err(), "{sid}");
        }
    }

    /// A copy of this process's token at low integrity, as a browser sandbox
    /// or another low-integrity program of the account runs with. Starting a
    /// process with it needs no privilege.
    pub(crate) fn low_integrity_token() -> Handle {
        use windows::Win32::Security::{
            DuplicateTokenEx, GetLengthSid, SID_AND_ATTRIBUTES, SecurityImpersonation,
            SetTokenInformation, TOKEN_ADJUST_DEFAULT, TOKEN_ASSIGN_PRIMARY, TOKEN_DUPLICATE,
            TokenPrimary,
        };
        use windows::Win32::System::SystemServices::SE_GROUP_INTEGRITY;
        let access = TOKEN_QUERY | TOKEN_DUPLICATE | TOKEN_ASSIGN_PRIMARY | TOKEN_ADJUST_DEFAULT;
        let mut own = HANDLE::default();
        unsafe { OpenProcessToken(GetCurrentProcess(), access, &mut own) }.unwrap();
        let own = Handle(own);
        let mut low = HANDLE::default();
        unsafe {
            DuplicateTokenEx(
                own.0,
                access,
                None,
                SecurityImpersonation,
                TokenPrimary,
                &mut low,
            )
        }
        .unwrap();
        let low = Handle(low);
        let mut sid = PSID::default();
        unsafe { ConvertStringSidToSidW(PCWSTR(wide("S-1-16-4096").as_ptr()), &mut sid) }.unwrap();
        let label = TOKEN_MANDATORY_LABEL {
            Label: SID_AND_ATTRIBUTES {
                Sid: sid,
                Attributes: SE_GROUP_INTEGRITY as u32,
            },
        };
        let lowered = unsafe {
            SetTokenInformation(
                low.0,
                TokenIntegrityLevel,
                (&raw const label).cast(),
                size_of::<TOKEN_MANDATORY_LABEL>() as u32 + GetLengthSid(sid),
            )
        };
        unsafe {
            let _ = LocalFree(Some(HLOCAL(sid.0)));
        }
        lowered.unwrap();
        low
    }

    #[test]
    fn confined_or_unverifiable_clients_are_turned_away() {
        let mut own = HANDLE::default();
        unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut own) }.unwrap();
        let own = Handle(own);
        let owner = current_sid().unwrap();
        assert!(unconfined(own.0).unwrap());
        assert!(owners_peer(own.0, &owner).unwrap());
        let low = low_integrity_token();
        assert!(!unconfined(low.0).unwrap());
        assert!(!owners_peer(low.0, &owner).unwrap());
        assert!(client_process(HANDLE::default(), &owner).is_err());
        for (sandboxed, integrity, expected) in [
            (false, 0x2000, true),
            (false, 0x1000, false),
            (true, 0x3000, false),
        ] {
            assert_eq!(
                unconfined_level(sandboxed, integrity),
                expected,
                "{sandboxed} {integrity:#x}"
            );
        }
    }

    #[test]
    fn restricted_tokens_count_as_sandboxed() {
        use windows::Win32::Security::{
            CreateRestrictedToken, DISABLE_MAX_PRIVILEGE, SID_AND_ATTRIBUTES, TOKEN_ASSIGN_PRIMARY,
            TOKEN_DUPLICATE,
        };
        let mut own = HANDLE::default();
        unsafe {
            OpenProcessToken(
                GetCurrentProcess(),
                TOKEN_QUERY | TOKEN_DUPLICATE | TOKEN_ASSIGN_PRIMARY,
                &mut own,
            )
        }
        .unwrap();
        let own = Handle(own);
        assert!(!sandboxed(own.0).unwrap());

        // Restricted to the user's own SID, as a sandboxing broker would do.
        let mut size = 0;
        unsafe {
            let _ = GetTokenInformation(own.0, TokenUser, None, 0, &mut size);
        }
        let mut data = vec![0u64; (size as usize).div_ceil(8)];
        unsafe {
            GetTokenInformation(
                own.0,
                TokenUser,
                Some(data.as_mut_ptr().cast()),
                size,
                &mut size,
            )
        }
        .unwrap();
        let user = unsafe { (*data.as_ptr().cast::<TOKEN_USER>()).User };
        let restrict = [SID_AND_ATTRIBUTES {
            Sid: user.Sid,
            Attributes: 0,
        }];
        let mut restricted = HANDLE::default();
        unsafe {
            CreateRestrictedToken(
                own.0,
                DISABLE_MAX_PRIVILEGE,
                None,
                None,
                Some(&restrict),
                &mut restricted,
            )
        }
        .unwrap();
        let restricted = Handle(restricted);
        assert!(sandboxed(restricted.0).unwrap());
        assert!(!unconfined(restricted.0).unwrap());
    }
    #[test]
    fn only_a_folder_closed_to_everyone_but_the_system_and_administrators_keeps_values() {
        let check = |sddl: &str| check_private(&Descriptor::new(sddl).unwrap());
        assert_eq!(check(PRIVATE_SDDL), Ok(()));
        // The service's own folders: users may read them.
        assert_eq!(
            check_private(&directory_descriptor().unwrap()),
            Err(PathError::Permissions)
        );
        for sddl in [
            // Inherits from the parent.
            "O:BAG:BAD:(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)",
            // A grant that only reaches the files inside.
            "O:BAG:BAD:P(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)(A;OICIIO;FR;;;BU)",
            // Files made inside would get the creator's default permissions.
            "O:BAG:BAD:P(A;;FA;;;SY)(A;;FA;;;BA)",
            "O:BAG:BAD:P(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)(A;OICI;0x1;;;AU)",
            "O:BAG:BAD:NO_ACCESS_CONTROL",
        ] {
            assert_eq!(check(sddl), Err(PathError::Permissions), "{sddl}");
        }
        for owner in ["BU", "S-1-5-21-1-2-3-1001", TRUSTED_INSTALLER_SID] {
            let sddl = format!("O:{owner}G:BAD:P(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)");
            assert_eq!(check(&sddl), Err(PathError::Owner), "{owner}");
        }
    }

    /// Someone who got there first cannot hand the values a folder they can read.
    #[test]
    fn a_folder_someone_else_prepared_is_refused() {
        let path =
            std::env::temp_dir().join(format!("goodgood-private-folder-{}", std::process::id()));
        let _ = std::fs::remove_dir(&path);
        std::fs::create_dir(&path).unwrap();
        let refused = private_directory(&path).is_err();
        std::fs::remove_dir(&path).unwrap();
        assert!(refused);
    }

    #[test]
    fn refuses_user_writable_service_directory() {
        assert!(protect_directory(&std::env::temp_dir()).is_err());
    }

    #[test]
    fn system_program_files_is_a_trusted_parent() {
        let dir = crate::install::directory().unwrap();
        protect_directory(dir.parent().unwrap()).unwrap();
    }

    #[test]
    fn trusted_installer_owned_files_and_registry_keys_keep_their_acl_checks() {
        for (rights, read, mask) in [("FA", "FRFX", 0x520d_0156), ("KA", "KR", 0x520d_0006)] {
            let safe = format!(
                "O:{TRUSTED_INSTALLER_SID}G:SYD:(A;;{rights};;;{TRUSTED_INSTALLER_SID})(A;;{rights};;;SY)(A;;{rights};;;BA)(A;;{read};;;BU)"
            );
            let mut trace = PathInspection::default();
            assert_eq!(inspect_acl_details(&safe, mask, &mut trace), Ok(()));
            assert_eq!(trace.owner, "TrustedInstaller");
            for trustee in ["BU", "WD", "S-1-5-80-1-2-3-4-5"] {
                let writable = format!("{safe}(A;;{rights};;;{trustee})");
                assert_eq!(inspect_acl_mask(&writable, mask), Err(PathError::Writable));
            }
            let no_dacl = format!("O:{TRUSTED_INSTALLER_SID}G:SYD:NO_ACCESS_CONTROL");
            assert_eq!(
                inspect_acl_mask(&no_dacl, mask),
                Err(PathError::Permissions)
            );
        }
    }

    #[test]
    fn other_service_sids_and_account_owners_remain_untrusted() {
        for owner in [
            "S-1-5-80-0",
            "S-1-5-80-1-2-3-4-5",
            "S-1-5-80-956008885-3418522649-1831038044-1853292631-2271478465",
            "S-1-5-21-1-2-3-1001",
        ] {
            let mut trace = PathInspection::default();
            let sddl = format!("O:{owner}G:SYD:(A;;FA;;;SY)(A;;FA;;;BA)");
            assert_eq!(
                inspect_acl_details(&sddl, 0x520d_0156, &mut trace),
                Err(PathError::Owner)
            );
            assert_eq!(trace.owner, "other account or group");
        }
    }

    #[test]
    fn trusted_installer_acl_does_not_depend_on_account_lookup_access() {
        use std::os::windows::process::CommandExt;
        use std::process::Command;
        use windows::Win32::Security::{
            CreateRestrictedToken, CreateWellKnownSid, DISABLE_MAX_PRIVILEGE,
            ImpersonateLoggedOnUser, SID_AND_ATTRIBUTES, TOKEN_DUPLICATE, WinNullSid,
        };
        use windows::Win32::System::Threading::CREATE_NO_WINDOW;

        // A fresh process prevents other tests from priming the account lookup
        // cache before this restricted-token failure is exercised.
        const CHILD: &str = "GOODGOOD_TEST_RESTRICTED_INSTALLER_LOOKUP";
        const TEST: &str =
            "security::tests::trusted_installer_acl_does_not_depend_on_account_lookup_access";
        if std::env::var_os(CHILD).is_none() {
            let output = Command::new(std::env::current_exe().unwrap())
                .args(["--exact", TEST, "--nocapture"])
                .env(CHILD, "1")
                .creation_flags(CREATE_NO_WINDOW.0)
                .output()
                .unwrap();
            let stdout = String::from_utf8_lossy(&output.stdout);
            let stderr = String::from_utf8_lossy(&output.stderr);
            assert!(output.status.success(), "{stdout}\n{stderr}");
            assert!(stdout.contains(TEST), "child did not run {TEST}: {stdout}");
            return;
        }

        let mut token = HANDLE::default();
        unsafe {
            OpenProcessToken(
                GetCurrentProcess(),
                TOKEN_QUERY | TOKEN_DUPLICATE,
                &mut token,
            )
        }
        .unwrap();
        let token = Handle(token);
        let mut bytes = [0u64; 8];
        let sid = PSID(bytes.as_mut_ptr().cast());
        let mut size = size_of_val(&bytes) as u32;
        unsafe { CreateWellKnownSid(WinNullSid, None, Some(sid), &mut size) }.unwrap();
        let restrict = [SID_AND_ATTRIBUTES {
            Sid: sid,
            Attributes: 0,
        }];
        let mut restricted = HANDLE::default();
        unsafe {
            CreateRestrictedToken(
                token.0,
                DISABLE_MAX_PRIVILEGE,
                None,
                None,
                Some(&restrict),
                &mut restricted,
            )
        }
        .unwrap();
        let restricted = Handle(restricted);
        struct Revert;
        impl Drop for Revert {
            fn drop(&mut self) {
                if unsafe { RevertToSelf() }.is_err() {
                    std::process::abort();
                }
            }
        }
        let (lookup, result) = {
            unsafe { ImpersonateLoggedOnUser(restricted.0) }.unwrap();
            let _revert = Revert;
            let lookup = lookup_account(r"NT SERVICE\TrustedInstaller");
            let result = inspect_acl(
                "O:S-1-5-80-956008885-3418522649-1831038044-1853292631-2271478464G:SYD:(A;;FA;;;SY)(A;;FA;;;BA)(A;;FRFX;;;BU)",
            );
            (lookup.map(|(sid, _, _)| sid), result)
        };
        eprintln!("TrustedInstaller lookup with restricted token: {lookup:?}");
        assert_eq!(result, Ok(()));
    }
}
