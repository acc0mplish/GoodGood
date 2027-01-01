//! Timestamped JSON backups shared by the environment and hosts editors.

use super::EditorError;
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::path::{Path, PathBuf};

pub const SCHEMA: u32 = 1;
/// Backups kept per editor and scope.
pub const MAX_BACKUPS: usize = 20;
/// Backups older than this are removed when a new one is written.
pub const MAX_AGE_MS: i64 = 30 * 24 * 60 * 60 * 1_000;
/// The largest backup read back into memory.
const MAX_BACKUP_BYTES: u64 = 16 * 1024 * 1024;
/// The most files listed for one editor and scope.
const MAX_LISTED: usize = 200;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BackupFile<T> {
    pub schema: u32,
    pub created_at: i64,
    pub data: T,
}

#[derive(Debug, Clone)]
pub struct BackupEntry<T> {
    pub file: String,
    pub created_at: i64,
    pub data: T,
}

/// Splits Unix milliseconds into UTC calendar fields.
pub fn utc_parts(ms: i64) -> (i64, u32, u32, u32, u32, u32, u32) {
    let millis = ms.rem_euclid(1_000) as u32;
    let seconds = ms.div_euclid(1_000);
    let days = seconds.div_euclid(86_400);
    let seconds_of_day = seconds.rem_euclid(86_400) as u32;
    let (year, month, day) = civil_from_days(days);
    (
        year,
        month,
        day,
        seconds_of_day / 3_600,
        seconds_of_day % 3_600 / 60,
        seconds_of_day % 60,
        millis,
    )
}

/// Howard Hinnant's `civil_from_days`, with days relative to 1970-01-01.
fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if m <= 2 { y + 1 } else { y };
    (year, m as u32, d as u32)
}

pub fn stamp(ms: i64) -> String {
    let (year, month, day, hour, minute, second, millis) = utc_parts(ms);
    format!("{year:04}{month:02}{day:02}-{hour:02}{minute:02}{second:02}-{millis:03}")
}

/// Whether `file` is a plain backup name in the backup directory.
pub fn safe_name(file: &str) -> bool {
    !file.is_empty()
        && file.len() <= 128
        && file.ends_with(".json")
        && !file.contains("..")
        && file
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))
}

pub fn upsert_file(directory: &Path, name: &str) -> Option<PathBuf> {
    safe_name(name).then(|| directory.join(name))
}

pub fn write_backup<T: Serialize>(
    directory: &Path,
    prefix: &str,
    data: &T,
    now_ms: i64,
) -> Result<String, EditorError> {
    std::fs::create_dir_all(directory).map_err(|error| EditorError::io("backupFailed", &error))?;
    let document = BackupFile {
        schema: SCHEMA,
        created_at: now_ms,
        data,
    };
    let json =
        serde_json::to_vec_pretty(&document).map_err(|_| EditorError::new("backupFailed"))?;
    let base = format!("{prefix}-{}", stamp(now_ms));
    let mut file = String::new();
    for suffix in 0..1_000u32 {
        let candidate = if suffix == 0 {
            format!("{base}.json")
        } else {
            format!("{base}-{suffix}.json")
        };
        if !directory.join(&candidate).exists() {
            file = candidate;
            break;
        }
    }
    if file.is_empty() {
        return Err(EditorError::new("backupFailed"));
    }
    let target = directory.join(&file);
    let temp = directory.join(format!(".{file}.tmp"));
    std::fs::write(&temp, json).map_err(|error| EditorError::io("backupFailed", &error))?;
    if let Err(error) = std::fs::rename(&temp, &target) {
        let _ = std::fs::remove_file(&temp);
        return Err(EditorError::io("backupFailed", &error));
    }
    prune(directory, prefix, now_ms);
    Ok(file)
}

fn matching_files(directory: &Path, prefix: &str) -> Vec<String> {
    let Ok(entries) = std::fs::read_dir(directory) else {
        return Vec::new();
    };
    let start = format!("{prefix}-");
    entries
        .flatten()
        .filter_map(|entry| entry.file_name().into_string().ok())
        .filter(|name| name.starts_with(&start) && name.ends_with(".json"))
        .collect()
}

fn read_file<T: DeserializeOwned>(directory: &Path, file: &str) -> Option<BackupFile<T>> {
    if !safe_name(file) {
        return None;
    }
    let path = directory.join(file);
    let meta = std::fs::metadata(&path).ok()?;
    if meta.len() > MAX_BACKUP_BYTES {
        return None;
    }
    let bytes = std::fs::read(&path).ok()?;
    let document: BackupFile<T> = serde_json::from_slice(&bytes).ok()?;
    (document.schema == SCHEMA).then_some(document)
}

/// Removes backups past the age or count limits. Errors are not fatal: the
/// new backup is already stored.
pub fn prune(directory: &Path, prefix: &str, now_ms: i64) {
    let mut entries: Vec<(i64, String)> = matching_files(directory, prefix)
        .into_iter()
        .filter_map(|file| {
            let document = read_file::<serde_json::Value>(directory, &file)?;
            Some((document.created_at, file))
        })
        .collect();
    entries.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| b.1.cmp(&a.1)));
    let oldest = now_ms.saturating_sub(MAX_AGE_MS);
    for (index, (created_at, file)) in entries.into_iter().enumerate() {
        if index < MAX_BACKUPS && created_at >= oldest {
            continue;
        }
        let _ = std::fs::remove_file(directory.join(file));
    }
}

