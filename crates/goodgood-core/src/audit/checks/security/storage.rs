//! File systems (W-61) and startup entries (W-62).

use windows::Win32::System::Registry::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE};

use super::super::super::registry::Read;
use super::super::super::{Fact, FactValue, Finding, Status};
use super::native;

pub(super) fn file_systems() -> Finding {
    judge_file_systems(native::fixed_volumes())
}

/// NTFS and ReFS keep access lists; the FAT family does not.
fn judge_file_systems(volumes: Vec<(String, Result<String, u32>)>) -> Finding {
    let mut listed = Vec::new();
    let (mut fat, mut unread, mut unknown) = (false, 0, false);
    for (drive, system) in &volumes {
        let Ok(system) = system else {
            unread += 1;
            continue;
        };
        match system.to_ascii_uppercase().as_str() {
            "NTFS" | "REFS" => {}
            "FAT" | "FAT32" | "EXFAT" => fat = true,
            _ => unknown = true,
        }
        listed.push(format!("{drive} {system}"));
    }
    let status = if fat {
        Status::Vulnerable
    } else if unread > 0 || listed.is_empty() {
        Status::Unreadable
    } else if unknown {
        Status::Manual
    } else {
        Status::Good
    };
    let mut finding = Finding::new("W-61", status);
    if status == Status::Manual {
        finding = finding.because("unrecognizedFileSystem");
    }
    if unread > 0 && !listed.is_empty() {
        finding = finding.partial();
    }
    finding.fact(Fact::new("volumeFileSystems", FactValue::List(listed)))
}

pub(super) fn startup_programs() -> Finding {
    const RUN: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
    let others = match (native::current_sid(), native::profile_sids()) {
        (Some(current), Some(profiles)) => profiles.iter().any(|sid| *sid != current),
        _ => true,
    };
    judge_startup(
        [
            native::value_names(HKEY_LOCAL_MACHINE, RUN),
            native::value_names(
                HKEY_LOCAL_MACHINE,
                r"Software\WOW6432Node\Microsoft\Windows\CurrentVersion\Run",
            ),
            native::value_names(HKEY_CURRENT_USER, RUN),
            native::startup_folder("ProgramData"),
            native::startup_folder("APPDATA"),
        ],
        others,
    )
}

/// Whether the list is reviewed regularly is not something Windows records, so
/// this only gathers the list.
fn judge_startup(sources: [Read<Vec<String>>; 5], others: bool) -> Finding {
    let mut names = Vec::new();
    let mut failed = false;
    for source in sources {
        match source {
            Read::Value(found) => names.extend(found),
            Read::Missing => {}
            Read::Failed(_) => failed = true,
        }
    }
    let mut finding = Finding::new("W-62", Status::Manual).because("reviewRequired");
    if failed || others {
        finding = finding.partial();
    }
    finding
        .fact(Fact::new(
            "startupEntryCount",
            FactValue::Number(names.len() as i64),
        ))
        .fact(Fact::sensitive("startupEntries", FactValue::List(names)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn w61_fat_is_vulnerable_and_an_unread_volume_is_not_good() {
        let judge = |systems: &[Result<&str, u32>]| {
            let volumes = systems
                .iter()
                .map(|system| ("C:".to_owned(), system.map(str::to_owned)))
                .collect();
            let finding = judge_file_systems(volumes);
            (finding.status, finding.partial)
        };
        assert_eq!(judge(&[Ok("NTFS"), Ok("ReFS")]), (Status::Good, false));
        assert_eq!(
            judge(&[Ok("NTFS"), Ok("FAT32")]),
            (Status::Vulnerable, false)
        );
        assert_eq!(judge(&[Ok("exFAT"), Err(21)]), (Status::Vulnerable, true));
        assert_eq!(judge(&[Ok("NTFS"), Err(21)]), (Status::Unreadable, true));
        assert_eq!(judge(&[]), (Status::Unreadable, false));
        assert_eq!(judge(&[Ok("CSVFS")]), (Status::Manual, false));
    }

    #[test]
    fn w62_is_always_a_persons_call() {
        let sources = || {
            [
                Read::Value(vec!["a".to_owned()]),
                Read::Missing,
                Read::Missing,
                Read::Missing,
                Read::Missing,
            ]
        };
        let alone = judge_startup(sources(), false);
        assert_eq!((alone.status, alone.partial), (Status::Manual, false));
        assert!(judge_startup(sources(), true).partial);
        assert!(alone.facts.iter().any(|fact| fact.sensitive));
    }
}
