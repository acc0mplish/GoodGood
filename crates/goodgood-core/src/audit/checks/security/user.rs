//! Items about per-user settings. Only the account running the check can be
//! read, so other profiles leave the result incomplete.

use windows::Win32::System::Registry::HKEY_CURRENT_USER;

use super::super::super::registry::{self, Read};
use super::super::super::{Finding, Status};
use super::{flag, holds, native, number, undecided, verdict};

const DESKTOP: &str = r"Control Panel\Desktop";
const DESKTOP_POLICY: &str = r"Software\Policies\Microsoft\Windows\Control Panel\Desktop";
const EXPLORER: &str = r"Software\Microsoft\Windows\CurrentVersion\Policies\Explorer";

#[derive(Debug, Clone, Copy)]
struct Scope {
    /// Running as the system account, whose settings no person uses.
    system: bool,
    /// Some profile on this machine was not checked, or may not have been.
    others: bool,
}

impl Scope {
    fn read() -> Self {
        let current = native::current_sid();
        let others = match (&current, native::profile_sids()) {
            (Some(current), Some(profiles)) => profiles.iter().any(|sid| sid != current),
            _ => true,
        };
        Self {
            system: current.as_deref() == Some("S-1-5-18"),
            others,
        }
    }

    /// A vulnerable result stands for the account that was read; a good one
    /// does not stand for accounts that were not.
    fn limit(self, finding: Finding) -> Finding {
        if !self.others {
            return finding;
        }
        match finding.status {
            Status::Good => Finding {
                status: Status::Unreadable,
                ..finding
            }
            .because("otherUsersUnchecked")
            .partial(),
            _ => finding.partial(),
        }
    }
}

/// Group policy wins over the user's own setting.
fn effective<T>(policy: Read<T>, own: Read<T>) -> Read<T> {
    match policy {
        Read::Missing => own,
        policy => policy,
    }
}

struct Saver {
    active: Read<u32>,
    password: Read<u32>,
    timeout: Read<u32>,
    program: Read<String>,
    /// The machine inactivity lock: evidence only, the guide asks about the
    /// screen saver.
    machine_lock: Read<u32>,
}

pub(super) fn screen_saver(id: &'static str) -> Finding {
    let number = |name| {
        effective(
            registry::number_in(HKEY_CURRENT_USER, DESKTOP_POLICY, name),
            registry::number_in(HKEY_CURRENT_USER, DESKTOP, name),
        )
    };
    let saver = Saver {
        active: number("ScreenSaveActive"),
        password: number("ScreenSaverIsSecure"),
        timeout: number("ScreenSaveTimeOut"),
        program: effective(
            registry::text_in(HKEY_CURRENT_USER, DESKTOP_POLICY, "SCRNSAVE.EXE"),
            registry::text_in(HKEY_CURRENT_USER, DESKTOP, "SCRNSAVE.EXE"),
        ),
        machine_lock: registry::number(
            r"SOFTWARE\Microsoft\Windows\CurrentVersion\Policies\System",
            "InactivityTimeoutSecs",
        ),
    };
    judge_saver(id, saver, Scope::read())
}

/// Good is a chosen screen saver that starts within 10 minutes and asks for
/// the password.
fn judge_saver(id: &'static str, saver: Saver, scope: Scope) -> Finding {
    if scope.system {
        return Finding::new(id, Status::Unreadable).because("noUserSettings");
    }
    let active = holds(&saver.active, 1, |value| *value != 0);
    let password = holds(&saver.password, 0, |value| *value != 0);
    let chosen = match &saver.program {
        Read::Value(path) => Some(!path.trim().is_empty()),
        Read::Missing => Some(false),
        Read::Failed(_) => None,
    };
    let mut conditions = vec![active, password, chosen];
    match saver.timeout {
        Read::Value(seconds) => conditions.push(Some((1..=600).contains(&seconds))),
        Read::Failed(_) => conditions.push(None),
        Read::Missing => {}
    }
    let mut finding = verdict(id, &conditions);
    if saver.timeout == Read::Missing {
        finding = undecided(finding, "timeoutNotSet");
    }
    let finding = flag(scope.limit(finding), "screenSaverActive", active);
    let finding = flag(finding, "screenSaverSelected", chosen);
    let finding = flag(finding, "screenSaverPasswordRequired", password);
    let finding = number(finding, "screenSaverTimeoutSeconds", &saver.timeout);
    number(finding, "machineInactivitySeconds", &saver.machine_lock)
}

struct AutoRun {
    machine: Read<u32>,
    user: Read<u32>,
    /// The AutoPlay switch in Control Panel.
    user_switch: Read<u32>,
}

pub(super) fn autorun() -> Finding {
    let autorun = AutoRun {
        machine: registry::number(EXPLORER, "NoDriveTypeAutoRun"),
        user: registry::number_in(HKEY_CURRENT_USER, EXPLORER, "NoDriveTypeAutoRun"),
        user_switch: registry::number_in(
            HKEY_CURRENT_USER,
            r"Software\Microsoft\Windows\CurrentVersion\Explorer\AutoplayHandlers",
            "DisableAutoplay",
        ),
    };
    judge_autorun(autorun, Scope::read())
}

