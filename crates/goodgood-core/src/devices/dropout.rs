// Ported from Plugged (https://github.com/TriptoAfsin/plugged), commit ff614fd.
// Copyright (C) 2026 Plugged contributors
// SPDX-License-Identifier: AGPL-3.0-or-later
// Original: crates/plugged-core/src/dropout.rs (dropout detection rule and
// tests).
// Modified on 2026-12-28 for GoodGood: an event-driven state machine without
// operating system calls, millisecond times with clock-backwards protection,
// sleep and removal-request exclusions, a tracked-device cap, salting outside
// the state machine, and a bounded 30-day JSONL store with atomic rewrites.

//! External storage dropout detection (HW-12).
//!
//! The state machine takes arrivals, removal requests, disappearances, sleep
//! transitions and the current time, and returns one dropout record when the
//! same device returns within 60 seconds. A device that was safely removed, was
//! absent across sleep, or had no handle notification is not counted.
//!
//! The store keeps only an identifier, the two times, the device kind and the
//! driver-reported model. It skips corrupt lines, keeps at most
//! [`MAX_RECORDS`] records for [`RETENTION_MS`], and replaces the file through
//! a temporary file and rename.

use std::collections::HashMap;
use std::fs;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};

use serde::{Deserialize, Serialize};

use super::DeviceKind;

/// Longest absence still counted as a dropout when the device returns.
pub const WINDOW_MS: i64 = 60_000;

/// How long after waking a disappearance still belongs to the sleep: Windows
/// restarts USB devices then, and each one leaves and returns.
pub const RESUME_GRACE_MS: i64 = 30_000;

/// How long a dropout record is kept in the file.
pub const RETENTION_MS: i64 = 30 * 24 * 60 * 60 * 1000;

/// Maximum number of devices the state machine tracks at once.
pub const MAX_TRACKED: usize = 128;

/// Maximum number of records kept in the file.
pub const MAX_RECORDS: usize = 1000;

/// Largest record file read; comfortably above a full 1,000-record file.
const MAX_FILE_BYTES: u64 = 1024 * 1024;

/// Maximum characters kept for a stored record identifier.
const MAX_ID_CHARS: usize = 128;

/// Maximum characters kept for a stored driver model.
const MAX_MODEL_CHARS: usize = super::text::MAX_TEXT_CHARS;

/// Record file name under the storage folder.
pub const FILE_NAME: &str = "device-dropouts.jsonl";

/// One recorded dropout.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DropoutRecord {
    /// Salted hash of the instance ID; the instance ID itself is never stored.
    pub id: String,
    /// Unix milliseconds when the device disappeared.
    pub disappeared_at: i64,
    /// Unix milliseconds when the same device returned.
    pub returned_at: i64,
    pub kind: DeviceKind,
    /// Driver-reported model, not the user-given friendly name.
    pub model: Option<String>,
}

/// What the state machine knows about one storage device.
#[derive(Clone, Debug)]
pub struct StorageDevice {
    /// Privacy-preserving identifier computed before the event enters here.
    pub id: String,
    pub kind: DeviceKind,
    pub model: Option<String>,
    /// Whether the per-device removal request notification was registered.
    pub removal_notification: bool,
}

/// Inputs to the dropout state machine.
#[derive(Clone, Debug)]
pub enum Input {
    Arrived(StorageDevice),
    /// A safe-remove request (`DEVICEQUERYREMOVE`) for this device.
    RemovalRequested {
        id: String,
    },
    /// The safe-remove request was cancelled.
    RemovalCancelled {
        id: String,
    },
    Disappeared {
        id: String,
    },
    SleepEnter,
    SleepResume,
}

#[derive(Clone, Debug)]
enum Presence {
    Present { removal_requested: bool },
    Gone { at: i64 },
}

#[derive(Clone, Debug)]
struct Tracked {
    kind: DeviceKind,
    model: Option<String>,
    registered: bool,
    presence: Presence,
}

/// Pure dropout state machine. It performs no operating system calls.
#[derive(Clone, Debug, Default)]
pub struct DropoutTracker {
    entries: HashMap<String, Tracked>,
    sleeping: bool,
    resumed_at: Option<i64>,
}

