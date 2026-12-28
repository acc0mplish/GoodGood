//! The host side of the history page export: native save dialogs and
//! streaming CSV files. Paths and process names are never logged.

use std::fs::{self, File, OpenOptions};
use std::io::{self, BufWriter, Write};
use std::path::{Path, PathBuf};

use goodgood_core::{history, tr};
use serde::Serialize;

const TEMPORARY_TRIES: u32 = 1000;

/// What came of choosing files and writing the export.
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

fn io_failure(error: &io::Error) -> Saved {
    if error.kind() == io::ErrorKind::PermissionDenied {
        failed("denied", None)
    } else {
        failed("other", error.raw_os_error().map(|code| code as u32))
    }
}

fn temporary(target: &Path, attempt: u32) -> Option<PathBuf> {
    let name = target.file_name()?;
    Some(target.with_file_name(format!(
        "{}.{}-{}.tmp",
        name.to_string_lossy(),
        std::process::id(),
        attempt
    )))
}

fn create_temporary(target: &Path) -> io::Result<(PathBuf, File)> {
    for attempt in 0..TEMPORARY_TRIES {
        let Some(path) = temporary(target, attempt) else {
            break;
        };
        match OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(file) => return Ok((path, file)),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        }
    }
    Err(io::Error::from(io::ErrorKind::AlreadyExists))
}

fn backup_existing(target: &Path) -> io::Result<Option<PathBuf>> {
    match fs::symlink_metadata(target) {
        Ok(_) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    }
    let name = target
        .file_name()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "target has no name"))?;
    let parent = target
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    for attempt in 0..TEMPORARY_TRIES {
        let backup = parent.join(format!(
            "{}.{}-{}.bak",
            name.to_string_lossy(),
            std::process::id(),
            attempt
        ));
        match fs::symlink_metadata(&backup) {
            Ok(_) => continue,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
        fs::rename(target, &backup)?;
        return Ok(Some(backup));
    }
    Err(io::Error::from(io::ErrorKind::AlreadyExists))
}

/// Puts the first target back as it was; `None` means it did not exist.
fn restore_target(target: &Path, backup: Option<&Path>) -> io::Result<()> {
    match backup {
        Some(backup) => {
            let _ = fs::remove_file(target);
            fs::rename(backup, target)
        }
        None => match fs::remove_file(target) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(error),
        },
    }
}

fn target_key(path: &Path) -> Option<(PathBuf, String)> {
    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    Some((
        fs::canonicalize(parent).ok()?,
        path.file_name()?.to_string_lossy().to_lowercase(),
    ))
}

fn same_target(a: &Path, b: &Path) -> bool {
    a == b || target_key(a).is_some_and(|key| target_key(b) == Some(key))
}

/// Writes both temporary files, then replaces both targets together, restoring
/// the first target if the second rename fails.
fn write_export(
    dir: &Path,
    from: i64,
    to: i64,
    system_target: &Path,
    process_target: &Path,
) -> Saved {
    if same_target(system_target, process_target) {
        return failed("sameFile", None);
    }
    let (system_temp, system_file) = match create_temporary(system_target) {
        Ok(value) => value,
        Err(error) => return io_failure(&error),
    };
    let (process_temp, process_file) = match create_temporary(process_target) {
        Ok(value) => value,
        Err(error) => {
            let _ = fs::remove_file(&system_temp);
            return io_failure(&error);
        }
    };
    let written = (|| -> io::Result<()> {
        let mut systems = BufWriter::new(system_file);
        let mut processes = BufWriter::new(process_file);
        history::export_csv(dir, from, to, &mut systems, &mut processes)?;
        systems.flush()?;
        processes.flush()?;
        let systems = systems.into_inner().map_err(|error| error.into_error())?;
        let processes = processes.into_inner().map_err(|error| error.into_error())?;
        systems.sync_all()?;
        processes.sync_all()
    })();
    if let Err(error) = written {
        let _ = fs::remove_file(&system_temp);
        let _ = fs::remove_file(&process_temp);
        return io_failure(&error);
    }
    let backup = match backup_existing(system_target) {
        Ok(backup) => backup,
        Err(error) => {
            let _ = fs::remove_file(&system_temp);
            let _ = fs::remove_file(&process_temp);
            return io_failure(&error);
        }
    };
    if let Err(error) = fs::rename(&system_temp, system_target) {
        let _ = fs::remove_file(&system_temp);
        let _ = fs::remove_file(&process_temp);
        let _ = restore_target(system_target, backup.as_deref());
        return io_failure(&error);
    }
    if let Err(error) = fs::rename(&process_temp, process_target) {
        let _ = fs::remove_file(&process_temp);
        // The first target was already replaced; put it back so a failed
        // export never changes only one of the two files.
        let _ = restore_target(system_target, backup.as_deref());
        return io_failure(&error);
    }
    if let Some(backup) = backup {
        let _ = fs::remove_file(backup);
    }
    Saved::Saved {
        path: system_target.display().to_string(),
    }
}

/// Writes the outcome to the diagnostics: result, reason and code only.
fn finish(outcome: Saved) -> Saved {
    match &outcome {
        Saved::Cancelled => log::info!("history export; ok=false; reason=cancelled; code=none"),
        Saved::Saved { .. } => log::info!("history export; ok=true; reason=none; code=none"),
        Saved::Failed { reason, code } => {
            let code = match code {
                Some(code) => code.to_string(),
                None => "none".to_owned(),
            };
            log::warn!("history export; ok=false; reason={reason}; code={code}");
        }
    }
    outcome
}