pub fn list_backups<T: DeserializeOwned>(
    directory: &Path,
    prefix: &str,
) -> Result<Vec<BackupEntry<T>>, EditorError> {
    let mut entries: Vec<BackupEntry<T>> = matching_files(directory, prefix)
        .into_iter()
        .filter_map(|file| {
            let document = read_file::<T>(directory, &file)?;
            Some(BackupEntry {
                file,
                created_at: document.created_at,
                data: document.data,
            })
        })
        .collect();
    entries.sort_by(|a, b| {
        b.created_at
            .cmp(&a.created_at)
            .then_with(|| b.file.cmp(&a.file))
    });
    entries.truncate(MAX_LISTED);
    Ok(entries)
}

pub fn read_backup<T: DeserializeOwned>(
    directory: &Path,
    file: &str,
) -> Result<BackupEntry<T>, EditorError> {
    let path = directory.join(file);
    let meta = match std::fs::metadata(&path) {
        Ok(meta) => meta,
        Err(error) => {
            return Err(match error.kind() {
                std::io::ErrorKind::NotFound => EditorError::new("backupNotFound"),
                _ => EditorError::io("backupReadFailed", &error),
            });
        }
    };
    if meta.len() > MAX_BACKUP_BYTES {
        return Err(EditorError::new("invalidBackup"));
    }
    let bytes =
        std::fs::read(&path).map_err(|error| EditorError::io("backupReadFailed", &error))?;
    let document: BackupFile<T> =
        serde_json::from_slice(&bytes).map_err(|_| EditorError::new("invalidBackup"))?;
    if document.schema != SCHEMA {
        return Err(EditorError::new("invalidBackup"));
    }
    Ok(BackupEntry {
        file: file.to_owned(),
        created_at: document.created_at,
        data: document.data,
    })
}

#[cfg(test)]
mod tests {
    use super::{MAX_AGE_MS, MAX_BACKUPS, read_backup, safe_name, stamp, utc_parts, write_backup};
    use serde::{Deserialize, Serialize};
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};

    static NEXT: AtomicU64 = AtomicU64::new(0);

    struct Scratch(PathBuf);

    impl Scratch {
        fn new(label: &str) -> Self {
            let id = NEXT.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!(
                "goodgood-editor-backup-{label}-{}-{id}",
                std::process::id()
            ));
            let _ = std::fs::remove_dir_all(&path);
            std::fs::create_dir_all(&path).expect("scratch directory");
            Self(path)
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
    struct Payload {
        text: String,
    }

    #[test]
    fn utc_stamps_break_down_known_instants() {
        assert_eq!(utc_parts(0), (1970, 1, 1, 0, 0, 0, 0));
        assert_eq!(stamp(0), "19700101-000000-000");
        assert_eq!(utc_parts(1_700_000_000_000), (2023, 11, 14, 22, 13, 20, 0));
        assert_eq!(stamp(1_700_000_000_123), "20231114-221320-123");
        assert_eq!(utc_parts(-1), (1969, 12, 31, 23, 59, 59, 999));
    }

    #[test]
    fn safe_names_keep_backups_in_their_directory() {
        assert!(safe_name("env-20270102-000000-000.json"));
        for bad in [
            "",
            "a.json",
            "../a.json",
            "a/b.json",
            "a\\b.json",
            "a.jsonx",
            "..json",
            "a..b.json",
        ] {
            if bad == "a.json" {
                assert!(safe_name(bad));
            } else {
                assert!(!safe_name(bad), "{bad}");
            }
        }
    }

    #[test]
    fn backups_list_newest_first_and_prune_by_count_and_age() {
        let scratch = Scratch::new("prune");
        let day = 24 * 60 * 60 * 1_000;
        let start = 1_700_000_000_000;
        for index in 0..(MAX_BACKUPS as i64 + 3) {
            write_backup(
                &scratch.0,
                "env",
                &Payload {
                    text: format!("value-{index}"),
                },
                start + index * 1_000,
            )
            .expect("write backup");
        }
        let listed = super::list_backups::<Payload>(&scratch.0, "env").expect("list");
        assert_eq!(listed.len(), MAX_BACKUPS);
        assert_eq!(listed[0].data.text, format!("value-{}", MAX_BACKUPS + 2));
        assert_eq!(listed[MAX_BACKUPS - 1].data.text, "value-3");
        let newest = &listed[0].file;
        assert_eq!(
            read_backup::<Payload>(&scratch.0, newest)
                .unwrap()
                .data
                .text,
            "value-22"
        );

        // A stale entry is removed by the next write.
        let age_scratch = Scratch::new("age");
        let old = start - MAX_AGE_MS - day;
        let stale = write_backup(
            &age_scratch.0,
            "env",
            &Payload {
                text: "stale".into(),
            },
            old,
        )
        .expect("stale backup");
        assert!(age_scratch.0.join(&stale).exists());
        write_backup(
            &age_scratch.0,
            "env",
            &Payload {
                text: "fresh".into(),
            },
            start + 100_000,
        )
        .expect("fresh backup");
        let listed = super::list_backups::<Payload>(&age_scratch.0, "env").expect("list");
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].data.text, "fresh");
        assert!(!age_scratch.0.join(stale).exists());
    }

    #[test]
    fn corrupt_and_missing_backups_are_reported_not_read_as_empty() {
        let scratch = Scratch::new("corrupt");
        assert_eq!(
            read_backup::<Payload>(&scratch.0, "none.json")
                .unwrap_err()
                .code,
            "backupNotFound"
        );
        std::fs::write(scratch.0.join("bad.json"), b"not json").unwrap();
        assert_eq!(
            read_backup::<Payload>(&scratch.0, "bad.json")
                .unwrap_err()
                .code,
            "invalidBackup"
        );
        assert!(
            super::list_backups::<Payload>(&scratch.0, "env")
                .unwrap()
                .is_empty()
        );
    }
}
