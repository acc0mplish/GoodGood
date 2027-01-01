//! Lightweight daily SMART snapshots kept while history recording is on.
use std::collections::BTreeMap;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read as _, Write as _};
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::AsRawHandle;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use windows::Win32::Foundation::HANDLE;
use windows::Win32::Security::Cryptography::{BCRYPT_USE_SYSTEM_PREFERRED_RNG, BCryptGenRandom};
use windows::Win32::Storage::FileSystem::{
    BY_HANDLE_FILE_INFORMATION, FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_REPARSE_POINT,
    FILE_FLAG_OPEN_REPARSE_POINT, FILE_TYPE_DISK, GetFileInformationByHandle, GetFileType,
};

use super::DiskDetails;

/// File under the history folder holding the daily disk snapshots.
pub const FILE_NAME: &str = "smart-history.json";
/// Days kept per disk, including today.
const KEEP_DAYS: i64 = 30;
const DAY_MS: i64 = 86_400_000;

/// One disk's SMART figures recorded for a UTC day.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SmartSnapshot {
    /// Days since the Unix epoch (UTC).
    pub day: i64,
    /// Unix milliseconds of the last update that day.
    pub recorded_at: u64,
    pub remaining_life_percent: Option<u8>,
    pub max_temperature_celsius: Option<f32>,
    pub reallocated_sectors: Option<u64>,
    pub pending_sectors: Option<u64>,
    pub media_errors: Option<u64>,
    pub host_read_bytes: Option<u64>,
    pub host_written_bytes: Option<u64>,
}

/// Changes from the latest earlier day that are worth a badge.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SmartChanges {
    pub since_day: i64,
    /// Negative when the remaining life estimate fell.
    pub remaining_life_delta: Option<i32>,
    pub reallocated_delta: Option<u64>,
    pub pending_delta: Option<u64>,
    pub media_errors_delta: Option<u64>,
}

/// The history of one disk as the details page shows it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SmartHistoryView {
    pub snapshots: Vec<SmartSnapshot>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub changes: Option<SmartChanges>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
struct Store {
    #[serde(default)]
    version: u32,
    #[serde(default)]
    disks: BTreeMap<String, Vec<SmartSnapshot>>,
}

fn plausible_temperature(value: Option<f32>) -> Option<f32> {
    value.filter(|value| value.is_finite() && *value > 0. && *value < 200.)
}

fn counter(value: Option<&super::DiskCounter>) -> Option<u64> {
    value.and_then(|value| u64::try_from(value.0).ok())
}

fn snapshot_from(details: &DiskDetails, day: i64, recorded_at: u64) -> Option<SmartSnapshot> {
    if let Some(health) = &details.nvme_health {
        return Some(SmartSnapshot {
            day,
            recorded_at,
            remaining_life_percent: Some(health.remaining_life_percent),
            max_temperature_celsius: plausible_temperature(health.temperature.celsius),
            reallocated_sectors: None,
            pending_sectors: None,
            media_errors: counter(Some(&health.media_errors)),
            host_read_bytes: counter(health.host_read_bytes.as_ref()),
            host_written_bytes: counter(health.host_written_bytes.as_ref()),
        });
    }
    let ata = details.ata_health.as_ref()?;
    let temperature = ata.temperature_celsius.or_else(|| {
        details
            .smart_health
            .as_ref()
            .and_then(|h| h.temperature_celsius)
    });
    Some(SmartSnapshot {
        day,
        recorded_at,
        remaining_life_percent: ata.remaining_life_percent,
        max_temperature_celsius: plausible_temperature(temperature),
        reallocated_sectors: counter(ata.reallocated_sectors.as_ref()),
        pending_sectors: counter(ata.pending_sectors.as_ref()),
        media_errors: counter(ata.uncorrectable_errors.as_ref()),
        host_read_bytes: counter(ata.host_read_bytes.as_ref()),
        host_written_bytes: counter(ata.host_written_bytes.as_ref()),
    })
}

fn keep_latest(old: Option<u8>, new: Option<u8>) -> Option<u8> {
    new.or(old)
}