fn pick_save(title: String, name: String) -> Option<PathBuf> {
    rfd::FileDialog::new()
        .set_title(title)
        .add_filter(tr!("history.export.csvFilter"), &["csv"])
        .set_file_name(name)
        .save_file()
}

pub(crate) fn export(dir: &Path, from: i64, to: i64) -> Saved {
    if to < from {
        return finish(failed("invalid", None));
    }
    let Some(system_target) = pick_save(
        tr!("history.export.systemTitle"),
        tr!("history.export.systemFile"),
    ) else {
        return finish(Saved::Cancelled);
    };
    let Some(process_target) = pick_save(
        tr!("history.export.processTitle"),
        tr!("history.export.processFile"),
    ) else {
        return finish(Saved::Cancelled);
    };
    finish(write_export(dir, from, to, &system_target, &process_target))
}

#[cfg(test)]
mod tests {
    use super::{Saved, export, write_export};
    use std::fs;
    use std::path::PathBuf;

    struct Scratch(PathBuf);
    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn scratch(label: &str) -> Scratch {
        let root = std::env::temp_dir().join(format!(
            "goodgood-history-export-{label}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&root).unwrap();
        Scratch(root)
    }

    #[test]
    fn both_files_are_replaced_with_headers_and_no_temporaries_remain() {
        let dir = scratch("ok");
        let history = dir.0.join("history");
        fs::create_dir_all(&history).unwrap();
        let systems = dir.0.join("systems.csv");
        let processes = dir.0.join("processes.csv");
        fs::write(&systems, b"old").unwrap();
        fs::write(&processes, b"old").unwrap();
        let outcome = write_export(&history, 0, 10, &systems, &processes);
        assert_eq!(
            outcome,
            Saved::Saved {
                path: systems.display().to_string()
            }
        );
        for path in [&systems, &processes] {
            let bytes = fs::read(path).unwrap();
            assert!(bytes.starts_with(b"\xef\xbb\xbf"));
        }
        assert_eq!(fs::read_dir(&dir.0).unwrap().count(), 3);
    }

    #[test]
    fn a_failed_second_temporary_keeps_existing_files_and_leaves_none() {
        let dir = scratch("second-temp");
        let history = dir.0.join("history");
        fs::create_dir_all(&history).unwrap();
        let systems = dir.0.join("systems.csv");
        fs::write(&systems, b"original").unwrap();
        let processes = dir.0.join("missing").join("processes.csv");
        let outcome = write_export(&history, 0, 10, &systems, &processes);
        assert!(matches!(outcome, Saved::Failed { .. }));
        assert_eq!(fs::read(&systems).unwrap(), b"original");
        assert_eq!(fs::read_dir(&dir.0).unwrap().count(), 2);
    }

    #[test]
    fn a_failed_second_rename_restores_the_first_target_and_leaves_no_temporaries() {
        let dir = scratch("second-rename");
        let history = dir.0.join("history");
        fs::create_dir_all(&history).unwrap();
        let systems = dir.0.join("systems.csv");
        let processes = dir.0.join("processes.csv");
        fs::write(&systems, b"original-system").unwrap();
        // A directory at the second target makes renaming the temporary file
        // onto it fail after the first target was already replaced.
        fs::create_dir(&processes).unwrap();
        let outcome = write_export(&history, 0, 10, &systems, &processes);
        assert!(matches!(outcome, Saved::Failed { .. }), "{outcome:?}");
        assert_eq!(fs::read(&systems).unwrap(), b"original-system");
        assert!(processes.is_dir());
        let mut names: Vec<_> = fs::read_dir(&dir.0)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        assert_eq!(names, ["history", "processes.csv", "systems.csv"]);
    }

    #[test]
    fn a_read_failure_cleans_both_temporaries_and_keeps_existing_files() {
        let dir = scratch("read-failure");
        let history = dir.0.join("history");
        fs::create_dir_all(&history).unwrap();
        // A directory where the day file should be makes opening it fail.
        fs::create_dir(history.join("2026-10-11.hist")).unwrap();
        let systems = dir.0.join("systems.csv");
        let processes = dir.0.join("processes.csv");
        fs::write(&systems, b"old-system").unwrap();
        fs::write(&processes, b"old-process").unwrap();
        let from = 20_737 * 86_400_000;
        let outcome = write_export(&history, from, from, &systems, &processes);
        assert!(matches!(outcome, Saved::Failed { .. }));
        assert_eq!(fs::read(&systems).unwrap(), b"old-system");
        assert_eq!(fs::read(&processes).unwrap(), b"old-process");
        let names: Vec<_> = fs::read_dir(&dir.0)
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        assert_eq!(names.len(), 3);
    }

    #[test]
    fn the_same_target_and_an_invalid_range_are_refused() {
        let dir = scratch("invalid");
        let target = dir.0.join("same.csv");
        let outcome = write_export(&dir.0, 0, 10, &target, &target);
        assert_eq!(
            outcome,
            Saved::Failed {
                reason: "sameFile",
                code: None
            }
        );
        assert!(!target.exists());
        let outcome = export(&dir.0, 10, 0);
        assert_eq!(
            outcome,
            Saved::Failed {
                reason: "invalid",
                code: None
            }
        );
    }
}