/// Removable (bit 2) and CD/DVD (bit 5) drives must both be off.
fn covers_media(mask: u32) -> bool {
    mask & 0x24 == 0x24
}

/// The guide also asks for a followed procedure, so blocked autorun is still
/// a person's call.
fn judge_autorun(autorun: AutoRun, scope: Scope) -> Finding {
    let machine_blocks = matches!(autorun.machine, Read::Value(mask) if covers_media(mask));
    let finding = if machine_blocks {
        Finding::new("PC-17", Status::Manual).because("procedureUnverified")
    } else if scope.system {
        Finding::new("PC-17", Status::Unreadable).because("noUserSettings")
    } else {
        // A machine value overrides the user's, but not the switch.
        let user_blocks = autorun.user_switch == Read::Value(1)
            || (autorun.machine == Read::Missing
                && matches!(autorun.user, Read::Value(mask) if covers_media(mask)));
        let failed = [&autorun.machine, &autorun.user, &autorun.user_switch]
            .iter()
            .any(|read| matches!(read, Read::Failed(_)));
        if user_blocks {
            undecided(
                scope.limit(Finding::new("PC-17", Status::Good)),
                "procedureUnverified",
            )
        } else if failed {
            Finding::new("PC-17", Status::Unreadable)
        } else {
            scope.limit(Finding::new("PC-17", Status::Vulnerable))
        }
    };
    let finding = number(finding, "noDriveTypeAutoRun", &autorun.machine);
    let finding = number(finding, "userNoDriveTypeAutoRun", &autorun.user);
    number(finding, "userAutoPlayOff", &autorun.user_switch)
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALONE: Scope = Scope {
        system: false,
        others: false,
    };
    const SHARED: Scope = Scope {
        system: false,
        others: true,
    };
    const SYSTEM: Scope = Scope {
        system: true,
        others: true,
    };

    fn saver() -> Saver {
        Saver {
            active: Read::Value(1),
            password: Read::Value(1),
            timeout: Read::Value(600),
            program: Read::Value("scrnsave.scr".into()),
            machine_lock: Read::Missing,
        }
    }

    #[test]
    fn a_screen_saver_within_ten_minutes_with_a_password_is_good() {
        let status = |saver| judge_saver("W-47", saver, ALONE).status;
        assert_eq!(status(saver()), Status::Good);
        let vulnerable = [
            Saver {
                timeout: Read::Value(601),
                ..saver()
            },
            Saver {
                timeout: Read::Value(0),
                ..saver()
            },
            Saver {
                password: Read::Missing,
                ..saver()
            },
            Saver {
                password: Read::Value(0),
                ..saver()
            },
            Saver {
                active: Read::Value(0),
                ..saver()
            },
            Saver {
                program: Read::Missing,
                ..saver()
            },
            Saver {
                program: Read::Value(" ".into()),
                ..saver()
            },
        ];
        for case in vulnerable {
            assert_eq!(status(case), Status::Vulnerable);
        }
        assert_eq!(
            status(Saver {
                timeout: Read::Missing,
                ..saver()
            }),
            Status::Manual
        );
        assert_eq!(
            status(Saver {
                password: Read::Failed(5),
                ..saver()
            }),
            Status::Unreadable
        );
    }

    #[test]
    fn unchecked_accounts_keep_the_screen_saver_from_being_good() {
        let shared = judge_saver("PC-16", saver(), SHARED);
        assert_eq!((shared.status, shared.partial), (Status::Unreadable, true));
        assert_eq!(shared.reason, Some("otherUsersUnchecked"));
        let off = Saver {
            active: Read::Value(0),
            ..saver()
        };
        let off = judge_saver("PC-16", off, SHARED);
        assert_eq!((off.status, off.partial), (Status::Vulnerable, true));
        let system = judge_saver("PC-16", saver(), SYSTEM);
        assert_eq!(system.status, Status::Unreadable);
    }

    #[test]
    fn autorun_is_vulnerable_unless_media_are_covered() {
        let judge = |machine, user, user_switch, scope| {
            let autorun = AutoRun {
                machine,
                user,
                user_switch,
            };
            judge_autorun(autorun, scope).status
        };
        let none = || Read::Missing;
        assert_eq!(
            judge(Read::Value(255), none(), none(), SYSTEM),
            Status::Manual
        );
        assert_eq!(
            judge(Read::Value(0x24), none(), none(), SHARED),
            Status::Manual
        );
        assert_eq!(judge(none(), none(), none(), ALONE), Status::Vulnerable);
        assert_eq!(
            judge(Read::Value(0x91), Read::Value(255), none(), ALONE),
            Status::Vulnerable
        );
        assert_eq!(
            judge(none(), Read::Value(0x20), none(), ALONE),
            Status::Vulnerable
        );
        assert_eq!(
            judge(none(), Read::Value(255), none(), ALONE),
            Status::Manual
        );
        assert_eq!(judge(none(), none(), Read::Value(1), ALONE), Status::Manual);
        assert_eq!(
            judge(none(), none(), Read::Value(1), SHARED),
            Status::Unreadable
        );
        assert_eq!(
            judge(Read::Failed(5), none(), none(), ALONE),
            Status::Unreadable
        );
        assert_eq!(judge(none(), none(), none(), SYSTEM), Status::Unreadable);
    }
}