fn keep_high(old: Option<u64>, new: Option<u64>) -> Option<u64> {
    match (old, new) {
        (Some(a), Some(b)) => Some(a.max(b)),
        (Some(a), None) => Some(a),
        (None, b) => b,
    }
}

fn merge(old: &SmartSnapshot, new: &SmartSnapshot) -> SmartSnapshot {
    let temperature = match (old.max_temperature_celsius, new.max_temperature_celsius) {
        (Some(a), Some(b)) => Some(a.max(b)),
        (a, None) => a,
        (None, b) => b,
    };
    SmartSnapshot {
        day: new.day,
        recorded_at: new.recorded_at,
        remaining_life_percent: keep_latest(old.remaining_life_percent, new.remaining_life_percent),
        max_temperature_celsius: temperature,
        reallocated_sectors: keep_high(old.reallocated_sectors, new.reallocated_sectors),
        pending_sectors: keep_high(old.pending_sectors, new.pending_sectors),
        media_errors: keep_high(old.media_errors, new.media_errors),
        host_read_bytes: keep_high(old.host_read_bytes, new.host_read_bytes),
        host_written_bytes: keep_high(old.host_written_bytes, new.host_written_bytes),
    }
}

fn increase(old: Option<u64>, new: Option<u64>) -> Option<u64> {
    let (old, new) = (old?, new?);
    (new > old).then_some(new - old)
}

fn changes(previous: &SmartSnapshot, current: &SmartSnapshot) -> Option<SmartChanges> {
    let remaining_life_delta = previous
        .remaining_life_percent
        .zip(current.remaining_life_percent)
        .map(|(old, new)| i32::from(new) - i32::from(old))
        .filter(|delta| *delta < 0);
    let reallocated_delta = increase(previous.reallocated_sectors, current.reallocated_sectors);
    let pending_delta = increase(previous.pending_sectors, current.pending_sectors);
    let media_errors_delta = increase(previous.media_errors, current.media_errors);
    if remaining_life_delta.is_none()
        && reallocated_delta.is_none()
        && pending_delta.is_none()
        && media_errors_delta.is_none()
    {
        return None;
    }
    Some(SmartChanges {
        since_day: previous.day,
        remaining_life_delta,
        reallocated_delta,
        pending_delta,
        media_errors_delta,
    })
}

fn disk_key(details: &DiskDetails) -> String {
    let model = details
        .identity
        .as_ref()
        .and_then(|identity| identity.model.as_deref())
        .or_else(|| {
            details
                .nvme_identity
                .as_ref()
                .and_then(|i| i.model.as_deref())
        })
        .or_else(|| {
            details
                .ata_identity
                .as_ref()
                .and_then(|i| i.model.as_deref())
        })
        .unwrap_or("")
        .trim();
    let firmware = details
        .identity
        .as_ref()
        .and_then(|identity| identity.firmware_revision.as_deref())
        .or_else(|| {
            details
                .nvme_identity
                .as_ref()
                .and_then(|i| i.firmware_revision.as_deref())
        })
        .or_else(|| {
            details
                .ata_identity
                .as_ref()
                .and_then(|i| i.firmware_revision.as_deref())
        })
        .unwrap_or("")
        .trim();
    let bus = details
        .identity
        .as_ref()
        .map(|identity| identity.bus.as_str())
        .unwrap_or("");
    let capacity = details.capacity_bytes.unwrap_or(0);
    if model.is_empty() && firmware.is_empty() {
        format!("disk:{}", details.index)
    } else {
        format!("{model}|{firmware}|{bus}|{capacity}")
    }
}

fn windows_error(error: windows::core::Error) -> io::Error {
    let code = error.code().0 as u32;
    let code = if code & 0xffff_0000 == 0x8007_0000 {
        code & 0xffff
    } else {
        code
    };
    io::Error::from_raw_os_error(code as i32)
}

