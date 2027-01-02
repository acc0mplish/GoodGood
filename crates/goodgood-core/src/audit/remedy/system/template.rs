//! The three settings Windows documents no function for: read as the checks
//! read them, written by `secedit` from a template that holds only them.

use std::ffi::OsString;
use std::io::Write as _;
use std::os::windows::process::CommandExt as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use windows::Win32::Foundation::{HLOCAL, LocalFree};
use windows::Win32::Security::Authorization::{
    ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
};
use windows::Win32::Security::{PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES};
use windows::Win32::Storage::FileSystem::CreateDirectoryW;
use windows::Win32::System::SystemInformation::{GetSystemDirectoryW, GetSystemWindowsDirectoryW};
use windows::Win32::System::Threading::CREATE_NO_WINDOW;
use windows::core::PCWSTR;

use super::super::Error;
use super::super::targets::TemplateField;
use super::{ERROR_INVALID_DATA, win32};
use crate::audit::checks::account::source;
use crate::util::wide;

const COMPLEX: u32 = 0x01;
const CLEARTEXT: u32 = 0x10;

/// Owned by Administrators, so that no user holds the right an owner has to
/// rewrite the list.
const PRIVATE: &str = "O:BAD:P(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)";
const TIMEOUT: Duration = Duration::from_secs(120);
/// `secedit` ends with this when it applied the template with warnings.
/// Microsoft documents no exit codes: the values are read back either way.
const WARNINGS: i32 = 3;

const ERROR_WRITE_FAULT: u32 = 29;
const ERROR_TIMEOUT: u32 = 1460;

pub(super) fn read(field: TemplateField) -> Result<u32, Error> {
    let failed = |code| Error::new("template.read", code);
    let flag = |bit| {
        source::password_properties()
            .map(|properties| u32::from(properties & bit != 0))
            .map_err(failed)
    };
    match field {
        TemplateField::PasswordComplexity => flag(COMPLEX),
        TemplateField::ClearTextPassword => flag(CLEARTEXT),
        TemplateField::AnonymousNameLookup => {
            source::anonymous_lookup().map(u32::from).map_err(failed)
        }
    }
}

fn key(field: TemplateField) -> &'static str {
    match field {
        TemplateField::PasswordComplexity => "PasswordComplexity",
        TemplateField::ClearTextPassword => "ClearTextPassword",
        TemplateField::AnonymousNameLookup => "LSAAnonymousNameLookup",
    }
}

/// The template file: UTF-16LE with its mark, as `secedit` exports them.
fn inf(values: &[(TemplateField, u32)]) -> Vec<u8> {
    let mut text = String::from("[Unicode]\r\nUnicode=yes\r\n[System Access]\r\n");
    for &(field, value) in values {
        text.push_str(&format!("{} = {value}\r\n", key(field)));
    }
    text.push_str("[Version]\r\nsignature=\"$CHICAGO$\"\r\nRevision=1\r\n");
    std::iter::once(0xFEFF)
        .chain(text.encode_utf16())
        .flat_map(u16::to_le_bytes)
        .collect()
}

fn arguments(database: &Path, template: &Path) -> [OsString; 8] {
    [
        "/configure".into(),
        "/db".into(),
        database.into(),
        "/cfg".into(),
        template.into(),
        "/areas".into(),
        "SECURITYPOLICY".into(),
        "/quiet".into(),
    ]
}

/// A directory made for one run and removed with it.
struct Workspace(PathBuf);

impl Workspace {
    /// A directory that is already there may be someone else's: an error.
    fn create(path: PathBuf, sddl: &str) -> Result<Self, Error> {
        let failed = |error| Error::new("template.directory", win32(&error));
        let sddl = wide(sddl);
        let mut descriptor = PSECURITY_DESCRIPTOR::default();
        unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                PCWSTR(sddl.as_ptr()),
                SDDL_REVISION_1,
                &mut descriptor,
                None,
            )
        }
        .map_err(failed)?;
        let attributes = SECURITY_ATTRIBUTES {
            nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: descriptor.0,
            bInheritHandle: false.into(),
        };
        let name = wide(&path.to_string_lossy());
        let made = unsafe { CreateDirectoryW(PCWSTR(name.as_ptr()), Some(&attributes)) };
        unsafe {
            LocalFree(Some(HLOCAL(descriptor.0)));
        }
        made.map_err(failed)?;
        Ok(Self(path))
    }
}

impl Drop for Workspace {
    fn drop(&mut self) {
        if let Err(error) = std::fs::remove_dir_all(&self.0) {
            log::warn!(
                "audit: a secedit directory was left behind, code {}",
                error.raw_os_error().unwrap_or_default()
            );
        }
    }
}

fn directory(fill: unsafe fn(Option<&mut [u16]>) -> u32) -> Result<PathBuf, Error> {
    let mut buffer = [0u16; 260];
    let length = unsafe { fill(Some(&mut buffer)) } as usize;
    if length == 0 || length >= buffer.len() {
        return Err(Error::new("template.directory", ERROR_INVALID_DATA));
    }
    Ok(String::from_utf16_lossy(&buffer[..length]).into())
}

