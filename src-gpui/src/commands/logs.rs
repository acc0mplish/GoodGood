//! The host side of the logs page: the native file dialogs and saving event
//! logs. Paths, channel names, queries and contents are never logged.

use std::fs;
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};

use goodgood_core::{
    event_log::{Failure, Source, channels},
    tr,
};
use serde::Serialize;
use windows::Win32::Security::Cryptography::{BCRYPT_USE_SYSTEM_PREFERRED_RNG, BCryptGenRandom};

const TEMPORARY_TRIES: u32 = 1000;

/// What came of choosing a file and writing it.
#[derive(Debug, Serialize, PartialEq, Eq)]
#[serde(tag = "state", rename_all = "camelCase")]
#[allow(clippy::enum_variant_names)]
pub enum Saved {
    Cancelled,
    Saved {
        path: String,
    },
    Failed {
        reason: &'static str,
        code: Option<u32>,
    },
}

fn failed(reason: &'static str, code: Option<u32>) -> Saved {
    Saved::Failed { reason, code }
}

/// Replaces what Windows refuses in a file name and limits its length.
fn clean_name(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .map(|c| {
            if c.is_control() || r#"\/:*?"<>|"#.contains(c) {
                '_'
            } else {
                c
            }
        })
        .take(100)
        .collect();
    if cleaned.is_empty() {
        "log".to_owned()
    } else {
        cleaned
    }
}

/// Exactly one of a channel and a file names the source.
fn source_of(channel: Option<String>, file: Option<String>) -> Result<Source, Saved> {
    match (channel, file) {
        (Some(channel), None) => Ok(Source::Channel(channel)),
        (None, Some(file)) => Ok(Source::File(PathBuf::from(file))),
        _ => Err(failed("invalid", None)),
    }
}

fn same_file(original: &Path, target: &Path) -> bool {
    match (fs::canonicalize(original), fs::canonicalize(target)) {
        (Ok(original), Ok(target)) => original == target,
        _ => false,
    }
}

fn io_failure(error: &io::Error) -> Saved {
    if error.kind() == io::ErrorKind::PermissionDenied {
        failed("denied", None)
    } else {
        failed("other", error.raw_os_error().map(|code| code as u32))
    }
}

fn export_failure(failure: Failure) -> Saved {
    match failure {
        Failure::Denied => failed("denied", None),
        Failure::Missing => failed("missing", None),
        Failure::Query => failed("query", None),
        Failure::Other(code) => failed("other", Some(code)),
    }
}

/// A temporary name beside the target; both writers try these in order.
fn temporary(target: &Path, attempt: u32) -> Option<PathBuf> {
    let name = target.file_name()?;
    Some(target.with_file_name(format!(
        "{}.{}-{}.tmp",
        name.to_string_lossy(),
        std::process::id(),
        attempt
    )))
}

/// Writes to a new temporary beside the target and syncs it.
fn write_temporary(target: &Path, content: &[u8]) -> io::Result<PathBuf> {
    for attempt in 0..TEMPORARY_TRIES {
        let Some(path) = temporary(target, attempt) else {
            break;
        };
        let opened = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path);
        let mut file = match opened {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        };
        let written = file.write_all(content).and_then(|()| file.sync_all());
        drop(file);
        if let Err(error) = written {
            let _ = fs::remove_file(&path);
            return Err(error);
        }
        return Ok(path);
    }
    Err(io::Error::from(io::ErrorKind::AlreadyExists))
}

/// Replaces the target only after the new contents are safely written.
fn replace(target: &Path, content: &[u8]) -> Saved {
    let temporary = match write_temporary(target, content) {
        Ok(temporary) => temporary,
        Err(error) => return io_failure(&error),
    };
    if let Err(error) = fs::rename(&temporary, target) {
        let _ = fs::remove_file(&temporary);
        return io_failure(&error);
    }
    Saved::Saved {
        path: target.display().to_string(),
    }
}

fn random_name() -> io::Result<String> {
    let mut bytes = [0u8; 16];
    let status = unsafe { BCryptGenRandom(None, &mut bytes, BCRYPT_USE_SYSTEM_PREFERRED_RNG) };
    if status.is_err() {
        return Err(io::Error::other("random name unavailable"));
    }
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut name = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        name.push(HEX[usize::from(byte >> 4)] as char);
        name.push(HEX[usize::from(byte & 0x0f)] as char);
    }
    Ok(name)
}

fn unique_directory(parent: &Path) -> io::Result<PathBuf> {
    for _ in 0..TEMPORARY_TRIES {
        let directory = parent.join(format!("goodgood-evtx-{}", random_name()?));
        match fs::create_dir(&directory) {
            Ok(()) => return Ok(directory),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        }
    }
    Err(io::Error::from(io::ErrorKind::AlreadyExists))
}