fn invalid_history(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

fn ensure_plain_file(file: &File) -> io::Result<()> {
    let handle = HANDLE(file.as_raw_handle());
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    unsafe { GetFileInformationByHandle(handle, &mut info) }.map_err(windows_error)?;
    if info.dwFileAttributes & (FILE_ATTRIBUTE_REPARSE_POINT.0 | FILE_ATTRIBUTE_DIRECTORY.0) != 0
        || info.nNumberOfLinks != 1
        || unsafe { GetFileType(handle) } != FILE_TYPE_DISK
    {
        return Err(invalid_history("smart history is a link or reparse point"));
    }
    Ok(())
}

fn verify_plain_or_missing(path: &Path) -> io::Result<()> {
    match OpenOptions::new()
        .read(true)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0)
        .open(path)
    {
        Ok(file) => ensure_plain_file(&file),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
}

fn temporary_path(dir: &Path) -> io::Result<PathBuf> {
    let mut random = [0u8; 16];
    let status = unsafe { BCryptGenRandom(None, &mut random, BCRYPT_USE_SYSTEM_PREFERRED_RNG) };
    if status.is_err() {
        return Err(io::Error::other("random smart history name unavailable"));
    }
    let token: String = random.iter().map(|byte| format!("{byte:02x}")).collect();
    Ok(dir.join(format!(".{FILE_NAME}.{token}.tmp")))
}

fn create_temporary(dir: &Path) -> io::Result<(PathBuf, File)> {
    for _ in 0..8 {
        let temporary = temporary_path(dir)?;
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0)
            .open(&temporary)
        {
            Ok(file) => return Ok((temporary, file)),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        }
    }
    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        "temporary smart history name is in use",
    ))
}

fn load(dir: &Path) -> Store {
    let path = dir.join(FILE_NAME);
    let mut file = match OpenOptions::new()
        .read(true)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0)
        .open(&path)
    {
        Ok(file) => file,
        Err(_) => return Store::default(),
    };
    if ensure_plain_file(&file).is_err() {
        return Store::default();
    }
    let mut bytes = Vec::new();
    if file.read_to_end(&mut bytes).is_err() {
        return Store::default();
    }
    serde_json::from_slice(&bytes).unwrap_or_default()
}

fn save(dir: &Path, store: &Store) -> std::io::Result<()> {
    fs::create_dir_all(dir)?;
    let path = dir.join(FILE_NAME);
    let bytes = serde_json::to_vec(store).map_err(std::io::Error::other)?;
    let (temporary, mut file) = create_temporary(dir)?;
    let written = (|| {
        ensure_plain_file(&file)?;
        file.write_all(&bytes)?;
        file.sync_all()
    })();
    drop(file);
    let result = written.and_then(|()| {
        verify_plain_or_missing(&path)?;
        fs::rename(&temporary, &path)
    });
    if result.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    result
}

