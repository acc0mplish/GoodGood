//! The settings of this Windows.

mod account;
mod audit;
mod eventlog;
mod service;
mod template;
mod values;

use windows::Win32::System::Registry::HKEY_LOCAL_MACHINE;

use super::{Authority, Change, Error, Kind, PENDING_RESTART, Setting, System, Target};
use crate::audit::registry::{self, Read};

/// Reads, and writes only when it was opened with an `Authority`.
pub struct Windows {
    authority: Option<Authority>,
}

impl Windows {
    pub fn reader() -> Self {
        Self { authority: None }
    }

    pub fn writer(authority: Authority) -> Self {
        Self {
            authority: Some(authority),
        }
    }
}

const ERROR_ACCESS_DENIED: u32 = 5;
const ERROR_INVALID_DATA: u32 = 13;
const ERROR_INVALID_PARAMETER: u32 = 87;

/// The Win32 code inside an HRESULT.
fn win32(error: &windows::core::Error) -> u32 {
    error.code().0 as u32 & 0xffff
}

/// Refuses a setting its target cannot hold.
fn check(change: &Change) -> Result<(), Error> {
    let fits = match (change.target.kind, &change.setting) {
        (Kind::Dword { .. }, Setting::Number(_) | Setting::Missing) => true,
        (Kind::Text { .. }, Setting::Text(text)) => !text.contains('\0'),
        (Kind::Text { .. }, Setting::Missing) => true,
        (Kind::Secret { .. }, Setting::Secret | Setting::Missing) => true,
        (Kind::Account(_) | Kind::LogSize(_), Setting::Number(_)) => true,
        (Kind::Template(_) | Kind::Guest, Setting::Number(value)) => *value <= 1,
        (Kind::Audit(_), Setting::Number(value)) => *value <= 3,
        (Kind::Service(_), Setting::Service(_) | Setting::Missing) => true,
        _ => false,
    };
    fits.then_some(())
        .ok_or(Error::new("write", ERROR_INVALID_PARAMETER))
}

impl System for Windows {
    fn read(&self, target: &Target) -> Result<Setting, Error> {
        match target.kind {
            Kind::Dword { .. } | Kind::Text { .. } | Kind::Secret { .. } => {
                values::read(HKEY_LOCAL_MACHINE, target.kind)
            }
            Kind::Account(field) => account::read(field).map(Setting::Number),
            Kind::Template(field) => template::read(field).map(Setting::Number),
            Kind::Guest => account::guest_enabled().map(|on| Setting::Number(on.into())),
            Kind::Service(name) => service::read(name),
            Kind::Audit(subcategory) => audit::read(subcategory).map(Setting::Number),
            Kind::LogSize(name) => eventlog::read(name).map(Setting::Number),
        }
    }

    fn mark_restart(&self, item: &str) -> Result<(), Error> {
        if self.authority.is_none() {
            return Err(Error::new("write", ERROR_ACCESS_DENIED));
        }
        values::mark(HKEY_LOCAL_MACHINE, PENDING_RESTART, item)
    }

    fn restart_pending(&self, item: &str) -> Result<bool, Error> {
        match registry::present_in(HKEY_LOCAL_MACHINE, PENDING_RESTART, item) {
            Read::Value(()) => Ok(true),
            Read::Missing => Ok(false),
            Read::Failed(code) => Err(Error::new("restart.read", code)),
        }
    }

    fn clear_restart(&self, item: &str) -> Result<(), Error> {
        if self.authority.is_none() {
            return Err(Error::new("write", ERROR_ACCESS_DENIED));
        }
        values::unmark(HKEY_LOCAL_MACHINE, PENDING_RESTART, item)
    }

    fn password_ages(&self) -> Result<Vec<u32>, Error> {
        crate::audit::checks::account::source::password_ages()
            .map_err(|code| Error::new("account.passwordAges", code))
    }