fn unique_export_path(directory: &Path) -> io::Result<PathBuf> {
    for _ in 0..TEMPORARY_TRIES {
        let path = directory.join(format!("{}.evtx", random_name()?));
        match fs::symlink_metadata(&path) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(path),
            Ok(_) => continue,
            Err(error) => return Err(error),
        }
    }
    Err(io::Error::from(io::ErrorKind::AlreadyExists))
}

/// Exports into a new random directory and moves the result into place,
/// because Event Log cannot write into a file that exists and the temporary
/// path must not be predictable or raced through a pre-created link.
fn export_to(source: &Source, target: &Path, query: &str) -> Saved {
    if let Source::File(original) = source
        && same_file(original, target)
    {
        return failed("sameFile", None);
    }
    let parent = target
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let directory = match unique_directory(parent) {
        Ok(directory) => directory,
        Err(error) => return io_failure(&error),
    };
    let temporary = match unique_export_path(&directory) {
        Ok(path) => path,
        Err(error) => {
            let _ = fs::remove_dir(&directory);
            return io_failure(&error);
        }
    };
    let outcome = match channels::export(source, query, &temporary) {
        Ok(()) => match fs::rename(&temporary, target) {
            Ok(()) => Saved::Saved {
                path: target.display().to_string(),
            },
            Err(error) => {
                let _ = fs::remove_file(&temporary);
                io_failure(&error)
            }
        },
        Err(failure) => {
            let _ = fs::remove_file(&temporary);
            export_failure(failure)
        }
    };
    let _ = fs::remove_dir(&directory);
    outcome
}

/// Writes the outcome to the diagnostics: success, reason and code only.
fn finish(outcome: Saved) -> Saved {
    match &outcome {
        Saved::Cancelled => log::info!("logs file; ok=false; reason=cancelled; code=none"),
        Saved::Saved { .. } => log::info!("logs file; ok=true; reason=none; code=none"),
        Saved::Failed { reason, code } => {
            let code = match code {
                Some(code) => code.to_string(),
                None => "none".to_owned(),
            };
            log::warn!("logs file; ok=false; reason={reason}; code={code}");
        }
    }
    outcome
}

/// Picks one or more event or text log files, or None when the dialog is
/// cancelled.
pub(super) fn pick_open() -> Option<Vec<String>> {
    rfd::FileDialog::new()
        .set_title(tr!("logs.file.openTitle"))
        .add_filter(tr!("logs.file.openLogsFilter"), &["evtx", "log", "txt"])
        .add_filter(tr!("logs.file.openEvtxFilter"), &["evtx"])
        .add_filter(tr!("logs.file.openTextFilter"), &["log", "txt"])
        .add_filter(tr!("logs.file.openAnyFilter"), &["*"])
        .pick_files()
        .map(|paths| {
            paths
                .into_iter()
                .map(|path| path.to_string_lossy().into_owned())
                .collect()
        })
}

/// Saves CSV text to a chosen file; the dialog already asked about replacing it.
pub(super) fn save_csv(name: String, content: String) -> Saved {
    let Some(target) = rfd::FileDialog::new()
        .set_title(tr!("logs.file.saveCsvTitle"))
        .add_filter(tr!("logs.file.csvFilter"), &["csv"])
        .set_file_name(clean_name(&name))
        .save_file()
    else {
        return finish(Saved::Cancelled);
    };
    let outcome = replace(&target, content.as_bytes());
    finish(outcome)
}

/// Exports a channel or an event log file to a chosen `.evtx` file.
pub(super) fn save_evtx(
    name: String,
    channel: Option<String>,
    file: Option<String>,
    query: String,
) -> Saved {
    let source = match source_of(channel, file) {
        Ok(source) => source,
        Err(outcome) => return finish(outcome),
    };
    let Some(target) = rfd::FileDialog::new()
        .set_title(tr!("logs.file.saveEvtxTitle"))
        .add_filter(tr!("logs.file.evtxFilter"), &["evtx"])
        .set_file_name(clean_name(&name))
        .save_file()
    else {
        return finish(Saved::Cancelled);
    };
    finish(export_to(&source, &target, &query))
}

#[cfg(test)]
mod tests {
    use super::{Saved, clean_name, export_to, replace, source_of, temporary};
    use goodgood_core::event_log::{Level, Source, reader};
    use std::ffi::OsString;
    use std::path::PathBuf;
    use std::sync::atomic::AtomicBool;