/// Records `details` for the current UTC day and returns the kept history for
/// the disk. Missing SMART data records nothing.
pub fn record(dir: &Path, details: &DiskDetails, now_ms: u64) -> Option<SmartHistoryView> {
    let day = (now_ms / DAY_MS as u64) as i64;
    let snapshot = snapshot_from(details, day, now_ms)?;
    let mut store = load(dir);
    let key = disk_key(details);
    let list = store.disks.entry(key).or_default();
    let previous = list
        .iter()
        .filter(|entry| entry.day < day)
        .max_by_key(|entry| entry.day)
        .cloned();
    if let Some(existing) = list.iter_mut().find(|entry| entry.day == day) {
        *existing = merge(existing, &snapshot);
    } else {
        list.push(snapshot);
    }
    let earliest = day - (KEEP_DAYS - 1);
    list.retain(|entry| entry.day >= earliest);
    list.sort_by_key(|entry| entry.day);
    list.dedup_by_key(|entry| entry.day);
    let current = list.iter().find(|entry| entry.day == day)?.clone();
    let view = SmartHistoryView {
        snapshots: list.clone(),
        changes: previous
            .as_ref()
            .and_then(|previous| changes(previous, &current)),
    };
    if let Err(error) = save(dir, &store) {
        log::warn!("smart history could not be saved: {error}");
    }
    Some(view)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hardware::disk_details::ata_health::AtaHealth;
    use crate::hardware::disk_details::{DiskCounter, DiskIdentity, NvmeHealth, NvmeTemperature};

    fn nvme_details(life: u8, temperature: f32, media_errors: u128) -> DiskDetails {
        let mut details = DiskDetails::empty(0);
        details.identity = Some(DiskIdentity {
            model: Some("Test SSD".into()),
            serial_number: None,
            firmware_revision: Some("1.0".into()),
            bus: "nvme".into(),
            bus_code: 17,
            removable: false,
        });
        details.nvme_health = Some(NvmeHealth {
            scope: "controller".into(),
            critical_warning: 0,
            temperature: NvmeTemperature {
                kelvin: (temperature as u16) + 273,
                celsius: Some(temperature),
            },
            available_spare_percent: Some(100),
            spare_threshold_percent: Some(10),
            percentage_used: 100 - life,
            remaining_life_percent: life,
            data_units_read: DiskCounter(0),
            data_units_written: DiskCounter(0),
            host_read_bytes: Some(DiskCounter(1_000_000)),
            host_written_bytes: Some(DiskCounter(2_000_000)),
            host_read_commands: DiskCounter(0),
            host_write_commands: DiskCounter(0),
            controller_busy_minutes: DiskCounter(0),
            power_cycles: DiskCounter(0),
            power_on_hours: DiskCounter(0),
            unsafe_shutdowns: DiskCounter(0),
            media_errors: DiskCounter(media_errors),
            error_log_entries: DiskCounter(0),
            warning_temperature_minutes: 0,
            critical_temperature_minutes: 0,
            temperature_sensors: [NvmeTemperature {
                kelvin: 0,
                celsius: None,
            }; 8],
            thermal_management: None,
        });
        details
    }

    fn ata_details(life: u8, reallocated: u128, pending: u128) -> DiskDetails {
        let mut details = DiskDetails::empty(1);
        details.identity = Some(DiskIdentity {
            model: Some("Test HDD".into()),
            serial_number: None,
            firmware_revision: Some("2.0".into()),
            bus: "sata".into(),
            bus_code: 11,
            removable: false,
        });
        details.ata_health = Some(AtaHealth {
            rotational: true,
            remaining_life_percent: Some(life),
            available_spare_percent: Some(100),
            spare_threshold_percent: Some(10),
            temperature_celsius: Some(45.),
            host_read_bytes: Some(DiskCounter(100)),
            host_written_bytes: Some(DiskCounter(200)),
            power_on_hours: Some(DiskCounter(10)),
            power_cycles: Some(DiskCounter(5)),
            unsafe_shutdowns: Some(DiskCounter(1)),
            uncorrectable_errors: Some(DiskCounter(3)),
            start_stop_count: None,
            load_cycle_count: None,
            reallocated_sectors: Some(DiskCounter(reallocated)),
            pending_sectors: Some(DiskCounter(pending)),
            offline_uncorrectable: None,
            interface_crc_errors: None,
            attributes: Vec::new(),
        });
        details
    }

    #[test]
    fn snapshots_extract_nvme_and_ata_figures() {
        let nvme = snapshot_from(&nvme_details(98, 52., 4), 10, 1000).unwrap();
        assert_eq!(nvme.remaining_life_percent, Some(98));
        assert_eq!(nvme.max_temperature_celsius, Some(52.));
        assert_eq!(nvme.media_errors, Some(4));
        assert_eq!(nvme.host_read_bytes, Some(1_000_000));
        let ata = snapshot_from(&ata_details(95, 2, 1), 10, 1000).unwrap();
        assert_eq!(ata.remaining_life_percent, Some(95));
        assert_eq!(ata.max_temperature_celsius, Some(45.));
        assert_eq!(ata.reallocated_sectors, Some(2));
        assert_eq!(ata.pending_sectors, Some(1));
        assert_eq!(ata.media_errors, Some(3));
    }

    #[test]
    fn merging_a_day_keeps_the_highest_temperature_and_counters() {
        let morning = snapshot_from(&nvme_details(98, 50., 1), 10, 1000).unwrap();
        let later = snapshot_from(&nvme_details(97, 55., 2), 10, 2000).unwrap();
        let merged = merge(&morning, &later);
        assert_eq!(merged.max_temperature_celsius, Some(55.));
        assert_eq!(merged.remaining_life_percent, Some(97));
        assert_eq!(merged.media_errors, Some(2));
        assert_eq!(merged.recorded_at, 2000);
        let cooler = merge(
            &merged,
            &snapshot_from(&nvme_details(97, 48., 1), 10, 3000).unwrap(),
        );
        assert_eq!(cooler.max_temperature_celsius, Some(55.));
        assert_eq!(cooler.media_errors, Some(2));
    }

    #[test]
    fn changes_flag_life_drop_and_rising_bad_sectors() {
        let mut previous = snapshot_from(&ata_details(99, 2, 0), 10, 1000).unwrap();
        previous.media_errors = Some(3);
        let current = snapshot_from(&ata_details(97, 4, 1), 11, 2000).unwrap();
        let delta = changes(&previous, &current).unwrap();
        assert_eq!(delta.since_day, 10);
        assert_eq!(delta.remaining_life_delta, Some(-2));
        assert_eq!(delta.reallocated_delta, Some(2));
        assert_eq!(delta.pending_delta, Some(1));
        assert_eq!(delta.media_errors_delta, None);
        assert!(changes(&current, &current).is_none());
    }

    fn scratch(label: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "goodgood-smart-history-{label}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn save_does_not_follow_a_planted_temporary_link() {
        let dir = scratch("temp-link");
        let victim = dir.join("victim");
        fs::write(&victim, b"victim").unwrap();
        let legacy = dir.join(format!("{FILE_NAME}.tmp"));
        fs::hard_link(&victim, &legacy).unwrap();
        save(&dir, &Store::default()).unwrap();
        assert_eq!(fs::read(&victim).unwrap(), b"victim");
        assert_eq!(fs::read(&legacy).unwrap(), b"victim");
        let mut names: Vec<_> = fs::read_dir(&dir)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        assert_eq!(
            names,
            [
                FILE_NAME.to_owned(),
                format!("{FILE_NAME}.tmp"),
                "victim".to_owned()
            ]
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn save_rejects_a_linked_history_file_without_modifying_its_target() {
        let dir = scratch("linked-file");
        let victim = dir.join("victim");
        fs::write(&victim, b"victim").unwrap();
        let path = dir.join(FILE_NAME);
        fs::hard_link(&victim, &path).unwrap();
        assert!(save(&dir, &Store::default()).is_err());
        assert_eq!(fs::read(&victim).unwrap(), b"victim");
        assert_eq!(fs::read(&path).unwrap(), b"victim");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn daily_history_keeps_one_entry_per_day_and_prunes_old_days() {
        let dir = std::env::temp_dir().join(format!(
            "goodgood-smart-history-{}-{}",
            std::process::id(),
            "test"
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let day_ms = DAY_MS as u64;
        let first = record(&dir, &nvme_details(99, 50., 0), 10 * day_ms + 100).unwrap();
        assert_eq!(first.snapshots.len(), 1);
        assert!(first.changes.is_none());
        let second = record(&dir, &nvme_details(99, 60., 1), 10 * day_ms + 200).unwrap();
        assert_eq!(second.snapshots.len(), 1);
        assert_eq!(second.snapshots[0].max_temperature_celsius, Some(60.));
        let third = record(&dir, &nvme_details(96, 55., 3), 11 * day_ms + 300).unwrap();
        assert_eq!(third.snapshots.len(), 2);
        let delta = third.changes.unwrap();
        assert_eq!(delta.remaining_life_delta, Some(-3));
        assert_eq!(delta.media_errors_delta, Some(2));
        // A snapshot 31 days later drops days older than the 30-day window.
        let later = record(&dir, &nvme_details(96, 50., 3), 42 * day_ms + 400).unwrap();
        assert!(later.snapshots.iter().all(|entry| entry.day >= 12));
        assert_eq!(later.snapshots.last().unwrap().day, 42);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