    fn write(&self, changes: &[Change]) -> Result<(), Error> {
        if self.authority.is_none() {
            return Err(Error::new("write", ERROR_ACCESS_DENIED));
        }
        // Nothing is written from a batch that holds one impossible change.
        changes.iter().try_for_each(check)?;

        // Account values and template values are each written as one group,
        // where the first of them stands.
        let mut account: Vec<_> = changes
            .iter()
            .filter_map(|change| match (change.target.kind, &change.setting) {
                (Kind::Account(field), Setting::Number(value)) => Some((field, *value)),
                _ => None,
            })
            .collect();
        let mut template: Vec<_> = changes
            .iter()
            .filter_map(|change| match (change.target.kind, &change.setting) {
                (Kind::Template(field), Setting::Number(value)) => Some((field, *value)),
                _ => None,
            })
            .collect();

        for change in changes {
            match (change.target.kind, &change.setting) {
                (Kind::Dword { .. } | Kind::Text { .. } | Kind::Secret { .. }, setting) => {
                    values::write(HKEY_LOCAL_MACHINE, change.target.kind, setting)?;
                }
                (Kind::Account(_), _) => account::write(&std::mem::take(&mut account))?,
                (Kind::Template(_), _) => template::write(&std::mem::take(&mut template))?,
                (Kind::Guest, Setting::Number(value)) => account::set_guest_enabled(*value == 1)?,
                (Kind::Service(name), setting) => service::write(name, setting)?,
                (Kind::Audit(subcategory), Setting::Number(value)) => {
                    audit::write(subcategory, *value)?;
                }
                (Kind::LogSize(name), Setting::Number(value)) => eventlog::write(name, *value)?,
                // `check` let none of these through.
                _ => return Err(Error::new("write", ERROR_INVALID_PARAMETER)),
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::super::targets::{AccountField, TemplateField};
    use super::super::{ServiceSetting, Start};
    use super::*;

    static KINDS: [Target; 10] = {
        const fn target(kind: Kind) -> Target {
            Target { id: "test", kind }
        }
        // Names that exist nowhere: even a broken guard would change nothing
        // that matters.
        const PATH: &str = r"SOFTWARE\GoodGoodTestNotThere";
        [
            target(Kind::Dword {
                path: PATH,
                name: "a",
            }),
            target(Kind::Text {
                path: PATH,
                name: "b",
            }),
            target(Kind::Secret {
                path: PATH,
                name: "c",
            }),
            target(Kind::Account(AccountField::MinLength)),
            target(Kind::Template(TemplateField::PasswordComplexity)),
            target(Kind::Guest),
            target(Kind::Service("GoodGoodTestNotThere")),
            target(Kind::Audit(0)),
            target(Kind::LogSize("GoodGoodTestNotThere")),
            target(Kind::Account(AccountField::LockoutThreshold)),
        ]
    };

    fn possible(kind: Kind) -> Setting {
        match kind {
            Kind::Text { .. } => Setting::Text("x".into()),
            Kind::Secret { .. } => Setting::Missing,
            Kind::Service(_) => Setting::Service(ServiceSetting {
                start: Start::Manual,
                running: false,
            }),
            _ => Setting::Number(1),
        }
    }

    /// The wrappers against this Windows, reading only.
    #[test]
    fn what_a_standard_user_may_read_is_read() {
        use TemplateField::*;
        for field in [PasswordComplexity, ClearTextPassword, AnonymousNameLookup] {
            assert!(matches!(template::read(field), Ok(0 | 1)), "{field:?}");
        }
        // A machine whose policy sizes the log answers with an error instead.
        match eventlog::read("Application") {
            Ok(bytes) => assert!(bytes > 0),
            Err(error) => assert_eq!(error.operation, "log.policy"),
        }
        assert!(eventlog::read("GoodGoodTestNotThere").is_err());
        // Without the security privilege the policy is not guessed at.
        if !crate::privilege::is_elevated() {
            // Logon.
            assert!(audit::read(0x0cce9215_69ae_11d9_bed3_505054503030).is_err());
        }
    }

    #[test]
    fn nothing_is_written_without_authority() {
        let system = Windows::reader();
        let changes: Vec<_> = KINDS
            .iter()
            .map(|target| Change {
                target,
                setting: possible(target.kind),
            })
            .collect();
        let denied = Err(Error::new("write", ERROR_ACCESS_DENIED));
        for change in &changes {
            assert_eq!(system.write(std::slice::from_ref(change)), denied);
        }
        assert_eq!(system.write(&changes), denied);
        assert_eq!(system.write(&[]), denied);
    }

    #[test]
    fn password_ages_are_read_or_refused_and_not_guessed() {
        match Windows::reader().password_ages() {
            Ok(_) => {}
            Err(error) => assert_ne!(error.code, 0),
        }
    }

    #[test]
    fn a_setting_has_to_fit_its_target() {
        for target in &KINDS {
            let mut change = Change {
                target,
                setting: possible(target.kind),
            };
            assert_eq!(check(&change), Ok(()), "{:?}", target.kind);
            // No kind takes both a number and text.
            change.setting = match change.setting {
                Setting::Number(_) => Setting::Text("1".into()),
                _ => Setting::Number(1),
            };
            if !matches!(target.kind, Kind::Dword { .. }) {
                assert!(check(&change).is_err(), "{:?}", target.kind);
            }
        }
        let number = |index: usize, value| {
            check(&Change {
                target: &KINDS[index],
                setting: Setting::Number(value),
            })
        };
        assert!(number(4, 2).is_err());
        assert!(number(5, 2).is_err());
        assert!(number(7, 3).is_ok());
        assert!(number(7, 4).is_err());
    }
}