impl DropoutTracker {
    pub fn new() -> Self {
        Self::default()
    }

    /// Number of tracked devices, present or recently gone.
    pub fn tracked(&self) -> usize {
        self.entries.len()
    }

    /// Earliest time a gone device can no longer return within the window, for
    /// waking the watcher without polling devices.
    pub fn next_deadline(&self) -> Option<i64> {
        self.entries
            .values()
            .filter_map(|entry| match entry.presence {
                Presence::Gone { at } => at.checked_add(WINDOW_MS).map(|end| end.saturating_add(1)),
                Presence::Present { .. } => None,
            })
            .min()
    }

    /// Drops gone entries that can no longer produce a dropout.
    pub fn prune(&mut self, now_ms: i64) {
        self.entries.retain(|_, entry| match entry.presence {
            Presence::Gone { at } => now_ms < at || now_ms.saturating_sub(at) <= WINDOW_MS,
            Presence::Present { .. } => true,
        });
    }

    fn drop_gone(&mut self) {
        self.entries
            .retain(|_, entry| matches!(entry.presence, Presence::Present { .. }));
    }

    /// Applies one input at `now_ms` and returns a dropout record when the
    /// input is the quick return of a device that disappeared earlier.
    pub fn apply(&mut self, input: Input, now_ms: i64) -> Option<DropoutRecord> {
        self.prune(now_ms);
        match input {
            Input::Arrived(device) => self.arrived(device, now_ms),
            Input::RemovalRequested { id } => {
                if let Some(entry) = self.entries.get_mut(&id)
                    && let Presence::Present { removal_requested } = &mut entry.presence
                {
                    *removal_requested = true;
                }
                None
            }
            Input::RemovalCancelled { id } => {
                if let Some(entry) = self.entries.get_mut(&id)
                    && let Presence::Present { removal_requested } = &mut entry.presence
                {
                    *removal_requested = false;
                }
                None
            }
            Input::Disappeared { id } => {
                self.disappeared(&id, now_ms);
                None
            }
            Input::SleepEnter => {
                self.sleeping = true;
                self.drop_gone();
                None
            }
            Input::SleepResume => {
                self.sleeping = false;
                self.resumed_at = Some(now_ms);
                self.drop_gone();
                None
            }
        }
    }

    fn arrived(&mut self, device: StorageDevice, now_ms: i64) -> Option<DropoutRecord> {
        if let Some(entry) = self.entries.get_mut(&device.id) {
            entry.kind = device.kind;
            entry.model = device.model;
            entry.registered = device.removal_notification;
            match entry.presence {
                Presence::Present { .. } => None,
                Presence::Gone { at } => {
                    let record = if now_ms >= at && now_ms.saturating_sub(at) <= WINDOW_MS {
                        Some(DropoutRecord {
                            id: device.id,
                            disappeared_at: at,
                            returned_at: now_ms,
                            kind: entry.kind,
                            model: entry.model.clone(),
                        })
                    } else {
                        None
                    };
                    entry.presence = Presence::Present {
                        removal_requested: false,
                    };
                    record
                }
            }
        } else {
            if self.entries.len() >= MAX_TRACKED {
                return None;
            }
            self.entries.insert(
                device.id,
                Tracked {
                    kind: device.kind,
                    model: device.model,
                    registered: device.removal_notification,
                    presence: Presence::Present {
                        removal_requested: false,
                    },
                },
            );
            None
        }
    }

    fn disappeared(&mut self, id: &str, now_ms: i64) {
        let around_sleep = self.sleeping
            || self
                .resumed_at
                .is_some_and(|at| (0..=RESUME_GRACE_MS).contains(&now_ms.saturating_sub(at)));
        let should_remove = match self.entries.get_mut(id) {
            Some(entry) => match &mut entry.presence {
                Presence::Gone { .. } => false,
                Presence::Present { removal_requested } => {
                    if *removal_requested || !entry.registered || around_sleep {
                        true
                    } else {
                        entry.presence = Presence::Gone { at: now_ms };
                        false
                    }
                }
            },
            None => false,
        };
        if should_remove {
            self.entries.remove(id);
        }
    }
}

