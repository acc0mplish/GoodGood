//! W-44 to W-64 and PC-12 to PC-18: security options, files and the firewall.

mod access;
mod native;
mod policy;
mod protection;
mod storage;
mod user;

use super::super::context::Context;
use super::super::registry::Read;
use super::super::{Fact, FactValue, Finding, Status};

pub(super) fn server(context: &Context) -> Vec<Finding> {
    vec![
        policy::remote_registry(context),
        protection::antivirus_installed(context),
        access::sam_file(),
        user::screen_saver("W-47"),
        policy::shutdown_without_logon(),
        access::remote_shutdown(),
        policy::crash_on_audit_fail(),
        policy::anonymous_enumeration(),
        policy::auto_logon("W-52"),
        policy::removable_media(),
        policy::dos_defense(),
        policy::printer_drivers(),
        policy::smb_sessions(),
        policy::legal_notice(),
        access::home_directories(),
        policy::lan_manager(context),
        policy::secure_channel(),
        storage::file_systems(),
        storage::startup_programs(),
        access::clock_skew(context),
        protection::firewall(context, "W-64"),
    ]
}

pub(super) fn pc(context: &Context) -> Vec<Finding> {
    let mut found = vec![policy::auto_logon("PC-12")];
    found.extend(protection::antivirus_state());
    found.extend([
        protection::firewall(context, "PC-15"),
        user::screen_saver("PC-16"),
        user::autorun(),
        policy::remote_assistance(),
    ]);
    found
}

/// Each condition is met, broken, or `None` when it could not be read. One
/// broken condition is enough; otherwise one unread condition keeps the item
/// from being good.
fn verdict(id: &'static str, conditions: &[Option<bool>]) -> Finding {
    let status = if conditions.contains(&Some(false)) {
        Status::Vulnerable
    } else if conditions.contains(&None) {
        Status::Unreadable
    } else {
        Status::Good
    };
    let finding = Finding::new(id, status);
    if conditions.contains(&None) && conditions.iter().any(Option::is_some) {
        finding.partial()
    } else {
        finding
    }
}

/// Turns a good result into one a person has to decide.
fn undecided(finding: Finding, reason: &'static str) -> Finding {
    if finding.status == Status::Good {
        Finding {
            status: Status::Manual,
            ..finding
        }
        .because(reason)
    } else {
        finding
    }
}

/// Whether the value, or the Windows default in its place, satisfies `good`.
fn holds<T>(read: &Read<T>, default: T, good: impl FnOnce(&T) -> bool) -> Option<bool> {
    match read {
        Read::Value(value) => Some(good(value)),
        Read::Missing => Some(good(&default)),
        Read::Failed(_) => None,
    }
}

/// Adds the value as evidence; a failed read has none to show.
fn number(finding: Finding, key: &'static str, read: &Read<u32>) -> Finding {
    match read {
        Read::Value(value) => finding.fact(Fact::new(key, FactValue::Number((*value).into()))),
        Read::Missing => finding.fact(Fact::new(key, FactValue::Missing)),
        Read::Failed(_) => finding,
    }
}

fn flag(finding: Finding, key: &'static str, value: Option<bool>) -> Finding {
    match value {
        Some(value) => finding.fact(Fact::new(key, FactValue::Flag(value))),
        None => finding,
    }
}

const ACCESS_DENIED: u32 = 5;

fn unread(id: &'static str, code: u32) -> Finding {
    let finding = Finding::new(id, Status::Unreadable);
    if code == ACCESS_DENIED {
        finding.because("needsAdministrator")
    } else {
        finding
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_broken_condition_wins_and_an_unread_one_is_never_good() {
        let status = |conditions: &[Option<bool>]| {
            let finding = verdict("W-50", conditions);
            (finding.status, finding.partial)
        };
        assert_eq!(status(&[Some(true)]), (Status::Good, false));
        assert_eq!(status(&[Some(false), None]), (Status::Vulnerable, true));
        assert_eq!(status(&[Some(true), None]), (Status::Unreadable, true));
        assert_eq!(status(&[None]), (Status::Unreadable, false));
    }

    #[test]
    fn a_missing_value_is_judged_by_the_default_and_a_failed_one_is_not() {
        assert_eq!(holds(&Read::Missing, 0, |v| *v == 0), Some(true));
        assert_eq!(holds(&Read::Missing, 1, |v| *v == 0), Some(false));
        assert_eq!(holds(&Read::Failed(5), 0, |v| *v == 0), None);
    }
}
