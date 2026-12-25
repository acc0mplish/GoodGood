//! Items about who may do or read something: file access lists, user rights
//! and the domain's Kerberos policy.

use super::super::super::context::{Context, Domain};
use super::super::super::registry::Read;
use super::super::super::{Fact, FactValue, Finding, Status};
use super::native::{self, Dacl, Directories};
use super::{undecided, unread, verdict};

const SYSTEM: &str = "S-1-5-18";
const ADMINISTRATORS: &str = "S-1-5-32-544";
const EVERYONE: &str = "S-1-1-0";

fn accounts(key: &'static str, sids: Vec<String>) -> Fact {
    Fact::sensitive(key, FactValue::List(sids))
}

pub(super) fn sam_file() -> Finding {
    let access = native::sam_path().map_or(Err(0), |path| native::dacl(&path));
    judge_sam(access)
}

/// Only Administrators and SYSTEM may be granted anything.
fn judge_sam(access: Result<Dacl, u32>) -> Finding {
    let access = match access {
        Ok(access) => access,
        Err(code) => return unread("W-46", code),
    };
    let mut others: Vec<String> = access
        .allow
        .iter()
        .filter(|ace| !ace.inherit_only && ace.mask != 0)
        .filter(|ace| ace.sid != SYSTEM && ace.sid != ADMINISTRATORS)
        .map(|ace| ace.sid.clone())
        .collect();
    others.sort();
    others.dedup();
    let mut finding = verdict("W-46", &[Some(!access.null && others.is_empty())]);
    if access.unknown {
        finding = undecided(finding, "unrecognizedAccessEntry");
    }
    finding.fact(accounts("otherAccounts", others))
}

pub(super) fn remote_shutdown() -> Finding {
    judge_remote_shutdown(native::accounts_with_right("SeRemoteShutdownPrivilege"))
}

fn judge_remote_shutdown(holders: Result<Vec<String>, u32>) -> Finding {
    match holders {
        Ok(holders) => verdict(
            "W-49",
            &[Some(holders.iter().all(|sid| sid == ADMINISTRATORS))],
        )
        .fact(accounts("remoteShutdownAccounts", holders)),
        Err(code) => unread("W-49", code),
    }
}

pub(super) fn home_directories() -> Finding {
    judge_home_directories(native::home_directories())
}

fn judge_home_directories(directories: Result<Directories, u32>) -> Finding {
    let directories = match directories {
        Ok(directories) => directories,
        Err(code) => return unread("W-58", code),
    };
    let mut open = Vec::new();
    let mut checked = 0;
    let mut failed = 0;
    let mut denied = false;
    let mut unknown = false;
    for (path, access) in directories.entries {
        match access {
            Ok(access) => {
                checked += 1;
                unknown |= access.unknown;
                // An entry for the children alone still opens what is inside.
                if access.null
                    || access
                        .allow
                        .iter()
                        .any(|ace| ace.sid == EVERYONE && ace.mask != 0)
                {
                    open.push(path);
                }
            }
            Err(code) => {
                failed += 1;
                denied |= code == super::ACCESS_DENIED;
            }
        }
    }
    let complete = failed == 0 && !directories.truncated;
    let status = if !open.is_empty() {
        Status::Vulnerable
    } else if !complete {
        Status::Unreadable
    } else if unknown {
        Status::Manual
    } else {
        Status::Good
    };
    let mut finding = Finding::new("W-58", status);
    if status == Status::Unreadable && denied {
        finding = finding.because("needsAdministrator");
    }
    if status == Status::Manual {
        finding = finding.because("unrecognizedAccessEntry");
    }
    if !complete && checked > 0 {
        finding = finding.partial();
    }
    finding
        .fact(Fact::new(
            "homeDirectoriesChecked",
            FactValue::Number(checked),
        ))
        .fact(Fact::new(
            "homeDirectoriesUnread",
            FactValue::Number(failed),
        ))
        .fact(Fact::sensitive(
            "everyoneAccessDirectories",
            FactValue::List(open),
        ))
}

pub(super) fn clock_skew(context: &Context) -> Finding {
    match context.domain {
        Domain::Controller => judge_clock_skew(native::clock_skew()),
        Domain::Unknown => Finding::new("W-63", Status::Unreadable),
        Domain::Member | Domain::Standalone => {
            Finding::new("W-63", Status::NotApplicable).because("notDomainController")
        }
    }
}