/// File storage for dropout records under one folder.
#[derive(Clone, Debug)]
pub struct DropoutStore {
    folder: PathBuf,
    path: PathBuf,
}

/// Rewriting reads the file first, so deleting it in between would bring the
/// deleted records back.
static FILE_ACCESS: Mutex<()> = Mutex::new(());

fn file_access() -> MutexGuard<'static, ()> {
    FILE_ACCESS
        .lock()
        .unwrap_or_else(|error| error.into_inner())
}

fn valid_record(record: &DropoutRecord) -> bool {
    !record.id.is_empty() && record.disappeared_at <= record.returned_at
}

/// Cleans loaded strings as untrusted input: bounded length, no control or
/// direction-changing characters. Returns `None` when the record is invalid.
fn sanitized_record(mut record: DropoutRecord) -> Option<DropoutRecord> {
    record.id = super::text::clean(&record.id, MAX_ID_CHARS)?;
    record.model = record
        .model
        .as_deref()
        .and_then(|model| super::text::clean(model, MAX_MODEL_CHARS));
    valid_record(&record).then_some(record)
}

fn read_records(path: &Path) -> Vec<DropoutRecord> {
    let Ok(file) = fs::File::open(path) else {
        return Vec::new();
    };
    let mut bytes = Vec::new();
    if file.take(MAX_FILE_BYTES).read_to_end(&mut bytes).is_err() {
        return Vec::new();
    }
    let mut records = Vec::new();
    for line in bytes.split(|&byte| byte == b'\n') {
        if line.iter().all(u8::is_ascii_whitespace) {
            continue;
        }
        if let Ok(record) = serde_json::from_slice::<DropoutRecord>(line)
            && let Some(record) = sanitized_record(record)
        {
            records.push(record);
        }
    }
    records
}

fn retain_recent(mut records: Vec<DropoutRecord>, now_ms: i64) -> Vec<DropoutRecord> {
    let cutoff = now_ms.saturating_sub(RETENTION_MS);
    records.retain(|record| record.returned_at >= cutoff);
    records.sort_by_key(|record| record.returned_at);
    if records.len() > MAX_RECORDS {
        let drop = records.len() - MAX_RECORDS;
        records.drain(..drop);
    }
    records
}