    struct Scratch(PathBuf);
    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn scratch(label: &str) -> Scratch {
        let root = std::env::temp_dir().join(format!(
            "goodgood-logs-{label}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&root).unwrap();
        Scratch(root)
    }

    #[test]
    fn names_lose_parts_windows_refuses() {
        assert_eq!(
            clean_name("a\\b/c:d*e?f\"g<h>i|j\u{7}k"),
            "a_b_c_d_e_f_g_h_i_j_k"
        );
        assert_eq!(clean_name(&"x".repeat(150)), "x".repeat(100));
        assert_eq!(clean_name(""), "log");
    }

    #[test]
    fn a_failed_save_keeps_the_original_and_leaves_no_temporary() {
        let dir = scratch("failed");
        let target = dir.0.join("saved.csv");
        std::fs::create_dir(&target).unwrap();
        std::fs::write(target.join("keep"), b"original").unwrap();
        assert!(matches!(replace(&target, b"new"), Saved::Failed { .. }));
        assert_eq!(std::fs::read(target.join("keep")).unwrap(), b"original");
        assert_eq!(std::fs::read_dir(&dir.0).unwrap().count(), 1);

        let blocker = dir.0.join("blocker");
        std::fs::write(&blocker, b"original").unwrap();
        let outcome = replace(&blocker.join("saved.csv"), b"new");
        assert!(matches!(outcome, Saved::Failed { .. }));
        assert_eq!(std::fs::read(&blocker).unwrap(), b"original");
        assert_eq!(std::fs::read_dir(&dir.0).unwrap().count(), 2);
    }

    #[test]
    fn an_existing_temporary_is_kept_and_another_number_is_used() {
        let dir = scratch("existing");
        let target = dir.0.join("saved.csv");
        std::fs::write(&target, b"old").unwrap();
        let used = temporary(&target, 0).unwrap();
        std::fs::write(&used, b"other").unwrap();
        assert!(matches!(replace(&target, b"new"), Saved::Saved { .. }));
        assert_eq!(std::fs::read(&used).unwrap(), b"other");
        assert_eq!(std::fs::read(&target).unwrap(), b"new");
    }

    #[test]
    fn exactly_one_source_is_required() {
        let invalid = || Saved::Failed {
            reason: "invalid",
            code: None,
        };
        assert_eq!(
            source_of(Some("System".into()), Some("open.evtx".into())),
            Err(invalid())
        );
        assert_eq!(source_of(None, None), Err(invalid()));
        assert_eq!(
            source_of(Some("System".into()), None),
            Ok(Source::Channel("System".into()))
        );
        assert_eq!(
            source_of(None, Some("open.evtx".into())),
            Ok(Source::File(PathBuf::from("open.evtx")))
        );
    }

    #[test]
    fn the_open_file_is_not_overwritten() {
        let dir = scratch("same");
        let file = dir.0.join("open.evtx");
        std::fs::write(&file, b"original").unwrap();
        let outcome = export_to(&Source::File(file.clone()), &file, "*");
        assert_eq!(
            outcome,
            Saved::Failed {
                reason: "sameFile",
                code: None
            }
        );
        assert_eq!(std::fs::read(&file).unwrap(), b"original");
    }

    #[test]
    fn export_directories_are_unpredictable_and_fresh() {
        let dir = scratch("unique");
        let first = super::unique_directory(&dir.0).unwrap();
        let second = super::unique_directory(&dir.0).unwrap();
        assert_ne!(first, second);
        assert!(first.is_dir());
        assert!(second.is_dir());
        let path = super::unique_export_path(&first).unwrap();
        assert!(matches!(
            std::fs::symlink_metadata(&path),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound
        ));
        let _ = std::fs::remove_dir_all(&first);
        let _ = std::fs::remove_dir_all(&second);
    }

    #[test]
    fn a_system_error_log_replaces_a_file_and_leaves_no_temporary() {
        let dir = scratch("system");
        let target = dir.0.join("saved.evtx");
        std::fs::write(&target, b"old").unwrap();
        let outcome = export_to(
            &Source::Channel("System".into()),
            &target,
            "*[System[(Level=2)]]",
        );
        assert_eq!(
            outcome,
            Saved::Saved {
                path: target.display().to_string()
            }
        );
        let mut events = Vec::new();
        reader::read(
            &Source::File(target.clone()),
            "*",
            500,
            &AtomicBool::new(false),
            |batch| events.extend(batch),
        )
        .unwrap();
        assert!(events.iter().all(|event| event.level == Level::Error));
        let leftovers: Vec<OsString> = std::fs::read_dir(&dir.0)
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        assert_eq!(leftovers, vec![OsString::from("saved.evtx")]);
    }
}