/// At most five minutes, which is also the default. The value is in 100 ns
/// units.
fn judge_clock_skew(skew: Read<i64>) -> Finding {
    const MINUTE: u64 = 600_000_000;
    match skew {
        Read::Value(ticks) => {
            verdict("W-63", &[Some(ticks.unsigned_abs() <= 5 * MINUTE)]).fact(Fact::new(
                "maxClockSkewMinutes",
                FactValue::Number((ticks.unsigned_abs() / MINUTE) as i64),
            ))
        }
        Read::Missing => Finding::new("W-63", Status::Good)
            .because("defaultValue")
            .fact(Fact::new("maxClockSkewMinutes", FactValue::Missing)),
        Read::Failed(code) => unread("W-63", code),
    }
}

#[cfg(test)]
mod tests {
    use super::super::native::Ace;
    use super::*;

    fn access(sids: &[&str]) -> Dacl {
        Dacl {
            allow: sids
                .iter()
                .map(|sid| Ace {
                    sid: (*sid).to_owned(),
                    mask: 1,
                    inherit_only: false,
                })
                .collect(),
            ..Dacl::default()
        }
    }

    #[test]
    fn w46_allows_only_administrators_and_system() {
        let status = |access| judge_sam(access).status;
        assert_eq!(status(Ok(access(&[SYSTEM, ADMINISTRATORS]))), Status::Good);
        assert_eq!(
            status(Ok(access(&[SYSTEM, "S-1-5-32-545"]))),
            Status::Vulnerable
        );
        let null = Dacl {
            null: true,
            ..Dacl::default()
        };
        assert_eq!(status(Ok(null)), Status::Vulnerable);
        let unknown = Dacl {
            unknown: true,
            ..access(&[SYSTEM])
        };
        assert_eq!(status(Ok(unknown)), Status::Manual);
        assert_eq!(judge_sam(Err(5)).reason, Some("needsAdministrator"));
        assert_eq!(status(Err(5)), Status::Unreadable);
    }

    #[test]
    fn w49_allows_only_administrators() {
        let status = |holders: &[&str]| {
            judge_remote_shutdown(Ok(holders.iter().map(|sid| (*sid).to_owned()).collect())).status
        };
        assert_eq!(status(&[ADMINISTRATORS]), Status::Good);
        assert_eq!(status(&[]), Status::Good);
        assert_eq!(
            status(&[ADMINISTRATORS, "S-1-5-32-549"]),
            Status::Vulnerable
        );
        assert_eq!(judge_remote_shutdown(Err(5)).status, Status::Unreadable);
    }

    #[test]
    fn w58_is_vulnerable_for_everyone_and_partial_for_unread_folders() {
        let judge = |entries: Vec<Result<Dacl, u32>>| {
            let finding = judge_home_directories(Ok(Directories {
                entries: entries
                    .into_iter()
                    .map(|access| (r"C:\Users\a".to_owned(), access))
                    .collect(),
                truncated: false,
            }));
            (finding.status, finding.partial)
        };
        assert_eq!(judge(vec![Ok(access(&[SYSTEM]))]), (Status::Good, false));
        assert_eq!(
            judge(vec![Ok(access(&[EVERYONE])), Err(5)]),
            (Status::Vulnerable, true)
        );
        assert_eq!(
            judge(vec![Ok(access(&[SYSTEM])), Err(5)]),
            (Status::Unreadable, true)
        );
        assert_eq!(judge(vec![Err(5)]), (Status::Unreadable, false));
        assert_eq!(judge_home_directories(Err(0)).status, Status::Unreadable);
    }

    #[test]
    fn w63_allows_at_most_five_minutes() {
        let status = |minutes: i64| judge_clock_skew(Read::Value(minutes * 600_000_000)).status;
        assert_eq!(status(5), Status::Good);
        assert_eq!(status(6), Status::Vulnerable);
        assert_eq!(status(-5), Status::Good);
        assert_eq!(judge_clock_skew(Read::Missing).status, Status::Good);
        assert_eq!(judge_clock_skew(Read::Failed(5)).status, Status::Unreadable);
    }
}