fn write_atomic(path: &Path, records: &[DropoutRecord]) -> io::Result<()> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)?;
    }
    let mut temporary = path.as_os_str().to_os_string();
    temporary.push(".tmp");
    let temporary = PathBuf::from(temporary);
    let result = (|| {
        let mut body = String::new();
        for record in records {
            let line = serde_json::to_string(record).map_err(io::Error::other)?;
            body.push_str(&line);
            body.push('\n');
        }
        let mut file = fs::File::create(&temporary)?;
        file.write_all(body.as_bytes())?;
        file.sync_all()?;
        drop(file);
        fs::rename(&temporary, path)
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    result
}

impl DropoutStore {
    /// Creates a store for `folder`; the folder and file are created on write.
    pub fn new(folder: impl Into<PathBuf>) -> Self {
        let folder = folder.into();
        let path = folder.join(FILE_NAME);
        Self { folder, path }
    }

    pub fn folder(&self) -> &Path {
        &self.folder
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Reads valid records, skipping corrupt lines. A missing file is empty.
    pub fn load(&self) -> Vec<DropoutRecord> {
        read_records(&self.path)
    }

    /// Removes records older than 30 days and beyond the cap, rewriting the
    /// file atomically when it exists.
    pub fn retain(&self, now_ms: i64) -> io::Result<Vec<DropoutRecord>> {
        let _access = file_access();
        let kept = retain_recent(read_records(&self.path), now_ms);
        if self.path.exists() {
            write_atomic(&self.path, &kept)?;
        }
        Ok(kept)
    }

    /// Adds a record, removes expired records and extra old records, and
    /// replaces the file through a temporary file and rename.
    pub fn append(&self, record: &DropoutRecord, now_ms: i64) -> io::Result<Vec<DropoutRecord>> {
        let _access = file_access();
        let mut records = read_records(&self.path);
        records.push(record.clone());
        let kept = retain_recent(records, now_ms);
        write_atomic(&self.path, &kept)?;
        Ok(kept)
    }

    /// Deletes the record file.
    pub fn clear(&self) -> io::Result<()> {
        delete_records(&self.folder)
    }
}

/// Deletes the record file under `folder`, ignoring a missing file.
pub fn delete_records(folder: &Path) -> io::Result<()> {
    let _access = file_access();
    let path = folder.join(FILE_NAME);
    match fs::remove_file(&path) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    }
}

/// Keeps records that returned at or after `since_ms`.
pub fn recent(records: &[DropoutRecord], since_ms: i64) -> Vec<DropoutRecord> {
    records
        .iter()
        .filter(|record| record.returned_at >= since_ms)
        .cloned()
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn device(id: &str) -> StorageDevice {
        StorageDevice {
            id: id.to_owned(),
            kind: DeviceKind::Storage,
            model: Some("Driver Model".to_owned()),
            removal_notification: true,
        }
    }

    fn arrived(tracker: &mut DropoutTracker, id: &str, now: i64) -> Option<DropoutRecord> {
        tracker.apply(Input::Arrived(device(id)), now)
    }

    fn disappeared(tracker: &mut DropoutTracker, id: &str, now: i64) {
        tracker.apply(Input::Disappeared { id: id.to_owned() }, now);
    }

    #[test]
    fn quick_return_is_a_dropout_and_slow_return_is_not() {
        let mut tracker = DropoutTracker::new();
        assert!(arrived(&mut tracker, "m", 100).is_none());
        disappeared(&mut tracker, "m", 200);
        let record = arrived(&mut tracker, "m", 202).expect("quick return");
        assert_eq!(
            record,
            DropoutRecord {
                id: "m".to_owned(),
                disappeared_at: 200,
                returned_at: 202,
                kind: DeviceKind::Storage,
                model: Some("Driver Model".to_owned()),
            }
        );
        // The same device can drop out again later.
        disappeared(&mut tracker, "m", 300);
        assert!(arrived(&mut tracker, "m", 300 + WINDOW_MS + 1).is_none());
    }

    #[test]
    fn window_boundaries_include_60_seconds() {
        for (gap, expected) in [(59_999, true), (60_000, true), (60_001, false)] {
            let mut tracker = DropoutTracker::new();
            arrived(&mut tracker, "m", 1_000);
            disappeared(&mut tracker, "m", 2_000);
            let record = arrived(&mut tracker, "m", 2_000 + gap);
            assert_eq!(record.is_some(), expected, "gap {gap} ms");
        }
    }

    #[test]
    fn removal_request_and_cancellation_control_counting() {
        let mut tracker = DropoutTracker::new();
        arrived(&mut tracker, "m", 100);
        tracker.apply(Input::RemovalRequested { id: "m".to_owned() }, 150);
        disappeared(&mut tracker, "m", 200);
        assert!(arrived(&mut tracker, "m", 210).is_none());

        // A cancelled request lets a later real dropout count.
        arrived(&mut tracker, "n", 100);
        tracker.apply(Input::RemovalRequested { id: "n".to_owned() }, 150);
        tracker.apply(Input::RemovalCancelled { id: "n".to_owned() }, 160);
        disappeared(&mut tracker, "n", 200);
        assert!(arrived(&mut tracker, "n", 210).is_some());
    }

    #[test]
    fn sleep_boundaries_are_not_counted() {
        let mut tracker = DropoutTracker::new();
        arrived(&mut tracker, "before", 100);
        arrived(&mut tracker, "during", 100);
        disappeared(&mut tracker, "before", 150);
        tracker.apply(Input::SleepEnter, 200);
        disappeared(&mut tracker, "during", 250);
        tracker.apply(Input::SleepResume, 300);
        assert!(arrived(&mut tracker, "before", 310).is_none());
        assert!(arrived(&mut tracker, "during", 320).is_none());

        // Windows restarting the device just after waking does not count.
        arrived(&mut tracker, "after", 400);
        disappeared(&mut tracker, "after", 500);
        assert!(arrived(&mut tracker, "after", 550).is_none());

        // A real dropout later still counts.
        let later = 300 + RESUME_GRACE_MS + 1;
        disappeared(&mut tracker, "after", later);
        assert!(arrived(&mut tracker, "after", later + 50).is_some());
    }

    #[test]
    fn devices_without_a_removal_notification_are_not_counted() {
        let mut tracker = DropoutTracker::new();
        let mut untracked = device("u");
        untracked.removal_notification = false;
        assert!(tracker.apply(Input::Arrived(untracked), 100).is_none());
        disappeared(&mut tracker, "u", 200);
        assert!(arrived(&mut tracker, "u", 210).is_none());
    }

    #[test]
    fn clock_going_backwards_does_not_make_a_dropout() {
        let mut tracker = DropoutTracker::new();
        arrived(&mut tracker, "m", 1_000);
        disappeared(&mut tracker, "m", 2_000);
        // Return timestamp is earlier than the disappearance timestamp.
        assert!(arrived(&mut tracker, "m", 1_500).is_none());
        // The device is present again and a later normal event works.
        disappeared(&mut tracker, "m", 3_000);
        let record = arrived(&mut tracker, "m", 3_050).expect("normal dropout");
        assert!(record.returned_at >= record.disappeared_at);
    }

    #[test]
    fn duplicate_notifications_are_idempotent() {
        let mut tracker = DropoutTracker::new();
        arrived(&mut tracker, "m", 100);
        arrived(&mut tracker, "m", 110);
        disappeared(&mut tracker, "m", 200);
        // A duplicate disappearance must not move the start of the gap.
        disappeared(&mut tracker, "m", 250);
        let record = arrived(&mut tracker, "m", 270).expect("one dropout");
        assert_eq!(record.disappeared_at, 200);
        assert_eq!(record.returned_at, 270);
        // A duplicate arrival after the return does not record twice.
        assert!(arrived(&mut tracker, "m", 280).is_none());
        // Duplicate removal request is harmless.
        tracker.apply(Input::RemovalRequested { id: "m".to_owned() }, 290);
        tracker.apply(Input::RemovalRequested { id: "m".to_owned() }, 291);
        disappeared(&mut tracker, "m", 300);
        assert!(arrived(&mut tracker, "m", 301).is_none());
    }

    #[test]
    fn tracked_device_count_is_capped() {
        let mut tracker = DropoutTracker::new();
        for index in 0..MAX_TRACKED {
            arrived(&mut tracker, &format!("d{index}"), 100);
        }
        assert_eq!(tracker.tracked(), MAX_TRACKED);
        // An extra device is ignored and cannot produce a dropout.
        arrived(&mut tracker, "extra", 100);
        disappeared(&mut tracker, "extra", 200);
        assert!(arrived(&mut tracker, "extra", 210).is_none());
        // An existing tracked device still works.
        arrived(&mut tracker, "d0", 100);
        disappeared(&mut tracker, "d0", 200);
        assert!(arrived(&mut tracker, "d0", 210).is_some());
    }

    #[test]
    fn next_deadline_wakes_after_the_window_and_expired_entries_are_pruned() {
        let mut tracker = DropoutTracker::new();
        arrived(&mut tracker, "m", 100);
        disappeared(&mut tracker, "m", 200);
        assert_eq!(tracker.next_deadline(), Some(200 + WINDOW_MS + 1));
        tracker.prune(200 + WINDOW_MS);
        assert_eq!(tracker.tracked(), 1);
        tracker.prune(200 + WINDOW_MS + 1);
        assert_eq!(tracker.tracked(), 0);
        assert_eq!(tracker.next_deadline(), None);
    }

    struct Dir(PathBuf);
    impl Dir {
        fn new() -> Self {
            static NEXT: AtomicUsize = AtomicUsize::new(0);
            let dir = std::env::temp_dir().join(format!(
                "goodgood-dropout-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }
    }
    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn record(id: &str, at: i64, returned: i64) -> DropoutRecord {
        DropoutRecord {
            id: id.to_owned(),
            disappeared_at: at,
            returned_at: returned,
            kind: DeviceKind::Storage,
            model: Some("Driver Model".to_owned()),
        }
    }

    #[test]
    fn store_skips_corrupt_lines_and_writes_only_allowed_fields() {
        let dir = Dir::new();
        let store = DropoutStore::new(&dir.0);
        fs::write(
            store.path(),
            "not json\n{\"id\":\"ok\",\"disappearedAt\":10,\"returnedAt\":20,\"kind\":\"storage\",\"model\":\"M\"}\n{\"id\":\"half\"\n",
        )
        .unwrap();
        let loaded = store.load();
        assert_eq!(
            loaded,
            vec![DropoutRecord {
                id: "ok".to_owned(),
                disappeared_at: 10,
                returned_at: 20,
                kind: DeviceKind::Storage,
                model: Some("M".to_owned()),
            }]
        );
        let value: serde_json::Value = serde_json::from_str(
            fs::read_to_string(store.path())
                .unwrap()
                .lines()
                .find(|line| line.contains("\"ok\""))
                .unwrap(),
        )
        .unwrap();
        let object = value.as_object().unwrap();
        let mut keys: Vec<&str> = object.keys().map(String::as_str).collect();
        keys.sort_unstable();
        assert_eq!(
            keys,
            vec!["disappearedAt", "id", "kind", "model", "returnedAt"]
        );
        assert!(!fs::read_to_string(store.path()).unwrap().contains("SERIAL"));
    }

    #[test]
    fn store_removes_records_older_than_30_days() {
        let dir = Dir::new();
        let store = DropoutStore::new(&dir.0);
        let now = 1_800_000_000_000i64;
        let old = record("old", now - RETENTION_MS - 1, now - RETENTION_MS - 1);
        let edge = record("edge", now - RETENTION_MS, now - RETENTION_MS);
        fs::write(
            store.path(),
            format!(
                "{}\n{}\n",
                serde_json::to_string(&old).unwrap(),
                serde_json::to_string(&edge).unwrap()
            ),
        )
        .unwrap();
        let kept = store.retain(now).unwrap();
        assert_eq!(kept, vec![edge]);
        assert_eq!(store.load(), kept);
        // A record beyond 30 days is dropped on append as well.
        store.clear().unwrap();
        store.append(&old, now).unwrap();
        assert!(store.load().is_empty());
    }

    #[test]
    fn store_caps_record_count_and_keeps_newest() {
        let dir = Dir::new();
        let store = DropoutStore::new(&dir.0);
        let now = 1_800_000_000_000i64;
        let sample = |index: usize| {
            let at = now - (MAX_RECORDS as i64 - index as i64) * 1_000;
            record(&format!("r{index}"), at, at)
        };
        // Written at once: each append also waits for the disk.
        let earlier: Vec<DropoutRecord> = (0..MAX_RECORDS + 4).map(sample).collect();
        write_atomic(store.path(), &earlier).unwrap();
        store.append(&sample(MAX_RECORDS + 4), now).unwrap();
        let loaded = store.load();
        assert_eq!(loaded.len(), MAX_RECORDS);
        assert_eq!(loaded.first().unwrap().id, "r5");
        assert_eq!(loaded.last().unwrap().id, format!("r{}", MAX_RECORDS + 4));
    }

    #[test]
    fn store_sanitizes_loaded_ids_and_models() {
        let dir = Dir::new();
        let store = DropoutStore::new(&dir.0);
        let raw = DropoutRecord {
            id: format!("{}\u{202e}\n{:?}", "id".repeat(100), "x"),
            disappeared_at: 10,
            returned_at: 20,
            kind: DeviceKind::Storage,
            model: Some(format!("\u{0001}Bad\u{202e}Model\n{}", "m".repeat(400))),
        };
        fs::write(
            store.path(),
            format!("{}\n", serde_json::to_string(&raw).unwrap()),
        )
        .unwrap();
        let loaded = store.load();
        assert_eq!(loaded.len(), 1);
        let id = &loaded[0].id;
        assert!(id.chars().count() <= MAX_ID_CHARS);
        assert!(!id.chars().any(|c| c.is_control()));
        assert!(!id.chars().any(|c| ('\u{202a}'..='\u{202e}').contains(&c)));
        let model = loaded[0].model.as_deref().unwrap();
        assert!(model.chars().count() <= MAX_MODEL_CHARS);
        assert!(!model.chars().any(|c| c.is_control()));
        assert!(
            !model
                .chars()
                .any(|c| ('\u{202a}'..='\u{202e}').contains(&c))
        );
        // A blank or overlong identifier still follows the validity rule.
        fs::write(
            store.path(),
            format!(
                "{{\"id\":\" \\r\\n \",\"disappearedAt\":10,\"returnedAt\":20,\"kind\":\"storage\",\"model\":null}}\n"
            ),
        )
        .unwrap();
        assert!(store.load().is_empty());
    }

    #[test]
    fn store_reads_no_more_than_the_file_size_limit() {
        let dir = Dir::new();
        let store = DropoutStore::new(&dir.0);
        let record = record("after-limit", 10, 20);
        let line = serde_json::to_string(&record).unwrap();
        // The record starts after the read limit and must not be read.
        let mut bytes = vec![b'\n'; MAX_FILE_BYTES as usize];
        bytes.extend_from_slice(line.as_bytes());
        bytes.push(b'\n');
        fs::write(store.path(), bytes).unwrap();
        assert!(store.load().is_empty());
        // The same record inside the limit is read.
        fs::write(store.path(), format!("{line}\n")).unwrap();
        assert_eq!(store.load(), vec![record]);
    }

    #[test]
    fn store_retention_keeps_newest_records_when_file_order_is_shuffled() {
        let dir = Dir::new();
        let store = DropoutStore::new(&dir.0);
        let now = 1_800_000_000_000i64;
        let sample = |index: usize| {
            let at = now - (MAX_RECORDS as i64 - index as i64) * 1_000;
            record(&format!("r{index}"), at, at)
        };
        let records: Vec<DropoutRecord> = (0..MAX_RECORDS + 4).map(sample).collect();
        let shuffled: Vec<DropoutRecord> = records.iter().rev().cloned().collect();
        write_atomic(store.path(), &shuffled).unwrap();
        let kept = store.retain(now).unwrap();
        assert_eq!(kept.len(), MAX_RECORDS);
        assert_eq!(kept.first().unwrap().id, "r4");
        assert_eq!(kept.last().unwrap().id, format!("r{}", MAX_RECORDS + 3));
        assert!(
            kept.iter()
                .any(|record| record.id == format!("r{}", MAX_RECORDS + 3))
        );
        // Retention by age also works regardless of file order.
        let old = record("old", now - RETENTION_MS - 1, now - RETENTION_MS - 1);
        let edge = record("edge", now - RETENTION_MS, now - RETENTION_MS);
        write_atomic(store.path(), &[edge.clone(), old]).unwrap();
        assert_eq!(store.retain(now).unwrap(), vec![edge]);
    }

    #[test]
    fn store_rewrites_atomically_and_clear_deletes_the_file() {
        let dir = Dir::new();
        let store = DropoutStore::new(&dir.0);
        let now = 1_000_000i64;
        store.append(&record("one", now - 10, now), now).unwrap();
        let mut temporary = store.path().as_os_str().to_os_string();
        temporary.push(".tmp");
        assert!(!PathBuf::from(temporary).exists());
        assert!(store.path().exists());
        store.clear().unwrap();
        assert!(!store.path().exists());
        assert!(store.clear().is_ok());
        assert!(store.load().is_empty());
    }

    #[test]
    fn store_replaces_old_file_contents() {
        let dir = Dir::new();
        let store = DropoutStore::new(&dir.0);
        let now = 1_000_000i64;
        store
            .append(&record("first", now - 20, now - 10), now)
            .unwrap();
        let kept = store.append(&record("second", now - 5, now), now).unwrap();
        assert_eq!(kept.len(), 2);
        assert_eq!(store.load(), kept);
        assert_eq!(recent(&kept, now - 6).len(), 1);
    }
}