fn secedit(values: &[(TemplateField, u32)]) -> Result<(), Error> {
    let io = |operation| {
        move |error: std::io::Error| {
            Error::new(
                operation,
                error.raw_os_error().unwrap_or_default().unsigned_abs(),
            )
        }
    };
    let system = directory(GetSystemDirectoryW)?;
    // Under Windows\Temp: a user's own temporary directory could be renamed
    // away by that user's other programs, and another put in its place.
    let unique = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_nanos());
    let workspace = Workspace::create(
        directory(GetSystemWindowsDirectoryW)?
            .join("Temp")
            .join(format!("GoodGood-{}-{unique}", std::process::id())),
        PRIVATE,
    )?;
    let template = workspace.0.join("template.inf");
    std::fs::File::create_new(&template)
        .and_then(|mut file| file.write_all(&inf(values)))
        .map_err(io("template.file"))?;

    let mut child = Command::new(system.join("secedit.exe"))
        .args(arguments(&workspace.0.join("goodgood.sdb"), &template))
        .current_dir(&system)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW.0)
        .spawn()
        .map_err(io("secedit.start"))?;
    let deadline = Instant::now() + TIMEOUT;
    let status = loop {
        match child.try_wait().map_err(io("secedit.wait"))? {
            Some(status) => break status,
            None if Instant::now() >= deadline => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(Error::new("secedit.wait", ERROR_TIMEOUT));
            }
            None => std::thread::sleep(Duration::from_millis(100)),
        }
    };
    match status.code() {
        Some(0 | WARNINGS) => Ok(()),
        code => Err(Error::new(
            "secedit",
            code.map_or(u32::MAX, i32::cast_unsigned),
        )),
    }
}

/// Writes the values in one run and reads them back: an exit code alone does
/// not say that they took.
pub(super) fn write(values: &[(TemplateField, u32)]) -> Result<(), Error> {
    if values.is_empty() {
        return Ok(());
    }
    secedit(values)?;
    for &(field, value) in values {
        if read(field)? != value {
            return Err(Error::new("secedit.verify", ERROR_WRITE_FAULT));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::TemplateField::*;
    use super::*;

    #[test]
    fn the_template_holds_only_the_values_to_write() {
        let bytes = inf(&[(ClearTextPassword, 0), (AnonymousNameLookup, 1)]);
        assert_eq!(bytes[..2], [0xFF, 0xFE]);
        assert_eq!(bytes.len() % 2, 0);
        let units: Vec<u16> = bytes[2..]
            .as_chunks::<2>()
            .0
            .iter()
            .map(|pair| u16::from_le_bytes(*pair))
            .collect();
        let text = String::from_utf16(&units).unwrap();
        let access: Vec<_> = text
            .lines()
            .skip_while(|line| *line != "[System Access]")
            .skip(1)
            .take_while(|line| !line.starts_with('['))
            .collect();
        assert_eq!(
            access,
            ["ClearTextPassword = 0", "LSAAnonymousNameLookup = 1"]
        );
        assert!(!text.contains("PasswordComplexity"));
        assert!(text.contains("signature=\"$CHICAGO$\""));
    }

    #[test]
    fn paths_with_spaces_stay_one_argument_each() {
        let database = Path::new(r"C:\Windows Folder\a.sdb");
        let template = Path::new(r"C:\Windows Folder\a.inf");
        let arguments = arguments(database, template);
        let after = |name: &str| {
            let index = arguments.iter().position(|a| a == name).unwrap();
            arguments[index + 1].clone()
        };
        assert_eq!(after("/db"), database.as_os_str());
        assert_eq!(after("/cfg"), template.as_os_str());
        assert_eq!(after("/areas"), "SECURITYPOLICY");
        assert!(!arguments.iter().any(|a| a == "/overwrite"));
    }

    #[test]
    fn a_directory_is_never_taken_over_and_keeps_users_out() {
        // Without the owner of `PRIVATE`, which only an administrator may set,
        // and with leave for the owner to delete what the test made.
        let list = PRIVATE.strip_prefix("O:BA").unwrap();
        let sddl = format!("{list}(A;;0x110000;;;OW)");
        let path = std::env::temp_dir().join(format!("goodgood-test-{}", std::process::id()));
        let workspace = Workspace::create(path.clone(), &sddl).unwrap();
        let taken_over = Workspace::create(path.clone(), &sddl).is_ok();
        let written = std::fs::write(path.join("x"), b"x").is_ok();
        // Its owner may not list it, so it goes as an empty directory. An
        // elevated runner could create the file, so remove it first.
        let empty = std::fs::remove_file(path.join("x")).or_else(|error| {
            (error.kind() == std::io::ErrorKind::NotFound)
                .then_some(())
                .ok_or(error)
        });
        let removed = empty.and_then(|()| std::fs::remove_dir(&path));
        std::mem::forget(workspace);
        assert!(!taken_over);
        assert!(!written || crate::privilege::is_elevated());
        removed.unwrap();
    }
}
