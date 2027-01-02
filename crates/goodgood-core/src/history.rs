//! History: a compact record of what the machine and its busiest processes
//! were doing, kept on disk for a week so the history page can look back.
//!
//! Every five seconds the recorder writes one frame to the file of the
//! current (UTC) day: system totals averaged over the window, plus the
//! processes that stood out in it (busiest by CPU, memory, I/O, GPU and
//! network). A process name is written once per file and then referred to by
//! index. Files are append-only; a torn record at the end (a crash mid-write)
//! is cut off when the file is opened again. Past UTC day files are compressed
//! in the background with Windows file compression (WOF LZX) without changing
//! the format.
//!
//! Layout of `<YYYY-MM-DD>.hist`, little endian: the magic `ARGH` and a version
//! byte, then records, each starting with a tag byte:
//! - `1` name: index u16, length u8, UTF-8 bytes;
//! - `2` frame: time i64 (Unix ms), CPU f32, CPU peak f32, GPU f32, memory used
//!   u64, memory total u64, disk u64 (B/s), network u64 (B/s), battery f32
//!   (percent, -1 when absent), battery rate f32 (mW, NaN when unknown),
//!   entry count u8, then per entry: name u16, PID u32, CPU f32, memory u32
//!   (KiB), I/O u32 (B/s), GPU f32, network u32 (B/s), creation time i64
//!   (Unix ms, v3 and later; nonpositive means unknown), then in v4 a flags
//!   byte (bit 0: network was measured). New files use v4; V2 and V3 files
//!   remain readable and are appended in their original format until the next
//!   day.

use std::collections::hash_map::Entry;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::ffi::OsStr;
use std::fs::{self, File, OpenOptions};
use std::io::{self, BufReader, BufWriter, Read, Write};
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::AsRawHandle;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock, PoisonError, RwLock, TryLockError, Weak};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use windows::Win32::Foundation::{
    ERROR_COMPRESSION_NOT_BENEFICIAL, ERROR_FILE_NOT_FOUND, ERROR_INVALID_DATA,
    ERROR_INVALID_FUNCTION, ERROR_NOT_SUPPORTED, ERROR_SHARING_VIOLATION, HANDLE, WIN32_ERROR,
};
use windows::Win32::Storage::FileSystem::{
    BY_HANDLE_FILE_INFORMATION, FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_REPARSE_POINT,
    FILE_ATTRIBUTE_TAG_INFO, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
    FILE_TYPE_DISK, FileAttributeTagInfo, GetCompressedFileSizeW, GetFileInformationByHandle,
    GetFileInformationByHandleEx, GetFileType,
};
use windows::Win32::System::IO::DeviceIoControl;
use windows::Win32::System::Ioctl::{
    FILE_PROVIDER_CURRENT_VERSION, FILE_PROVIDER_EXTERNAL_INFO_V1, FSCTL_GET_EXTERNAL_BACKING,
    FSCTL_SET_EXTERNAL_BACKING, WOF_CURRENT_VERSION, WOF_EXTERNAL_INFO,
};
use windows::Win32::System::Threading::{
    GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_LOWEST,
};
use windows::core::PCWSTR;

use crate::collector::Snapshot;

/// Length of one frame.
pub const FRAME_MS: i64 = 5_000;
/// Days of history kept.
pub const KEEP_DAYS: i64 = 7;

const MAGIC: &[u8; 5] = b"ARGH\x04";
const V3_MAGIC: &[u8; 5] = b"ARGH\x03";
const LEGACY_MAGIC: &[u8; 5] = b"ARGH\x02";
const TAG_NAME: u8 = 1;
const TAG_FRAME: u8 = 2;
const FRAME_HEAD: usize = 8 + 4 * 3 + 8 * 4 + 4 * 2 + 1;
const ENTRY: usize = 2 + 4 + 4 + 4 + 4 + 4 + 4;
const ENTRY_V3: usize = ENTRY + 8;
const ENTRY_V4: usize = ENTRY_V3 + 1;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Format {
    V2,
    V3,
    V4,
}

impl Format {
    fn of(bytes: &[u8]) -> Option<Self> {
        if bytes.starts_with(MAGIC) {
            Some(Self::V4)
        } else if bytes.starts_with(V3_MAGIC) {
            Some(Self::V3)
        } else if bytes.starts_with(LEGACY_MAGIC) {
            Some(Self::V2)
        } else {
            None
        }
    }

    fn magic(self) -> &'static [u8; 5] {
        match self {
            Self::V2 => LEGACY_MAGIC,
            Self::V3 => V3_MAGIC,
            Self::V4 => MAGIC,
        }
    }

    fn entry_size(self) -> usize {
        match self {
            Self::V2 => ENTRY,
            Self::V3 => ENTRY_V3,
            Self::V4 => ENTRY_V4,
        }
    }
}
const DAY_MS: i64 = 86_400_000;
/// The largest day file read into memory, in bytes.
const DAY_FILE_LIMIT: usize = 64 * 1024 * 1024;
/// The most frames a day file can hold (one per FRAME_MS slot).
const MAX_DAY_FRAMES: usize = (DAY_MS / FRAME_MS) as usize;
/// The most process entries the writer stores in one frame.
const MAX_FRAME_ENTRIES: usize = 21;

/// Background compression starts after the app has settled.
const COMPRESS_START_DELAY: Duration = Duration::from_secs(60);
/// Wait past UTC midnight for the sampler to switch to the new day file.
const COMPRESS_MIDNIGHT_MARGIN_MS: i64 = 10_000;
/// Retry a file that was still open or busy without waiting for the next day.
const COMPRESS_RETRY: Duration = Duration::from_secs(5);
/// Upper bound for the growing retry interval of a file that stays busy.
const COMPRESS_RETRY_MAX: Duration = Duration::from_secs(10 * 60);
/// Cap a sleep so a wall-clock change does not postpone a date change forever.
const COMPRESS_MAX_SLEEP: Duration = Duration::from_secs(60 * 60);

// winioctl.h values not generated by the windows crate (WOF_PROVIDER_CLOUD is 3).
const WOF_PROVIDER_FILE: u32 = 2;
const FILE_PROVIDER_COMPRESSION_LZX: u32 = 3;

static FILE_LOCKS: OnceLock<Mutex<HashMap<PathBuf, Weak<RwLock<()>>>>> = OnceLock::new();
static OPEN_FILES: OnceLock<Mutex<HashMap<PathBuf, usize>>> = OnceLock::new();
static PENDING_DELETES: OnceLock<Mutex<HashSet<PathBuf>>> = OnceLock::new();
static PENDING_COUNT: AtomicUsize = AtomicUsize::new(0);
static COMPRESS_WAKE: OnceLock<(Mutex<bool>, Condvar)> = OnceLock::new();

fn file_lock(path: &Path) -> Arc<RwLock<()>> {
    let table = FILE_LOCKS.get_or_init(|| Mutex::new(HashMap::new()));
    let mut table = table.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(lock) = table.get(path).and_then(Weak::upgrade) {
        return lock;
    }
    let lock = Arc::new(RwLock::new(()));
    table.insert(path.to_path_buf(), Arc::downgrade(&lock));
    table.retain(|_, weak| weak.strong_count() > 0);
    lock
}

fn read_locked<T>(path: &Path, f: impl FnOnce() -> T) -> T {
    let lock = file_lock(path);
    let result = {
        let _guard = lock.read().unwrap_or_else(PoisonError::into_inner);
        f()
    };
    drop(lock);
    if PENDING_COUNT.load(Ordering::Relaxed) > 0 {
        drain_pending_deletes();
    }
    result
}

fn write_locked<T>(path: &Path, f: impl FnOnce() -> T) -> T {
    let lock = file_lock(path);
    let result = {
        let _guard = lock.write().unwrap_or_else(PoisonError::into_inner);
        f()
    };
    drop(lock);
    // Finishing a compressed file must remove anything scheduled for deletion
    // before the compressor moves on to the next file.
    if PENDING_COUNT.load(Ordering::Acquire) > 0 {
        drain_pending_deletes();
    }
    result
}

fn register_open(path: &Path) {
    let table = OPEN_FILES.get_or_init(|| Mutex::new(HashMap::new()));
    *table
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .entry(path.to_path_buf())
        .or_default() += 1;
}

fn unregister_open(path: &Path) {
    let table = OPEN_FILES.get_or_init(|| Mutex::new(HashMap::new()));
    let closed = {
        let mut table = table.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(count) = table.get_mut(path) {
            *count -= 1;
            if *count == 0 {
                table.remove(path);
                true
            } else {
                false
            }
        } else {
            false
        }
    };
    if closed {
        // A day file closing after midnight should be compressed promptly.
        notify_compressor();
    }
}

fn is_open(path: &Path) -> bool {
    let table = OPEN_FILES.get_or_init(|| Mutex::new(HashMap::new()));
    table
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .get(path)
        .is_some_and(|count| *count > 0)
}

fn pending_deletes() -> &'static Mutex<HashSet<PathBuf>> {
    PENDING_DELETES.get_or_init(|| Mutex::new(HashSet::new()))
}

fn compressor_wake() -> &'static (Mutex<bool>, Condvar) {
    COMPRESS_WAKE.get_or_init(|| (Mutex::new(false), Condvar::new()))
}

fn notify_compressor() {
    let (mutex, condvar) = compressor_wake();
    *mutex.lock().unwrap_or_else(PoisonError::into_inner) = true;
    condvar.notify_all();
}

fn wait_for_compressor(timeout: Duration) -> bool {
    let (mutex, condvar) = compressor_wake();
    let mut flagged = mutex.lock().unwrap_or_else(PoisonError::into_inner);
    if *flagged {
        *flagged = false;
        return true;
    }
    let (mut flagged, _) = condvar
        .wait_timeout(flagged, timeout)
        .unwrap_or_else(PoisonError::into_inner);
    let notified = *flagged;
    *flagged = false;
    notified
}

fn is_pending_delete(path: &Path) -> bool {
    pending_deletes()
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .contains(path)
}

fn schedule_pending_delete(path: &Path) {
    let inserted = pending_deletes()
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .insert(path.to_path_buf());
    if inserted {
        PENDING_COUNT.fetch_add(1, Ordering::Release);
    }
    notify_compressor();
}

fn take_pending_delete(path: &Path) -> bool {
    let removed = pending_deletes()
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .remove(path);
    if removed {
        PENDING_COUNT.fetch_sub(1, Ordering::Release);
    }
    removed
}

enum Deletion {
    Removed,
    Busy,
}

/// Removes one day file without waiting for another writer. A file busy under
/// compression is scheduled for the compressor to remove when it finishes.
fn try_delete_now(path: &Path) -> io::Result<Deletion> {
    let lock = file_lock(path);
    let guard = match lock.try_write() {
        Ok(guard) => guard,
        Err(TryLockError::WouldBlock) => return Ok(Deletion::Busy),
        Err(TryLockError::Poisoned(poison)) => poison.into_inner(),
    };
    let result = match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    };
    if result.is_ok() {
        take_pending_delete(path);
    }
    drop(guard);
    result.map(|()| Deletion::Removed)
}

fn delete_or_schedule(path: &Path) -> io::Result<()> {
    match try_delete_now(path)? {
        Deletion::Removed => Ok(()),
        Deletion::Busy => {
            schedule_pending_delete(path);
            Ok(())
        }
    }
}

/// Removes every scheduled file whose lock is free. Called by the compressor
/// after each file; never waits for a busy file.
fn drain_pending_deletes() {
    if PENDING_COUNT.load(Ordering::Acquire) == 0 {
        return;
    }
    let pending = pending_deletes();
    let mut set = pending.lock().unwrap_or_else(PoisonError::into_inner);
    if set.is_empty() {
        return;
    }
    let paths: Vec<PathBuf> = set.iter().cloned().collect();
    for path in paths {
        if is_open(&path) {
            continue;
        }
        let lock = file_lock(&path);
        let removed = match lock.try_write() {
            Ok(guard) => {
                let result = match fs::remove_file(&path) {
                    Ok(()) => Ok(()),
                    Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
                    Err(error) => Err(error),
                };
                drop(guard);
                result
            }
            Err(TryLockError::WouldBlock) => continue,
            Err(TryLockError::Poisoned(poison)) => {
                let guard = poison.into_inner();
                let result = match fs::remove_file(&path) {
                    Ok(()) => Ok(()),
                    Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
                    Err(error) => Err(error),
                };
                drop(guard);
                result
            }
        };
        match removed {
            Ok(()) => {
                set.remove(&path);
                PENDING_COUNT.fetch_sub(1, Ordering::Release);
            }
            Err(error) => {
                set.remove(&path);
                PENDING_COUNT.fetch_sub(1, Ordering::Release);
                crate::diagnostics::file_failure("history cleanup", &path, &error);
            }
        }
    }
}

fn wide_path(path: &Path) -> Vec<u16> {
    path.to_string_lossy()
        .encode_utf16()
        .chain(Some(0))
        .collect()
}

/// Disk bytes actually used by `path`, including Windows file compression.
fn compressed_file_size(path: &Path) -> Option<u64> {
    let wide = wide_path(path);
    let mut high = 0u32;
    let low = unsafe { GetCompressedFileSizeW(PCWSTR(wide.as_ptr()), Some(&mut high)) };
    if low == u32::MAX {
        let code = std::io::Error::last_os_error().raw_os_error().unwrap_or(0);
        if code != 0 {
            return None;
        }
    }
    let bytes = (u64::from(high) << 32) | u64::from(low);
    // GetCompressedFileSizeW returns INVALID_FILE_SIZE for missing files and
    // can report the low word alone on failure; callers fall back to metadata.
    (bytes != u64::from(u32::MAX) || high != 0).then_some(bytes)
}

fn error_code(error: &windows::core::Error) -> u32 {
    let code = error.code().0 as u32;
    if code >> 16 == 0x8007 {
        code & 0xffff
    } else {
        code
    }
}

fn win32(error: WIN32_ERROR) -> u32 {
    error.0
}

enum Compression {
    Compressed,
    AlreadyCompressed,
    NotBeneficial,
    Unsupported,
    Busy,
    Missing,
    Failed(u32),
}

#[repr(C)]
struct BackingInput {
    wof: WOF_EXTERNAL_INFO,
    file: FILE_PROVIDER_EXTERNAL_INFO_V1,
}

fn compression_error(error: io::Error) -> Compression {
    match error.kind() {
        io::ErrorKind::NotFound => Compression::Missing,
        _ => {
            let code = error.raw_os_error().unwrap_or(ERROR_INVALID_DATA.0 as i32);
            Compression::Failed(code as u32)
        }
    }
}

/// Compresses one closed day file with Windows file compression (WOF LZX).
/// Must be called under the file's write lock.
fn compress_file(path: &Path) -> Compression {
    let Some(dir) = path.parent().filter(|dir| !dir.as_os_str().is_empty()) else {
        return Compression::Failed(ERROR_INVALID_DATA.0);
    };
    if !path.file_name().is_some_and(|name| day_of(name).is_some()) {
        return Compression::Failed(ERROR_INVALID_DATA.0);
    }
    if let Err(error) = verify_history_directory(dir) {
        return compression_error(error);
    }
    let file = match OpenOptions::new()
        .read(true)
        .write(true)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0)
        .open(path)
    {
        Ok(file) => file,
        Err(error) => return compression_error(error),
    };
    if let Err(error) = verify_day_file(&file) {
        return compression_error(error);
    }
    let handle = HANDLE(file.as_raw_handle());
    let mut probe = [0u32; 16];
    let mut returned = 0u32;
    match unsafe {
        DeviceIoControl(
            handle,
            FSCTL_GET_EXTERNAL_BACKING,
            None,
            0,
            Some(probe.as_mut_ptr().cast()),
            size_of_val(&probe) as u32,
            Some(&mut returned),
            None,
        )
    } {
        Ok(()) => return Compression::AlreadyCompressed,
        Err(error) => {
            if error_code(&error) == win32(ERROR_SHARING_VIOLATION) {
                return Compression::Busy;
            }
        }
    }
    let input = BackingInput {
        wof: WOF_EXTERNAL_INFO {
            Version: WOF_CURRENT_VERSION,
            Provider: WOF_PROVIDER_FILE,
        },
        file: FILE_PROVIDER_EXTERNAL_INFO_V1 {
            Version: FILE_PROVIDER_CURRENT_VERSION,
            Algorithm: FILE_PROVIDER_COMPRESSION_LZX,
            Flags: 0,
        },
    };
    match unsafe {
        DeviceIoControl(
            handle,
            FSCTL_SET_EXTERNAL_BACKING,
            Some((&input as *const BackingInput).cast()),
            size_of::<BackingInput>() as u32,
            None,
            0,
            Some(&mut returned),
            None,
        )
    } {
        Ok(()) => Compression::Compressed,
        Err(error) => {
            let code = error_code(&error);
            if code == win32(ERROR_COMPRESSION_NOT_BENEFICIAL) {
                Compression::NotBeneficial
            } else if matches!(
                code,
                c if c == win32(ERROR_INVALID_FUNCTION)
                    || c == win32(ERROR_NOT_SUPPORTED)
            ) {
                Compression::Unsupported
            } else if code == win32(ERROR_SHARING_VIOLATION) {
                Compression::Busy
            } else if code == win32(ERROR_FILE_NOT_FOUND) {
                Compression::Missing
            } else {
                Compression::Failed(code)
            }
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct FileTag {
    len: u64,
    modified_ms: i64,
}

fn file_tag(path: &Path) -> Option<FileTag> {
    let metadata = fs::metadata(path).ok()?;
    let modified_ms = metadata
        .modified()
        .ok()
        .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_millis() as i64);
    Some(FileTag {
        len: metadata.len(),
        modified_ms,
    })
}

#[derive(Clone, Copy)]
struct RetryState {
    delay: Duration,
    next: Instant,
    open: bool,
}

#[derive(Default)]
struct CompressorState {
    unsupported_volume: bool,
    skipped: HashMap<PathBuf, FileTag>,
    /// Day number of the last failed attempt; retried once per UTC day.
    failed: HashMap<PathBuf, i64>,
    retries: HashMap<PathBuf, RetryState>,
}

impl CompressorState {
    fn skipped(&self, path: &Path, tag: FileTag) -> bool {
        self.skipped.get(path) == Some(&tag)
    }

    fn skip(&mut self, path: &Path, tag: FileTag) {
        self.skipped.insert(path.to_path_buf(), tag);
        self.failed.remove(path);
        self.retries.remove(path);
    }

    fn forget(&mut self, path: &Path) {
        self.failed.remove(path);
        self.retries.remove(path);
    }

    /// Doubles a still-busy file's retry interval up to the cap, and keeps an
    /// open day file on the same schedule until it closes.
    fn retry_deadline(&mut self, path: &Path, now: Instant, open: bool) -> Instant {
        let delay = match self.retries.get(path) {
            Some(previous) if previous.open == open => (previous.delay * 2).min(COMPRESS_RETRY_MAX),
            _ => COMPRESS_RETRY,
        };
        let next = now + delay;
        self.retries
            .insert(path.to_path_buf(), RetryState { delay, next, open });
        next
    }
}

/// System totals for one frame (or one chart bucket).
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HistoryPoint {
    /// Unix ms: the frame's start, or a bucket's average.
    pub ts: i64,
    /// An actual frame, chosen as the first frame of a bucket. Unlike `ts`,
    /// this timestamp can always address its process table.
    pub frame_ts: i64,
    /// Actual frame containing the highest CPU sample; earliest frame on ties.
    pub cpu_peak_ts: i64,
    /// Average CPU, percent.
    pub cpu: f32,
    /// Highest CPU sample in the frame (or bucket).
    pub cpu_peak: f32,
    /// Busiest GPU engine, percent.
    pub gpu: f32,
    pub mem_used: u64,
    pub mem_total: u64,
    /// Bytes per second from available disk counters.
    pub disk: u64,
    /// Bytes per second, all adapters.
    pub net: u64,
    /// Battery charge, percent, averaged over the frame; None on machines
    /// without a battery (or in frames recorded while it was absent).
    pub battery: Option<f32>,
    /// Battery power flow, mW (positive while charging), averaged over the
    /// frame; None when no battery reports a rate.
    pub battery_rate: Option<f32>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HistoryProcess {
    pub name: String,
    pub pid: u32,
    /// None in legacy history or when the instance could not be identified.
    pub create_time: Option<i64>,
    /// CPU, I/O, GPU and network are averages over the frame.
    pub cpu: f32,
    /// Maximum private working set in the frame, bytes.
    pub mem: u64,
    pub io: u64,
    pub gpu: f32,
    /// Bytes per second; None when per-process traffic was not measured.
    pub net: Option<u64>,
}

/// What the recorded history takes on disk.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HistoryUsage {
    /// Size of all day files.
    pub bytes: u64,
    /// Unix ms of the oldest recorded frame.
    pub first: Option<i64>,
}

/// One frame: the system and the processes that stood out at that moment.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HistoryMoment {
    pub system: HistoryPoint,
    pub processes: Vec<HistoryProcess>,
}

/// Which part of the recorded history a metric describes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum HistoryMetricGroup {
    /// System totals from every frame.
    System,
    /// Process entries kept for the busiest processes of a frame.
    Process,
}

/// Whether GoodGood recorded a metric in a range, and when.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HistoryMetric {
    /// Key accepted by `series_keys` for system metrics.
    pub key: String,
    pub label: String,
    pub unit: String,
    pub group: HistoryMetricGroup,
    /// True when at least one frame in the range carried a value.
    pub available: bool,
    /// Number of frames in the range that carried a value.
    pub samples: u64,
    /// Earliest frame with a value, if any.
    pub first: Option<i64>,
    /// Latest frame with a value, if any.
    pub last: Option<i64>,
}

/// One metric's columns, aligned with `HistorySeries::ts`.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HistorySeriesColumn {
    pub unit: String,
    /// Average over the frames with a value in the bucket.
    pub mean: Vec<Option<f64>>,
    /// Highest frame value in the bucket.
    pub max: Vec<Option<f64>>,
}

/// Keyed system series over at most `buckets` buckets, using the same bucket
/// boundaries as `series`.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HistorySeries {
    /// Timestamp of each non-empty bucket, averaged over its frames like
    /// `HistoryPoint::ts` from `series`.
    pub ts: Vec<i64>,
    /// Columns for the requested system metric keys.
    pub columns: BTreeMap<String, HistorySeriesColumn>,
    /// Requested keys that are not system series keys (for example process
    /// metrics, NPU or temperature).
    pub unknown: Vec<String>,
}

/// How `process_table` ranks processes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum HistoryProcessSort {
    /// Average CPU over the recorded frames.
    Cpu,
    /// Highest CPU in a recorded frame.
    CpuPeak,
    /// Peak private working set.
    Memory,
    /// Total I/O bytes over the recorded frames.
    Disk,
    /// Total network bytes over the recorded frames.
    Network,
    /// Average GPU use over the recorded frames.
    Gpu,
}

/// One process instance over a range, grouped by the identity the history
/// format keeps: name, PID and creation time (creation time is unknown in v2
/// files, so those frames cannot separate a reused PID).
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HistoryProcessSummary {
    pub name: String,
    pub pid: u32,
    pub create_time: Option<i64>,
    /// Average CPU in the frames where the process was recorded, percent.
    pub cpu: f64,
    /// Highest CPU in a recorded frame, percent.
    pub cpu_peak: f64,
    /// Peak private working set in a recorded frame, bytes.
    pub mem_peak: u64,
    /// I/O bytes estimated from the recorded rates and `FRAME_MS`.
    pub io_total: u64,
    /// Network bytes estimated from frames with a measured rate; None when no
    /// frame measured it.
    pub net_total: Option<u64>,
    /// Average GPU use in the frames where the process was recorded, percent.
    pub gpu: f64,
    /// First frame the process was recorded in.
    pub first: i64,
    /// Last frame the process was recorded in.
    pub last: i64,
    /// Number of frames the process was recorded in.
    pub frames: u64,
}

/// Ranked process summaries over a range.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HistoryProcessTable {
    /// Number of frames recorded in the range.
    pub frames: u64,
    /// Distinct process instances before `limit`.
    pub total: usize,
    /// At most `limit` summaries, in the requested order.
    pub processes: Vec<HistoryProcessSummary>,
}

/// One process instance's trend over the buckets of a range.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProcessHistorySeries {
    pub name: String,
    pub pid: u32,
    pub create_time: Option<i64>,
    /// First frame the process was recorded in.
    pub first: i64,
    /// Last frame the process was recorded in.
    pub last: i64,
    /// Number of frames the process was recorded in.
    pub frames: u64,
    /// Bucket averages, aligned with `HistoryProcessTrend::ts`; None when the
    /// process was not recorded in the bucket.
    pub cpu: Vec<Option<f32>>,
    /// Peak private working set in the bucket, bytes.
    pub mem: Vec<Option<u64>>,
    /// Average I/O rate in the bucket, bytes per second.
    pub io: Vec<Option<u64>>,
    /// Average network rate over measured frames in the bucket, bytes per
    /// second; None when absent or not measured.
    pub net: Vec<Option<u64>>,
    /// Average GPU use in the bucket, percent.
    pub gpu: Vec<Option<f32>>,
}

/// Trends of every instance matching a PID in a range.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HistoryProcessTrend {
    /// True when at least one frame was recorded in the range.
    pub recorded: bool,
    /// Bucket timestamps, the same buckets as `series`.
    pub ts: Vec<i64>,
    /// Matching process instances, newest first. Empty while `recorded` is
    /// true means the process is not in the history of the range.
    pub processes: Vec<ProcessHistorySeries>,
}

/// A process instance whose memory climbed steadily over a period.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HistoryMemoryTrend {
    pub name: String,
    pub pid: u32,
    pub create_time: Option<i64>,
    /// First and last frame the process was seen in the period.
    pub first: i64,
    pub last: i64,
    /// Frames the process was recorded in.
    pub samples: u32,
    /// Growth from the first to the last recorded frame, bytes.
    pub increase: u64,
}

/// Memory growth trends found in a range.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HistoryMemoryTrends {
    /// True when at least one frame was recorded in the range.
    pub recorded: bool,
    pub processes: Vec<HistoryMemoryTrend>,
}

/// A resource watched for high-usage intervals.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum HistoryResource {
    Cpu,
    Memory,
    Gpu,
    Disk,
    Network,
}

/// Where a span without recorded frames lies, without asserting why.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum HistoryGapReason {
    /// Before the first frame recorded in the requested range.
    BeforeFirstFrame,
    /// After the last frame recorded in the requested range.
    AfterLastFrame,
    /// Missing frames between two recorded frames.
    BetweenFrames,
    /// No frame recorded anywhere in the requested range.
    NoFrames,
}

/// The busiest recorded process at a peak frame.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HistoryEventProcess {
    pub name: String,
    pub pid: u32,
    pub create_time: Option<i64>,
    /// The process's reading of the resource at the peak frame: percent for
    /// CPU, memory and GPU; bytes per second for disk and network. Memory is
    /// the share of total physical memory.
    pub value: f64,
}

/// A high-usage interval or a span without recorded frames.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum HistoryEvent {
    HighUsage {
        resource: HistoryResource,
        /// First frame of the interval.
        from: i64,
        /// End of the last frame of the interval.
        to: i64,
        /// Highest frame reading in the interval, in the resource's unit
        /// (memory is a percentage of total).
        peak: f64,
        #[serde(rename = "peakAt")]
        peak_at: i64,
        #[serde(rename = "topProcess")]
        top_process: Option<HistoryEventProcess>,
    },
    Gap {
        from: i64,
        to: i64,
        reason: HistoryGapReason,
        /// Expected frame slots missing from the interval.
        #[serde(rename = "missingFrames")]
        missing_frames: u64,
    },
}

/// High-usage intervals and gaps over a range.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HistoryEvents {
    /// Normal interval between frames; gaps smaller than one missing slot are
    /// not reported.
    pub sample_interval_ms: i64,
    /// Events and gaps found before `limit`.
    pub found: usize,
    pub truncated: bool,
    /// Newest first.
    pub events: Vec<HistoryEvent>,
}

// ---- Recording -------------------------------------------------------------------

#[derive(Default)]
struct ProcAcc {
    measured: bool,
    missing: u32,
    name: Arc<str>,
    pid: u32,
    create_time: i64,
    cpu: f64,
    mem: u64,
    io: f64,
    gpu: f64,
    net: f64,
    net_n: u32,
}

impl ProcAcc {
    fn divisor(&self, samples: u32) -> f64 {
        samples.saturating_sub(self.missing).max(1) as f64
    }
}

#[derive(Default)]
struct Window {
    start: i64,
    samples: u32,
    cpu: f64,
    cpu_peak: f32,
    gpu: f64,
    mem_used: u64,
    mem_total: u64,
    disk: f64,
    net: f64,
    battery: f64,
    battery_n: u32,
    battery_rate: f64,
    battery_rate_n: u32,
    procs: HashMap<Arc<str>, ProcAcc>,
}

struct DayFile {
    day: i64,
    path: PathBuf,
    out: Option<BufWriter<File>>,
    names: HashMap<Arc<str>, u16>,
    format: Format,
}

impl Drop for DayFile {
    fn drop(&mut self) {
        // Close the handle before the path stops counting as open, so the
        // compressor never starts on a file the recorder still owns.
        drop(self.out.take());
        unregister_open(&self.path);
    }
}

pub struct HistoryRecorder {
    dir: PathBuf,
    file: Option<DayFile>,
    window: Window,
}

impl HistoryRecorder {
    pub fn new(dir: PathBuf) -> Self {
        Self {
            dir,
            file: None,
            window: Window::default(),
        }
    }

    /// Deletes everything recorded so far, the frame in progress included;
    /// recording carries on into a new file.
    pub fn clear(&mut self) -> io::Result<()> {
        // Close the day file before deleting it.
        self.file = None;
        self.window = Window::default();
        clear(&self.dir)
    }

    /// Adds a sample; writes the previous frame once a sample of the next one arrives.
    pub fn record(&mut self, s: &Snapshot) {
        let slot = s.timestamp - s.timestamp.rem_euclid(FRAME_MS);
        if self.window.samples > 0 && slot != self.window.start {
            let window = std::mem::take(&mut self.window);
            // Losing a frame (disk full, folder gone) is not worth failing a sample over.
            if let Err(error) = self.write(&window) {
                crate::diagnostics::file_failure(
                    "history frame write",
                    &day_path(&self.dir, window.start.div_euclid(DAY_MS)),
                    &error,
                );
            }
        }
        let w = &mut self.window;
        if w.samples == 0 {
            w.start = slot;
        }
        w.samples += 1;
        w.cpu += s.system.cpu as f64;
        w.cpu_peak = w.cpu_peak.max(s.system.cpu);
        w.gpu += s.hardware.gpus.iter().map(|g| g.util).fold(0.0, f32::max) as f64;
        w.mem_used = s.system.mem_used;
        w.mem_total = s.system.mem_total;
        w.disk += s
            .hardware
            .disks
            .iter()
            .filter_map(|d| {
                d.read
                    .zip(d.write)
                    .map(|(read, write)| read.saturating_add(write))
            })
            .sum::<u64>() as f64;
        w.net += s.hardware.nics.iter().map(|n| n.rx + n.tx).sum::<u64>() as f64;
        // Across batteries the level is averaged and the flows summed, so a
        // single battery (the common case) is exact; partial rates (only some
        // batteries reporting) keep their sum.
        let mut battery = 0.0f64;
        let mut rate = 0.0f64;
        let mut has_rate = false;
        for b in &s.hardware.batteries {
            battery += b.percent as f64;
            if let Some(r) = b.rate {
                rate += r as f64;
                has_rate = true;
            }
        }
        if !s.hardware.batteries.is_empty() {
            w.battery += battery / s.hardware.batteries.len() as f64;
            w.battery_n += 1;
        }
        if has_rate {
            w.battery_rate += rate;
            w.battery_rate_n += 1;
        }
        for p in &s.processes {
            let acc = w
                .procs
                .entry(
                    p.instance_key
                        .clone()
                        .unwrap_or_else(|| format!("{}:{}", p.pid, p.create_time).into()),
                )
                .or_insert_with(|| ProcAcc {
                    name: p.name.clone(),
                    pid: p.pid,
                    ..Default::default()
                });
            if p.create_time > 0 {
                acc.create_time = p.create_time;
            }
            if p.stale || p.sample_reused || p.counters_pending {
                acc.missing += 1;
                continue;
            }
            acc.measured = true;
            acc.cpu += p.cpu as f64;
            acc.mem = acc.mem.max(p.private_ws);
            acc.io += (p.io_read + p.io_write + p.io_other) as f64;
            acc.gpu += p.gpu as f64;
            if let (Some(sent), Some(received)) = (p.net_sent, p.net_received) {
                acc.net += (sent + received) as f64;
                acc.net_n += 1;
            }
        }
    }

    fn write(&mut self, w: &Window) -> io::Result<()> {
        let day = w.start.div_euclid(DAY_MS);
        if self.file.as_ref().is_none_or(|f| f.day != day) {
            self.file = None;
            fs::create_dir_all(&self.dir)?;
            prune(&self.dir, day);
            let path = day_path(&self.dir, day);
            let opened = write_locked(&path, || open_day(&self.dir, day))?;
            self.file = Some(opened);
        }
        let file = self.file.as_mut().expect("opened above");
        let n = w.samples as f64;
        let mut procs: Vec<&ProcAcc> = w.procs.values().filter(|p| p.measured).collect();
        let mut picked: Vec<&ProcAcc> = Vec::new();
        let mut take = |key: &dyn Fn(&ProcAcc) -> f64, count: usize, floor: f64| {
            procs.sort_by(|a, b| key(b).total_cmp(&key(a)));
            for p in procs.iter().take(count).filter(|p| key(p) > floor) {
                if !picked.iter().any(|q| std::ptr::eq(*q, *p)) {
                    picked.push(*p);
                }
            }
        };
        take(&|p| p.cpu / p.divisor(w.samples), 6, 0.5);
        take(&|p| p.mem as f64, 6, 0.0);
        take(&|p| p.io / p.divisor(w.samples), 3, 0.0);
        take(&|p| p.gpu / p.divisor(w.samples), 3, 0.5);
        take(&|p| p.net / p.net_n.max(1) as f64, 3, 0.0);

        let mut buf = Vec::with_capacity(FRAME_HEAD + 1 + picked.len() * file.format.entry_size());
        let mut indices = Vec::with_capacity(picked.len());
        for p in &picked {
            let index = match file.names.get(&p.name) {
                Some(&i) => i,
                None => {
                    let Ok(i) = u16::try_from(file.names.len()) else {
                        continue;
                    };
                    let bytes = truncate_utf8(&p.name, 255);
                    buf.push(TAG_NAME);
                    buf.extend_from_slice(&i.to_le_bytes());
                    buf.push(bytes.len() as u8);
                    buf.extend_from_slice(bytes);
                    file.names.insert(p.name.clone(), i);
                    i
                }
            };
            indices.push((index, *p));
        }
        buf.push(TAG_FRAME);
        buf.extend_from_slice(&w.start.to_le_bytes());
        buf.extend_from_slice(&((w.cpu / n) as f32).to_le_bytes());
        buf.extend_from_slice(&w.cpu_peak.to_le_bytes());
        buf.extend_from_slice(&((w.gpu / n) as f32).to_le_bytes());
        buf.extend_from_slice(&w.mem_used.to_le_bytes());
        buf.extend_from_slice(&w.mem_total.to_le_bytes());
        buf.extend_from_slice(&((w.disk / n) as u64).to_le_bytes());
        buf.extend_from_slice(&((w.net / n) as u64).to_le_bytes());
        // -1 and NaN stand in for absence: levels are 0–100, rates are finite.
        let battery = (w.battery_n > 0).then_some(w.battery / w.battery_n as f64);
        buf.extend_from_slice(&(battery.map_or(-1.0, |v| v as f32)).to_le_bytes());
        let rate = (w.battery_rate_n > 0).then_some(w.battery_rate / w.battery_rate_n as f64);
        buf.extend_from_slice(&(rate.map_or(f32::NAN, |v| v as f32)).to_le_bytes());
        buf.push(indices.len() as u8);
        let clamp = |v: f64| v.clamp(0.0, u32::MAX as f64) as u32;
        for (index, p) in indices {
            let process_n = p.divisor(w.samples);
            let net_measured = p.net_n > 0;
            let net_rate = if net_measured {
                p.net / p.net_n as f64
            } else {
                0.0
            };
            buf.extend_from_slice(&index.to_le_bytes());
            buf.extend_from_slice(&p.pid.to_le_bytes());
            buf.extend_from_slice(&((p.cpu / process_n) as f32).to_le_bytes());
            buf.extend_from_slice(&clamp((p.mem / 1024) as f64).to_le_bytes());
            buf.extend_from_slice(&clamp(p.io / process_n).to_le_bytes());
            buf.extend_from_slice(&((p.gpu / process_n) as f32).to_le_bytes());
            buf.extend_from_slice(&clamp(net_rate).to_le_bytes());
            if file.format != Format::V2 {
                buf.extend_from_slice(&p.create_time.to_le_bytes());
            }
            if file.format == Format::V4 {
                buf.push(u8::from(net_measured));
            }
        }
        // One write and flush per frame, so readers and crashes see whole frames.
        let path = day_path(&self.dir, day);
        let file = self.file.as_mut().expect("opened above");
        write_locked(&path, || {
            let out = file.out.as_mut().expect("day file open");
            out.write_all(&buf)?;
            out.flush()
        })
    }
}

fn truncate_utf8(s: &str, max: usize) -> &[u8] {
    let mut end = s.len().min(max);
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    &s.as_bytes()[..end]
}

fn day_path(dir: &Path, day: i64) -> PathBuf {
    dir.join(format!("{}.hist", day_name(day)))
}

/// `YYYY-MM-DD` of a day number (days since the Unix epoch), proleptic Gregorian.
fn day_name(day: i64) -> String {
    // Howard Hinnant's civil_from_days.
    let z = day + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02}")
}

/// Day number of a `YYYY-MM-DD` name (the inverse of `day_name`).
/// The day a file in the history folder holds, if it is a day file.
fn day_of(file_name: &OsStr) -> Option<i64> {
    day_number(file_name.to_str()?.strip_suffix(".hist")?)
}

fn day_number(name: &str) -> Option<i64> {
    let mut it = name.split('-');
    let (y, m, d): (i64, i64, i64) = (
        it.next()?.parse().ok()?,
        it.next()?.parse().ok()?,
        it.next()?.parse().ok()?,
    );
    if it.next().is_some() || !(1..=12).contains(&m) || !(1..=31).contains(&d) {
        return None;
    }
    // Howard Hinnant's days_from_civil.
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = if m > 2 { m - 3 } else { m + 9 };
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    Some(era * 146_097 + doe - 719_468)
}

/// WOF file compression keeps its provider information in a reparse point
/// attached to the day file itself. It is not a link that redirects writes.
const IO_REPARSE_TAG_WOF: u32 = 0x8000_0017;

fn win32_code(error: windows::core::Error) -> u32 {
    let code = error.code().0 as u32;
    if code >> 16 == 0x8007 {
        code & 0xffff
    } else {
        code
    }
}

fn plain_check(handle: HANDLE, reparse_tag: u32) -> io::Result<()> {
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    unsafe { GetFileInformationByHandle(handle, &mut info) }
        .map_err(|error| io::Error::from_raw_os_error(win32_code(error) as i32))?;
    let attributes = info.dwFileAttributes;
    let reparse = attributes & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0;
    let directory = attributes & FILE_ATTRIBUTE_DIRECTORY.0 != 0;
    let kind = unsafe { GetFileType(handle) };
    if directory
        || kind != FILE_TYPE_DISK
        || info.nNumberOfLinks != 1
        || (reparse && reparse_tag != IO_REPARSE_TAG_WOF)
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "history day file is not a plain file",
        ));
    }
    Ok(())
}

fn verify_history_directory(dir: &Path) -> io::Result<()> {
    let folder = OpenOptions::new()
        .read(true)
        .custom_flags((FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT).0)
        .open(dir)?;
    let handle = HANDLE(folder.as_raw_handle());
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    unsafe { GetFileInformationByHandle(handle, &mut info) }
        .map_err(|error| io::Error::from_raw_os_error(win32_code(error) as i32))?;
    let attributes = info.dwFileAttributes;
    if attributes & FILE_ATTRIBUTE_DIRECTORY.0 == 0
        || attributes & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0
        || unsafe { GetFileType(handle) } != FILE_TYPE_DISK
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "history directory is not a plain directory",
        ));
    }
    Ok(())
}

fn verify_day_file(file: &File) -> io::Result<()> {
    let handle = HANDLE(file.as_raw_handle());
    let mut tag = FILE_ATTRIBUTE_TAG_INFO::default();
    let has_tag = unsafe {
        GetFileInformationByHandleEx(
            handle,
            FileAttributeTagInfo,
            (&mut tag as *mut FILE_ATTRIBUTE_TAG_INFO).cast(),
            std::mem::size_of::<FILE_ATTRIBUTE_TAG_INFO>() as u32,
        )
    }
    .is_ok();
    plain_check(handle, if has_tag { tag.ReparseTag } else { 0 })
}

/// Opens a day file for appending: validates what is there (cutting off a
/// torn last record) and reloads its name table. Must be called under the
/// path's write lock. A file still pending deletion was cleared, so recording
/// restarts it empty and cancels the scheduled deletion.
fn open_day(dir: &Path, day: i64) -> io::Result<DayFile> {
    verify_history_directory(dir)?;
    let path = day_path(dir, day);
    let was_pending = take_pending_delete(&path);
    // Open the path once with reparse points visible, then do every read,
    // truncation and write through this handle so a link cannot redirect them.
    let mut file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0)
        .open(&path)?;
    verify_day_file(&file)?;
    let mut names = HashMap::new();
    let mut valid = 0u64;
    let mut format = Format::V4;
    if !was_pending {
        use std::io::Seek;
        file.seek(io::SeekFrom::Start(0))?;
        if let Some(bytes) = read_limited(&mut file, DAY_FILE_LIMIT)?
            && let Some(detected) = Format::of(&bytes)
        {
            format = detected;
            let mut table = Vec::new();
            valid = parse(&bytes, &mut table, |_, _, _, _| true) as u64;
            for (i, name) in table.into_iter().enumerate() {
                names.insert(Arc::from(name.as_str()), i as u16);
            }
        }
    }
    file.set_len(valid)?;
    let mut out = BufWriter::new(file);
    use std::io::Seek;
    out.seek(io::SeekFrom::End(0))?;
    if valid == 0 {
        out.write_all(format.magic())?;
        out.flush()?;
    }
    register_open(&path);
    Ok(DayFile {
        day,
        path,
        out: Some(out),
        names,
        format,
    })
}

/// Deletes day files older than the retention window. Never waits for the
/// compression lock; a busy file is scheduled for the compressor to remove.
fn prune(dir: &Path, today: i64) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        if day_of(&entry.file_name()).is_some_and(|d| d <= today - KEEP_DAYS) {
            let path = entry.path();
            if let Err(error) = delete_or_schedule(&path) {
                crate::diagnostics::file_failure(
                    "history retention cleanup",
                    &entry.path(),
                    &error,
                );
            }
        }
    }
}

/// Deletes day files that have aged out. Recording does this whenever it
/// starts a new file; this is for when history is not being recorded.
pub fn prune_expired(dir: &Path) {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64);
    prune(dir, now.div_euclid(DAY_MS));
}

/// Deletes every day file in the folder. Nothing may be recording into it
/// (`HistoryRecorder::clear` closes its file first). Files locked by
/// compression are scheduled for deletion instead of blocking the caller.
pub fn clear(dir: &Path) -> io::Result<()> {
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e),
    };
    for entry in entries {
        let entry = entry?;
        if day_of(&entry.file_name()).is_some() {
            let path = entry.path();
            delete_or_schedule(&path)?;
        }
    }
    // The daily SMART snapshots live in the same folder and clear with the history.
    match fs::remove_file(dir.join(crate::hardware::disk_details::smart_history::FILE_NAME)) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    Ok(())
}

// ---- Compression ------------------------------------------------------------------

fn unix_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64)
}

/// Compresses past UTC day files one at a time with Windows file compression
/// (WOF LZX), skipping today's open file. Returns how long to wait before the
/// next retry of an open or busy file, or None to wait for the next UTC day.
fn compress_past_days(
    dir: &Path,
    today: i64,
    state: &mut CompressorState,
    now: Instant,
) -> Option<Duration> {
    if state.unsupported_volume {
        return None;
    }
    let mut next_wake: Option<Duration> = None;
    for day in days(dir) {
        if day >= today {
            continue;
        }
        let path = day_path(dir, day);
        if is_pending_delete(&path) {
            continue;
        }
        if is_open(&path) {
            let deadline = state.retry_deadline(&path, now, true);
            let wait = deadline.saturating_duration_since(now);
            next_wake = Some(next_wake.map_or(wait, |current| current.min(wait)));
            continue;
        }
        let Some(tag) = file_tag(&path) else {
            continue;
        };
        if state.skipped(&path, tag) {
            state.forget(&path);
            continue;
        }
        if state.failed.get(&path) == Some(&today) {
            continue;
        }
        if let Some(retry) = state.retries.get(&path).copied() {
            // A file that was open and is now closed is processed immediately;
            // a busy file waits out its growing retry interval.
            if !retry.open && now < retry.next {
                let wait = retry.next.saturating_duration_since(now);
                next_wake = Some(next_wake.map_or(wait, |current| current.min(wait)));
                continue;
            }
        }
        let outcome = write_locked(&path, || {
            if is_open(&path) {
                Compression::Busy
            } else {
                compress_file(&path)
            }
        });
        match outcome {
            Compression::Compressed => {
                log::info!(
                    target: "goodgood::history",
                    "history day compressed; day={}; disk_bytes={}",
                    day_name(day),
                    compressed_file_size(&path).unwrap_or(0)
                );
                if let Some(tag) = file_tag(&path) {
                    state.skip(&path, tag);
                } else {
                    state.forget(&path);
                }
            }
            Compression::AlreadyCompressed | Compression::NotBeneficial => {
                if let Some(tag) = file_tag(&path) {
                    state.skip(&path, tag);
                } else {
                    state.forget(&path);
                }
            }
            Compression::Unsupported => {
                state.unsupported_volume = true;
                break;
            }
            Compression::Busy => {
                let delay = state
                    .retry_deadline(&path, now, false)
                    .saturating_duration_since(now);
                next_wake = Some(next_wake.map_or(delay, |current| current.min(delay)));
            }
            Compression::Missing => state.forget(&path),
            Compression::Failed(code) => {
                crate::diagnostics::file_failure(
                    "history compression",
                    &path,
                    &io::Error::from_raw_os_error(code as i32),
                );
                state.failed.insert(path.clone(), today);
                state.retries.remove(&path);
            }
        }
    }
    next_wake
}

fn wait_until(deadline_ms: i64) {
    loop {
        let remaining = deadline_ms.saturating_sub(unix_ms());
        if remaining <= 0 {
            return;
        }
        let timeout = Duration::from_millis(remaining as u64).min(COMPRESS_MAX_SLEEP);
        if wait_for_compressor(timeout) {
            return;
        }
    }
}

/// Starts the background compressor for `dir` after a settling delay, then
/// again whenever the UTC date changes. Errors only log; recording is never
/// blocked by a compression failure.
pub fn start_compression(dir: PathBuf) {
    let _ = std::thread::Builder::new()
        .name("goodgood-history-compress".into())
        .spawn(move || {
            unsafe {
                let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_LOWEST);
            }
            std::thread::sleep(COMPRESS_START_DELAY);
            let mut state = CompressorState::default();
            loop {
                drain_pending_deletes();
                let today = unix_ms().div_euclid(DAY_MS);
                if let Some(wait) = compress_past_days(&dir, today, &mut state, Instant::now()) {
                    wait_until(unix_ms() + wait.as_millis() as i64);
                    continue;
                }
                let next = (today + 1) * DAY_MS + COMPRESS_MIDNIGHT_MARGIN_MS;
                wait_until(next);
            }
        });
}

// ---- Reading -----------------------------------------------------------------------

/// Reads the fixed-size system header of one frame.
fn frame_point(b: &[u8]) -> HistoryPoint {
    let f32_at = |i: usize| f32::from_le_bytes(b[i..i + 4].try_into().unwrap());
    let u64_at = |i: usize| u64::from_le_bytes(b[i..i + 8].try_into().unwrap());
    HistoryPoint {
        ts: i64::from_le_bytes(b[0..8].try_into().unwrap()),
        frame_ts: i64::from_le_bytes(b[0..8].try_into().unwrap()),
        cpu_peak_ts: i64::from_le_bytes(b[0..8].try_into().unwrap()),
        cpu: f32_at(8),
        cpu_peak: f32_at(12),
        gpu: f32_at(16),
        mem_used: u64_at(20),
        mem_total: u64_at(28),
        disk: u64_at(36),
        net: u64_at(44),
        battery: {
            let v = f32_at(52);
            (v >= 0.0).then_some(v)
        },
        battery_rate: {
            let v = f32_at(56);
            v.is_finite().then_some(v)
        },
    }
}

/// Walks the records of one file, calling `frame` with each frame's system
/// point, its raw entries and the names defined so far; stops early when
/// `frame` returns false. Returns the length of the valid prefix.
fn parse(
    bytes: &[u8],
    names: &mut Vec<String>,
    mut frame: impl FnMut(&HistoryPoint, &[u8], &[String], Format) -> bool,
) -> usize {
    let format = Format::of(bytes).unwrap_or(Format::V4);
    let entry_size = format.entry_size();
    let mut at = MAGIC.len();
    if at > bytes.len() {
        return 0;
    }
    let mut valid = at;
    let mut frames = 0usize;
    let u16_at = |b: &[u8], i: usize| u16::from_le_bytes([b[i], b[i + 1]]);
    while at < bytes.len() {
        match bytes[at] {
            TAG_NAME => {
                if at + 4 > bytes.len() {
                    break;
                }
                let len = bytes[at + 3] as usize;
                let end = at + 4 + len;
                if end > bytes.len() {
                    break;
                }
                let index = u16_at(bytes, at + 1) as usize;
                let name = String::from_utf8_lossy(&bytes[at + 4..end]).into_owned();
                if index == names.len() {
                    names.push(name);
                }
                at = end;
            }
            TAG_FRAME => {
                if frames >= MAX_DAY_FRAMES || at + 1 + FRAME_HEAD > bytes.len() {
                    break;
                }
                let b = &bytes[at + 1..];
                let point = frame_point(b);
                let count = b[60] as usize;
                if count > MAX_FRAME_ENTRIES {
                    break;
                }
                let end = at + 1 + FRAME_HEAD + count * entry_size;
                if end > bytes.len() {
                    break;
                }
                at = end;
                valid = at;
                frames += 1;
                if !frame(&point, &bytes[end - count * entry_size..end], names, format) {
                    return valid;
                }
                continue;
            }
            _ => break,
        }
        valid = at;
    }
    valid
}

fn entries(raw: &[u8], names: &[String], format: Format) -> Vec<HistoryProcess> {
    let mut processes: Vec<HistoryProcess> = raw
        .chunks_exact(format.entry_size())
        .map(|e| {
            let u32_at = |i: usize| u32::from_le_bytes(e[i..i + 4].try_into().unwrap());
            let f32_at = |i: usize| f32::from_le_bytes(e[i..i + 4].try_into().unwrap());
            let name = u16::from_le_bytes([e[0], e[1]]) as usize;
            let net = u32_at(22) as u64;
            HistoryProcess {
                name: names.get(name).cloned().unwrap_or_default(),
                pid: u32_at(2),
                create_time: if format == Format::V2 {
                    None
                } else {
                    let created = i64::from_le_bytes(e[ENTRY..ENTRY_V3].try_into().unwrap());
                    (created > 0).then_some(created)
                },
                cpu: f32_at(6),
                mem: u32_at(10) as u64 * 1024,
                io: u32_at(14) as u64,
                gpu: f32_at(18),
                net: match format {
                    Format::V4 => ((e[ENTRY_V3] & 1) != 0).then_some(net),
                    Format::V2 | Format::V3 => Some(net),
                },
            }
        })
        .collect();
    // v2 and v3 have no per-entry measurement flag: a frame whose process
    // network values are all zero was written without a network measurement.
    if format != Format::V4
        && !processes.is_empty()
        && processes.iter().all(|process| process.net == Some(0))
    {
        for process in &mut processes {
            process.net = None;
        }
    }
    processes
}

/// Day files in the folder, oldest first, excluding files pending deletion.
fn days(dir: &Path) -> Vec<i64> {
    let mut days: Vec<i64> = fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| !is_pending_delete(&e.path()))
        .filter_map(|e| day_of(&e.file_name()))
        .collect();
    days.sort_unstable();
    days
}

fn read_limited(mut reader: impl Read, limit: usize) -> io::Result<Option<Vec<u8>>> {
    let mut bytes = Vec::new();
    let mut chunk = [0u8; 16 * 1024];
    loop {
        let room = limit.saturating_add(1).saturating_sub(bytes.len());
        if room == 0 {
            return Ok(None);
        }
        let want = room.min(chunk.len());
        let read = reader.read(&mut chunk[..want])?;
        if read == 0 {
            return Ok(Some(bytes));
        }
        bytes.extend_from_slice(&chunk[..read]);
        if bytes.len() > limit {
            return Ok(None);
        }
    }
}

fn read_day_file(path: &Path) -> io::Result<Option<Vec<u8>>> {
    let mut file = File::open(path)?;
    if file.metadata()?.len() > DAY_FILE_LIMIT as u64 {
        return Ok(None);
    }
    read_limited(&mut file, DAY_FILE_LIMIT)
}

fn read_day(dir: &Path, day: i64) -> Option<Vec<u8>> {
    let path = day_path(dir, day);
    if is_pending_delete(&path) {
        return None;
    }
    let bytes = read_locked(&path, || read_day_file(&path))
        .inspect_err(|error| {
            if error.kind() != io::ErrorKind::NotFound {
                crate::diagnostics::file_failure("history read", &path, error);
            }
        })
        .ok()??;
    Format::of(&bytes).is_some().then_some(bytes)
}

/// Unix ms of the oldest frame.
fn first_frame(dir: &Path, days: &[i64]) -> Option<i64> {
    for &day in days {
        let Some(bytes) = read_day(dir, day) else {
            continue;
        };
        let mut first = None;
        parse(&bytes, &mut Vec::new(), |p, _, _, _| {
            first = Some(p.ts);
            false
        });
        if first.is_some() {
            return first;
        }
    }
    None
}

/// Size on disk and the oldest frame.
pub fn usage(dir: &Path) -> HistoryUsage {
    let bytes = fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| day_of(&e.file_name()).is_some())
        .filter(|e| !is_pending_delete(&e.path()))
        // Through the path, not the directory listing: the listing's size of
        // today's file (open for appending) lags behind. Compressed files
        // count their actual disk size, not their logical length.
        .filter_map(|e| {
            let path = e.path();
            read_locked(&path, || {
                compressed_file_size(&path).or_else(|| fs::metadata(&path).ok().map(|m| m.len()))
            })
        })
        .sum();
    HistoryUsage {
        bytes,
        first: first_frame(dir, &days(dir)),
    }
}

/// Unix ms of the first and the last recorded frame.
pub fn range(dir: &Path) -> Option<(i64, i64)> {
    let days = days(dir);
    let first = first_frame(dir, &days);
    let mut last = None;
    for &day in days.iter().rev() {
        let Some(bytes) = read_day(dir, day) else {
            continue;
        };
        parse(&bytes, &mut Vec::new(), |p, _, _, _| {
            last = Some(p.ts);
            true
        });
        if last.is_some() {
            break;
        }
    }
    Some((first?, last?))
}

/// System totals between `from` and `to` (Unix ms), averaged into at most
/// `buckets` points; empty buckets are left out, so gaps (GoodGood not running)
/// stay gaps. The CPU peak is the highest of the bucket.
pub fn series(dir: &Path, from: i64, to: i64, buckets: usize) -> Vec<HistoryPoint> {
    if to <= from || buckets == 0 {
        return Vec::new();
    }
    #[derive(Default, Clone)]
    struct Acc {
        n: u32,
        ts: f64,
        frame_ts: i64,
        cpu_peak_ts: i64,
        cpu: f64,
        cpu_peak: f32,
        gpu: f64,
        mem_used: f64,
        mem_total: u64,
        disk: f64,
        net: f64,
        battery: f64,
        battery_n: u32,
        battery_rate: f64,
        battery_rate_n: u32,
    }
    let mut acc = vec![Acc::default(); buckets];
    let span = (to - from) as f64;
    for day in days(dir) {
        if (day + 1) * DAY_MS <= from || day * DAY_MS > to {
            continue;
        }
        let Some(bytes) = read_day(dir, day) else {
            continue;
        };
        parse(&bytes, &mut Vec::new(), |p, _, _, _| {
            if p.ts >= from && p.ts <= to {
                let i = (((p.ts - from) as f64 / span) * buckets as f64) as usize;
                let a = &mut acc[i.min(buckets - 1)];
                if a.n == 0 {
                    a.frame_ts = p.ts;
                }
                if a.n == 0
                    || p.cpu_peak > a.cpu_peak
                    || (p.cpu_peak == a.cpu_peak && p.ts < a.cpu_peak_ts)
                {
                    a.cpu_peak_ts = p.ts;
                }
                a.n += 1;
                a.ts += p.ts as f64;
                a.cpu += p.cpu as f64;
                a.cpu_peak = a.cpu_peak.max(p.cpu_peak);
                a.gpu += p.gpu as f64;
                a.mem_used += p.mem_used as f64;
                a.mem_total = p.mem_total;
                a.disk += p.disk as f64;
                a.net += p.net as f64;
                if let Some(v) = p.battery {
                    a.battery += v as f64;
                    a.battery_n += 1;
                }
                if let Some(v) = p.battery_rate {
                    a.battery_rate += v as f64;
                    a.battery_rate_n += 1;
                }
            }
            true
        });
    }
    acc.into_iter()
        .filter(|a| a.n > 0)
        .map(|a| {
            let n = a.n as f64;
            HistoryPoint {
                ts: (a.ts / n) as i64,
                frame_ts: a.frame_ts,
                cpu_peak_ts: a.cpu_peak_ts,
                cpu: (a.cpu / n) as f32,
                cpu_peak: a.cpu_peak,
                gpu: (a.gpu / n) as f32,
                mem_used: (a.mem_used / n) as u64,
                mem_total: a.mem_total,
                disk: (a.disk / n) as u64,
                net: (a.net / n) as u64,
                battery: (a.battery_n > 0).then_some((a.battery / a.battery_n as f64) as f32),
                battery_rate: (a.battery_rate_n > 0)
                    .then_some((a.battery_rate / a.battery_rate_n as f64) as f32),
            }
        })
        .collect()
}

/// The frame closest to `ts`, if one lies within a minute of it.
pub fn moment(dir: &Path, ts: i64) -> Option<HistoryMoment> {
    let day = ts.div_euclid(DAY_MS);
    let mut best: Option<(i64, HistoryMoment)> = None;
    // A moment within a minute of midnight may sit in the neighbouring file.
    let first = (ts - 60_000).div_euclid(DAY_MS).min(day);
    let last = (ts + 60_000).div_euclid(DAY_MS).max(day);
    for d in first..=last {
        let Some(bytes) = read_day(dir, d) else {
            continue;
        };
        let mut names = Vec::new();
        parse(&bytes, &mut names, |p, raw, names, format| {
            let dist = (p.ts - ts).abs();
            if dist <= 60_000 && best.as_ref().is_none_or(|(b, _)| dist < *b) {
                best = Some((
                    dist,
                    HistoryMoment {
                        system: p.clone(),
                        processes: entries(raw, names, format),
                    },
                ));
            }
            // Frames are in time order: past the target and getting further, stop.
            !(p.ts > ts && dist > 60_000)
        });
    }
    best.map(|(_, m)| m)
}

// ---- Range queries for AI access ---------------------------------------------------

/// Supported history metrics. Only values GoodGood actually writes are listed:
/// there is no NPU, temperature or per-adapter history in the day files.
const METRIC_SPECS: &[MetricSpec] = &[
    MetricSpec {
        key: "cpu",
        label: "CPU",
        unit: "%",
        group: HistoryMetricGroup::System,
    },
    MetricSpec {
        key: "cpuPeak",
        label: "CPU peak",
        unit: "%",
        group: HistoryMetricGroup::System,
    },
    MetricSpec {
        key: "gpu",
        label: "GPU",
        unit: "%",
        group: HistoryMetricGroup::System,
    },
    MetricSpec {
        key: "memUsed",
        label: "Memory used",
        unit: "bytes",
        group: HistoryMetricGroup::System,
    },
    MetricSpec {
        key: "memTotal",
        label: "Memory total",
        unit: "bytes",
        group: HistoryMetricGroup::System,
    },
    MetricSpec {
        key: "disk",
        label: "Disk",
        unit: "bytes/s",
        group: HistoryMetricGroup::System,
    },
    MetricSpec {
        key: "net",
        label: "Network",
        unit: "bytes/s",
        group: HistoryMetricGroup::System,
    },
    MetricSpec {
        key: "battery",
        label: "Battery level",
        unit: "%",
        group: HistoryMetricGroup::System,
    },
    MetricSpec {
        key: "batteryRate",
        label: "Battery power",
        unit: "mW",
        group: HistoryMetricGroup::System,
    },
    MetricSpec {
        key: "process.cpu",
        label: "Process CPU",
        unit: "%",
        group: HistoryMetricGroup::Process,
    },
    MetricSpec {
        key: "process.mem",
        label: "Process memory",
        unit: "bytes",
        group: HistoryMetricGroup::Process,
    },
    MetricSpec {
        key: "process.io",
        label: "Process I/O",
        unit: "bytes/s",
        group: HistoryMetricGroup::Process,
    },
    MetricSpec {
        key: "process.gpu",
        label: "Process GPU",
        unit: "%",
        group: HistoryMetricGroup::Process,
    },
    MetricSpec {
        key: "process.net",
        label: "Process network",
        unit: "bytes/s",
        group: HistoryMetricGroup::Process,
    },
];

#[derive(Clone, Copy)]
struct MetricSpec {
    key: &'static str,
    label: &'static str,
    unit: &'static str,
    group: HistoryMetricGroup,
}

#[derive(Default)]
struct MetricStats {
    samples: u64,
    first: Option<i64>,
    last: Option<i64>,
}

impl MetricStats {
    fn note(&mut self, ts: i64) {
        self.samples += 1;
        self.first = Some(self.first.map_or(ts, |value| value.min(ts)));
        self.last = Some(self.last.map_or(ts, |value| value.max(ts)));
    }
}

/// Walks the frames of `[from, to]` in day-file order.
fn scan_range(
    dir: &Path,
    from: i64,
    to: i64,
    mut frame: impl FnMut(&HistoryPoint, &[u8], &[String], Format),
) {
    if to < from {
        return;
    }
    for day in days(dir) {
        if (day + 1) * DAY_MS <= from || day * DAY_MS > to {
            continue;
        }
        let Some(bytes) = read_day(dir, day) else {
            continue;
        };
        let mut names = Vec::new();
        parse(&bytes, &mut names, |point, raw, names, format| {
            if point.ts >= from && point.ts <= to {
                frame(point, raw, names, format);
            }
            true
        });
    }
}

/// Metrics GoodGood recorded in `[from, to]`: every supported key with its
/// display label, unit and whether the range carries values for it. Keys that
/// Argus records but GoodGood does not (NPU, temperatures, per-adapter network
/// and disk channels) are not listed.
pub fn metrics(dir: &Path, from: i64, to: i64) -> Vec<HistoryMetric> {
    let mut stats: Vec<MetricStats> = (0..METRIC_SPECS.len())
        .map(|_| MetricStats::default())
        .collect();
    if to >= from {
        scan_range(dir, from, to, |point, raw, names, format| {
            let procs = if raw.is_empty() {
                Vec::new()
            } else {
                entries(raw, names, format)
            };
            let any_process = !procs.is_empty();
            let process_net = procs.iter().any(|process| process.net.is_some());
            let present = [
                true,
                true,
                true,
                true,
                true,
                true,
                true,
                point.battery.is_some(),
                point.battery_rate.is_some(),
                any_process,
                any_process,
                any_process,
                any_process,
                process_net,
            ];
            for (index, present) in present.into_iter().enumerate() {
                if present {
                    stats[index].note(point.ts);
                }
            }
        });
    }
    METRIC_SPECS
        .iter()
        .zip(stats)
        .map(|(spec, stats)| HistoryMetric {
            key: spec.key.to_owned(),
            label: spec.label.to_owned(),
            unit: spec.unit.to_owned(),
            group: spec.group,
            available: stats.samples > 0,
            samples: stats.samples,
            first: stats.first,
            last: stats.last,
        })
        .collect()
}

fn series_unit(key: &str) -> Option<&'static str> {
    match key {
        "cpu" | "cpuPeak" | "gpu" | "battery" => Some("%"),
        "memUsed" | "memTotal" => Some("bytes"),
        "disk" | "net" => Some("bytes/s"),
        "batteryRate" => Some("mW"),
        _ => None,
    }
}

fn series_value(key: &str, point: &HistoryPoint) -> Option<f64> {
    match key {
        "cpu" => Some(f64::from(point.cpu)),
        "cpuPeak" => Some(f64::from(point.cpu_peak)),
        "gpu" => Some(f64::from(point.gpu)),
        "memUsed" => Some(point.mem_used as f64),
        "memTotal" => Some(point.mem_total as f64),
        "disk" => Some(point.disk as f64),
        "net" => Some(point.net as f64),
        "battery" => point.battery.map(f64::from),
        "batteryRate" => point.battery_rate.map(f64::from),
        _ => None,
    }
}

#[derive(Clone, Default)]
struct SeriesAcc {
    sum: f64,
    count: u64,
    max: Option<f64>,
}

impl SeriesAcc {
    fn add(&mut self, value: f64) {
        self.sum += value;
        self.count += 1;
        self.max = Some(self.max.map_or(value, |high| high.max(value)));
    }
}

/// System metric columns for `keys` over `[from, to]`, divided into at most
/// `buckets` buckets with the same boundaries and averaging as `series`. Empty
/// buckets are left out, so gaps stay gaps. Unknown and process keys are
/// returned in `unknown`; they do not produce columns.
pub fn series_keys(dir: &Path, from: i64, to: i64, buckets: usize, keys: &[&str]) -> HistorySeries {
    let mut known: Vec<(String, &'static str)> = Vec::new();
    let mut unknown = Vec::new();
    for &key in keys {
        if let Some(unit) = series_unit(key) {
            if !known.iter().any(|(existing, _)| existing == key) {
                known.push((key.to_owned(), unit));
            }
        } else if !unknown.iter().any(|existing| existing == key) {
            unknown.push(key.to_owned());
        }
    }
    let mut ts_sum = vec![0f64; buckets];
    let mut frame_count = vec![0u32; buckets];
    let mut acc = vec![vec![SeriesAcc::default(); known.len()]; buckets];
    if to > from && buckets > 0 {
        let span = (to - from) as f64;
        scan_range(dir, from, to, |point, _, _, _| {
            let index = (((point.ts - from) as f64 / span) * buckets as f64) as usize;
            let index = index.min(buckets - 1);
            frame_count[index] += 1;
            ts_sum[index] += point.ts as f64;
            for (column, (key, _)) in known.iter().enumerate() {
                if let Some(value) = series_value(key, point) {
                    acc[index][column].add(value);
                }
            }
        });
    }
    let present: Vec<usize> = (0..buckets)
        .filter(|&index| frame_count[index] > 0)
        .collect();
    let ts = present
        .iter()
        .map(|&index| (ts_sum[index] / frame_count[index] as f64) as i64)
        .collect();
    let mut columns = BTreeMap::new();
    for (column, (key, unit)) in known.iter().enumerate() {
        let mean = present
            .iter()
            .map(|&index| {
                let a = &acc[index][column];
                (a.count > 0).then_some(a.sum / a.count as f64)
            })
            .collect();
        let max = present
            .iter()
            .map(|&index| acc[index][column].max)
            .collect();
        columns.insert(
            key.clone(),
            HistorySeriesColumn {
                unit: (*unit).to_owned(),
                mean,
                max,
            },
        );
    }
    HistorySeries {
        ts,
        columns,
        unknown,
    }
}

fn frame_bytes(rate_per_second: u64) -> u64 {
    let bytes = u128::from(rate_per_second) * FRAME_MS as u128 / 1000;
    bytes.min(u128::from(u64::MAX)) as u64
}

struct ProcessAgg {
    cpu_sum: f64,
    cpu_peak: f64,
    mem_peak: u64,
    io_total: u64,
    net_total: Option<u64>,
    gpu_sum: f64,
    frames: u64,
    first: i64,
    last: i64,
}

/// Processes recorded in `[from, to]`, grouped by the history format's identity
/// (name, PID and creation time) and ranked by `sort`. CPU and GPU are averages
/// over the frames where the process was recorded, memory is the peak, and
/// disk and network are byte totals over those frames estimated from the
/// recorded rates. At most `limit` summaries are returned.
pub fn process_table(
    dir: &Path,
    from: i64,
    to: i64,
    sort: HistoryProcessSort,
    limit: usize,
) -> HistoryProcessTable {
    let mut frames = 0u64;
    let mut map: HashMap<(String, u32, Option<i64>), ProcessAgg> = HashMap::new();
    if to >= from {
        scan_range(dir, from, to, |point, raw, names, format| {
            frames += 1;
            if raw.is_empty() {
                return;
            }
            for entry in entries(raw, names, format) {
                let HistoryProcess {
                    name,
                    pid,
                    create_time,
                    cpu,
                    mem,
                    io,
                    gpu,
                    net,
                } = entry;
                match map.entry((name, pid, create_time)) {
                    Entry::Occupied(mut slot) => {
                        let acc = slot.get_mut();
                        acc.cpu_sum += f64::from(cpu);
                        acc.cpu_peak = acc.cpu_peak.max(f64::from(cpu));
                        acc.mem_peak = acc.mem_peak.max(mem);
                        acc.io_total = acc.io_total.saturating_add(frame_bytes(io));
                        if let Some(rate) = net {
                            let total = acc.net_total.unwrap_or(0);
                            acc.net_total = Some(total.saturating_add(frame_bytes(rate)));
                        }
                        acc.gpu_sum += f64::from(gpu);
                        acc.frames += 1;
                        acc.first = acc.first.min(point.ts);
                        acc.last = acc.last.max(point.ts);
                    }
                    Entry::Vacant(slot) => {
                        slot.insert(ProcessAgg {
                            cpu_sum: f64::from(cpu),
                            cpu_peak: f64::from(cpu),
                            mem_peak: mem,
                            io_total: frame_bytes(io),
                            net_total: net.map(frame_bytes),
                            gpu_sum: f64::from(gpu),
                            frames: 1,
                            first: point.ts,
                            last: point.ts,
                        });
                    }
                }
            }
        });
    }
    let mut processes: Vec<HistoryProcessSummary> = map
        .into_iter()
        .map(|((name, pid, create_time), acc)| {
            let n = acc.frames as f64;
            HistoryProcessSummary {
                name,
                pid,
                create_time,
                cpu: acc.cpu_sum / n,
                cpu_peak: acc.cpu_peak,
                mem_peak: acc.mem_peak,
                io_total: acc.io_total,
                net_total: acc.net_total,
                gpu: acc.gpu_sum / n,
                first: acc.first,
                last: acc.last,
                frames: acc.frames,
            }
        })
        .collect();
    processes.sort_by(|a, b| {
        let order = match sort {
            HistoryProcessSort::Cpu => b.cpu.total_cmp(&a.cpu),
            HistoryProcessSort::CpuPeak => b.cpu_peak.total_cmp(&a.cpu_peak),
            HistoryProcessSort::Memory => b.mem_peak.cmp(&a.mem_peak),
            HistoryProcessSort::Disk => b.io_total.cmp(&a.io_total),
            HistoryProcessSort::Network => b.net_total.cmp(&a.net_total),
            HistoryProcessSort::Gpu => b.gpu.total_cmp(&a.gpu),
        };
        order
            .then_with(|| a.name.cmp(&b.name))
            .then_with(|| a.pid.cmp(&b.pid))
            .then_with(|| a.create_time.cmp(&b.create_time))
    });
    let total = processes.len();
    processes.truncate(limit);
    HistoryProcessTable {
        frames,
        total,
        processes,
    }
}

#[derive(Default)]
struct TrendBucket {
    frames: u32,
    cpu_sum: f64,
    mem_max: u64,
    io_sum: f64,
    net_sum: u64,
    net_samples: u32,
    gpu_sum: f64,
}

struct TrendInstance {
    name: String,
    create_time: Option<i64>,
    first: i64,
    last: i64,
    frames: u64,
    buckets: Vec<Option<TrendBucket>>,
}

/// Trends for one PID over `[from, to]`, at most `points` buckets using the
/// same bucket boundaries as `series`. `create_time` and `name`, when given,
/// select one instance of a reused PID exactly. A range with no frames sets
/// `recorded` false; `processes` being empty while `recorded` is true means the
/// PID was not in the history of the range.
/// Finds process instances whose recorded private working set grew almost
/// continuously over `[from, to]`. A trend needs enough frames and time, a
/// clear increase, few down steps, and the last value near the peak; short or
/// noisy series are left out.
pub fn memory_trends(dir: &Path, from: i64, to: i64) -> HistoryMemoryTrends {
    const MIN_SAMPLES: u32 = 12;
    const MIN_SPAN_MS: i64 = 60_000;
    const MIN_INCREASE: u64 = 8 * 1024 * 1024;
    struct State {
        name: String,
        pid: u32,
        create_time: Option<i64>,
        first: i64,
        last: i64,
        samples: u32,
        first_mem: u64,
        last_mem: u64,
        max_mem: u64,
        prev_mem: u64,
        rising_steps: u32,
    }
    let mut states: HashMap<(String, u32, Option<i64>), State> = HashMap::new();
    let mut recorded = false;
    if to >= from {
        scan_range(dir, from, to, |point, raw, names, format| {
            recorded = true;
            if raw.is_empty() {
                return;
            }
            for entry in entries(raw, names, format) {
                let key = (entry.name, entry.pid, entry.create_time);
                match states.entry(key) {
                    Entry::Occupied(mut slot) => {
                        let state = slot.get_mut();
                        // A tiny dip is tolerated; a real drop is a down step.
                        let tolerance = (state.prev_mem / 100).max(512 * 1024);
                        if entry.mem.saturating_add(tolerance) >= state.prev_mem {
                            state.rising_steps += 1;
                        }
                        state.samples = state.samples.saturating_add(1);
                        state.last = point.ts;
                        state.last_mem = entry.mem;
                        state.max_mem = state.max_mem.max(entry.mem);
                        state.prev_mem = entry.mem;
                    }
                    Entry::Vacant(slot) => {
                        let (name, pid, create_time) = slot.key().clone();
                        slot.insert(State {
                            name,
                            pid,
                            create_time,
                            first: point.ts,
                            last: point.ts,
                            samples: 1,
                            first_mem: entry.mem,
                            last_mem: entry.mem,
                            max_mem: entry.mem,
                            prev_mem: entry.mem,
                            rising_steps: 0,
                        });
                    }
                }
            }
        });
    }
    let mut processes: Vec<HistoryMemoryTrend> = states
        .into_values()
        .filter(|state| {
            if state.samples < MIN_SAMPLES || state.last - state.first < MIN_SPAN_MS {
                return false;
            }
            let steps = state.samples - 1;
            // At least four in five steps may not fall.
            if u64::from(state.rising_steps) * 5 < u64::from(steps) * 4 {
                return false;
            }
            let growth = state.last_mem.saturating_sub(state.first_mem);
            let needed = MIN_INCREASE.max(state.first_mem / 20);
            if growth < needed {
                return false;
            }
            // The current value is still near the peak rather than recovered.
            state.last_mem.saturating_mul(10) >= state.max_mem.saturating_mul(9)
        })
        .map(|state| HistoryMemoryTrend {
            name: state.name,
            pid: state.pid,
            create_time: state.create_time,
            first: state.first,
            last: state.last,
            samples: state.samples,
            increase: state.last_mem.saturating_sub(state.first_mem),
        })
        .collect();
    processes.sort_by(|a, b| {
        b.increase
            .cmp(&a.increase)
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
            .then_with(|| a.pid.cmp(&b.pid))
    });
    HistoryMemoryTrends {
        recorded,
        processes,
    }
}

pub fn process_history(
    dir: &Path,
    pid: u32,
    create_time: Option<i64>,
    name: Option<&str>,
    from: i64,
    to: i64,
    points: usize,
) -> HistoryProcessTrend {
    if to <= from || points == 0 {
        return HistoryProcessTrend {
            recorded: false,
            ts: Vec::new(),
            processes: Vec::new(),
        };
    }
    let mut ts_sum = vec![0f64; points];
    let mut frame_count = vec![0u32; points];
    let mut instances: HashMap<(String, u32, Option<i64>), TrendInstance> = HashMap::new();
    let span = (to - from) as f64;
    scan_range(dir, from, to, |point, raw, names, format| {
        let index = (((point.ts - from) as f64 / span) * points as f64) as usize;
        let index = index.min(points - 1);
        frame_count[index] += 1;
        ts_sum[index] += point.ts as f64;
        if raw.is_empty() {
            return;
        }
        for entry in entries(raw, names, format) {
            if entry.pid != pid {
                continue;
            }
            if create_time.is_some_and(|wanted| entry.create_time != Some(wanted)) {
                continue;
            }
            if name.is_some_and(|wanted| entry.name != wanted) {
                continue;
            }
            let HistoryProcess {
                name,
                pid,
                create_time,
                cpu,
                mem,
                io,
                gpu,
                net,
            } = entry;
            let instance = match instances.entry((name, pid, create_time)) {
                Entry::Occupied(slot) => slot.into_mut(),
                Entry::Vacant(slot) => {
                    let (name, _, create_time) = slot.key();
                    let name = name.clone();
                    let create_time = *create_time;
                    slot.insert(TrendInstance {
                        name,
                        create_time,
                        first: point.ts,
                        last: point.ts,
                        frames: 0,
                        buckets: (0..points).map(|_| None).collect(),
                    })
                }
            };
            instance.first = instance.first.min(point.ts);
            instance.last = instance.last.max(point.ts);
            instance.frames += 1;
            let bucket = instance.buckets[index].get_or_insert_with(TrendBucket::default);
            bucket.frames += 1;
            bucket.cpu_sum += f64::from(cpu);
            bucket.mem_max = bucket.mem_max.max(mem);
            bucket.io_sum += io as f64;
            bucket.gpu_sum += f64::from(gpu);
            if let Some(rate) = net {
                bucket.net_sum = bucket.net_sum.saturating_add(rate);
                bucket.net_samples += 1;
            }
        }
    });
    let present: Vec<usize> = (0..points)
        .filter(|&index| frame_count[index] > 0)
        .collect();
    let ts: Vec<i64> = present
        .iter()
        .map(|&index| (ts_sum[index] / frame_count[index] as f64) as i64)
        .collect();
    let recorded = !present.is_empty();
    let mut processes: Vec<ProcessHistorySeries> = instances
        .into_values()
        .map(|instance| {
            let len = present.len();
            let mut cpu = Vec::with_capacity(len);
            let mut mem = Vec::with_capacity(len);
            let mut io = Vec::with_capacity(len);
            let mut net = Vec::with_capacity(len);
            let mut gpu = Vec::with_capacity(len);
            for &index in &present {
                match &instance.buckets[index] {
                    Some(bucket) => {
                        let n = bucket.frames as f64;
                        cpu.push(Some((bucket.cpu_sum / n) as f32));
                        mem.push(Some(bucket.mem_max));
                        io.push(Some((bucket.io_sum / n) as u64));
                        net.push((bucket.net_samples > 0).then(|| {
                            (bucket.net_sum as f64 / f64::from(bucket.net_samples)) as u64
                        }));
                        gpu.push(Some((bucket.gpu_sum / n) as f32));
                    }
                    None => {
                        cpu.push(None);
                        mem.push(None);
                        io.push(None);
                        net.push(None);
                        gpu.push(None);
                    }
                }
            }
            ProcessHistorySeries {
                name: instance.name,
                pid,
                create_time: instance.create_time,
                first: instance.first,
                last: instance.last,
                frames: instance.frames,
                cpu,
                mem,
                io,
                net,
                gpu,
            }
        })
        .collect();
    processes.sort_by(|a, b| {
        b.last
            .cmp(&a.last)
            .then_with(|| b.create_time.cmp(&a.create_time))
            .then_with(|| a.name.cmp(&b.name))
            .then_with(|| a.pid.cmp(&b.pid))
    });
    HistoryProcessTrend {
        recorded,
        ts,
        processes,
    }
}

const EVENT_CPU_PERCENT: f64 = 80.0;
const EVENT_MEMORY_PERCENT: f64 = 90.0;
const EVENT_GPU_PERCENT: f64 = 80.0;
const EVENT_DISK_BPS: u64 = 50 * 1024 * 1024;
const EVENT_NET_BPS: u64 = 10 * 1024 * 1024;

struct OpenEpisode {
    resource: HistoryResource,
    from: i64,
    last: i64,
    peak: f64,
    peak_at: i64,
    top_process: Option<HistoryEventProcess>,
}

impl OpenEpisode {
    fn finish(self) -> HistoryEvent {
        HistoryEvent::HighUsage {
            resource: self.resource,
            from: self.from,
            to: self.last.saturating_add(FRAME_MS),
            peak: self.peak,
            peak_at: self.peak_at,
            top_process: self.top_process,
        }
    }
}

const RESOURCES: [HistoryResource; 5] = [
    HistoryResource::Cpu,
    HistoryResource::Memory,
    HistoryResource::Gpu,
    HistoryResource::Disk,
    HistoryResource::Network,
];

fn resource_reading(resource: HistoryResource, point: &HistoryPoint) -> Option<(f64, bool)> {
    match resource {
        HistoryResource::Cpu => {
            let value = f64::from(point.cpu_peak);
            Some((value, value >= EVENT_CPU_PERCENT))
        }
        HistoryResource::Memory => {
            if point.mem_total == 0 {
                return None;
            }
            let value = point.mem_used as f64 / point.mem_total as f64 * 100.0;
            Some((value, value >= EVENT_MEMORY_PERCENT))
        }
        HistoryResource::Gpu => {
            let value = f64::from(point.gpu);
            Some((value, value >= EVENT_GPU_PERCENT))
        }
        HistoryResource::Disk => {
            let value = point.disk as f64;
            Some((value, point.disk >= EVENT_DISK_BPS))
        }
        HistoryResource::Network => {
            let value = point.net as f64;
            Some((value, point.net >= EVENT_NET_BPS))
        }
    }
}

fn top_process(
    resource: HistoryResource,
    point: &HistoryPoint,
    raw: &[u8],
    names: &[String],
    format: Format,
) -> Option<HistoryEventProcess> {
    if raw.is_empty() {
        return None;
    }
    let mut best: Option<HistoryEventProcess> = None;
    for entry in entries(raw, names, format) {
        let value = match resource {
            HistoryResource::Cpu => f64::from(entry.cpu),
            HistoryResource::Memory => {
                if point.mem_total == 0 {
                    continue;
                }
                entry.mem as f64 / point.mem_total as f64 * 100.0
            }
            HistoryResource::Gpu => f64::from(entry.gpu),
            HistoryResource::Disk => entry.io as f64,
            HistoryResource::Network => match entry.net {
                Some(rate) => rate as f64,
                None => continue,
            },
        };
        if value <= 0.0 {
            continue;
        }
        if best.as_ref().is_none_or(|current| value > current.value) {
            best = Some(HistoryEventProcess {
                name: entry.name,
                pid: entry.pid,
                create_time: entry.create_time,
                value,
            });
        }
    }
    best
}

/// Number of frame slots (multiples of `FRAME_MS`) in `[from, to)`.
fn frame_slots(from: i64, to: i64) -> u64 {
    if to <= from {
        return 0;
    }
    let ceil_div = |value: i128| -> i128 {
        (value + i128::from(FRAME_MS) - 1).div_euclid(i128::from(FRAME_MS))
    };
    let count = ceil_div(i128::from(to)) - ceil_div(i128::from(from));
    count.clamp(0, i128::from(u64::MAX)) as u64
}

fn event_span(event: &HistoryEvent) -> (i64, i64) {
    match event {
        HistoryEvent::HighUsage {
            from, to, peak_at, ..
        } => (*from, (*to).max(*peak_at)),
        HistoryEvent::Gap { from, to, .. } => (*from, *to),
    }
}

/// High-usage intervals and gaps in `[from, to]`, newest first, at most
/// `limit` entries. CPU is read from the frame's CPU peak (80% or more),
/// memory from the share of total in use (90% or more), GPU from the busiest
/// engine (80% or more), disk at 50 MiB/s or more and network at 10 MiB/s or
/// more. Each interval carries its peak and the busiest recorded process at the
/// peak frame. Gaps report missing frame slots relative to `sample_interval_ms`
/// (`FRAME_MS`) and never claim that GoodGood was not running.
pub fn events(dir: &Path, from: i64, to: i64, limit: usize) -> HistoryEvents {
    let mut found: Vec<HistoryEvent> = Vec::new();
    let mut open: Vec<Option<OpenEpisode>> = RESOURCES.iter().map(|_| None).collect();
    let mut frame_ts: Vec<i64> = Vec::new();
    let mut last_frame: Option<i64> = None;
    if to >= from {
        scan_range(dir, from, to, |point, raw, names, format| {
            if last_frame.is_some_and(|last| point.ts - last > FRAME_MS) {
                for slot in &mut open {
                    if let Some(episode) = slot.take() {
                        found.push(episode.finish());
                    }
                }
            }
            frame_ts.push(point.ts);
            last_frame = Some(point.ts);
            for (index, &resource) in RESOURCES.iter().enumerate() {
                let qualifies = resource_reading(resource, point)
                    .filter(|&(_, hit)| hit)
                    .map(|(value, _)| value);
                match qualifies {
                    Some(value) => match &mut open[index] {
                        Some(episode) => {
                            episode.last = point.ts;
                            if value > episode.peak {
                                episode.peak = value;
                                episode.peak_at = point.ts;
                                episode.top_process =
                                    top_process(resource, point, raw, names, format);
                            }
                        }
                        None => {
                            open[index] = Some(OpenEpisode {
                                resource,
                                from: point.ts,
                                last: point.ts,
                                peak: value,
                                peak_at: point.ts,
                                top_process: top_process(resource, point, raw, names, format),
                            });
                        }
                    },
                    None => {
                        if let Some(episode) = open[index].take() {
                            found.push(episode.finish());
                        }
                    }
                }
            }
        });
    }
    for slot in &mut open {
        if let Some(episode) = slot.take() {
            found.push(episode.finish());
        }
    }
    if to >= from {
        if frame_ts.is_empty() {
            let missing = frame_slots(from, to.saturating_add(1));
            if missing > 0 {
                found.push(HistoryEvent::Gap {
                    from,
                    to,
                    reason: HistoryGapReason::NoFrames,
                    missing_frames: missing,
                });
            }
        } else {
            let first = frame_ts[0];
            let missing = frame_slots(from, first);
            if missing > 0 {
                found.push(HistoryEvent::Gap {
                    from,
                    to: first,
                    reason: HistoryGapReason::BeforeFirstFrame,
                    missing_frames: missing,
                });
            }
            for pair in frame_ts.windows(2) {
                let (previous, next) = (pair[0], pair[1]);
                let start = previous.saturating_add(FRAME_MS);
                let missing = frame_slots(start, next);
                if missing > 0 {
                    found.push(HistoryEvent::Gap {
                        from: start,
                        to: next,
                        reason: HistoryGapReason::BetweenFrames,
                        missing_frames: missing,
                    });
                }
            }
            let last = *frame_ts.last().unwrap();
            let start = last.saturating_add(FRAME_MS);
            let missing = frame_slots(start, to.saturating_add(1));
            if missing > 0 {
                found.push(HistoryEvent::Gap {
                    from: start,
                    to: to.max(start),
                    reason: HistoryGapReason::AfterLastFrame,
                    missing_frames: missing,
                });
            }
        }
    }
    found.sort_by(|a, b| {
        let (a_from, a_to) = event_span(a);
        let (b_from, b_to) = event_span(b);
        b_from.cmp(&a_from).then_with(|| b_to.cmp(&a_to))
    });
    let total = found.len();
    let truncated = total > limit;
    found.truncate(limit);
    HistoryEvents {
        sample_interval_ms: FRAME_MS,
        found: total,
        truncated,
        events: found,
    }
}

// ---- Export ------------------------------------------------------------------------

const EXPORT_SYSTEM_COLUMNS: [&str; 10] = [
    "time_utc",
    "cpu_avg_percent",
    "cpu_peak_percent",
    "gpu_percent",
    "memory_used_bytes",
    "memory_total_bytes",
    "disk_bytes_per_second",
    "network_bytes_per_second",
    "battery_percent",
    "battery_power_mw",
];
const EXPORT_PROCESS_COLUMNS: [&str; 8] = [
    "time_utc",
    "process",
    "pid",
    "cpu_percent",
    "gpu_percent",
    "private_working_set_bytes",
    "io_bytes_per_second",
    "network_bytes_per_second",
];

/// `YYYY-MM-DDTHH:MM:SSZ` in UTC for Unix milliseconds.
fn utc_iso(ms: i64) -> String {
    let seconds = ms.div_euclid(1000);
    let day = seconds.div_euclid(86_400);
    let rest = seconds.rem_euclid(86_400);
    format!(
        "{}T{:02}:{:02}:{:02}Z",
        day_name(day),
        rest / 3600,
        rest % 3600 / 60,
        rest % 60
    )
}

/// Streams one day's file bytes through the parser.
fn stream_day(
    bytes: &[u8],
    from: i64,
    to: i64,
    mut on_frame: impl FnMut(&HistoryPoint, Vec<HistoryProcess>) -> io::Result<()>,
) -> io::Result<()> {
    let mut reader = BufReader::new(bytes);
    let mut magic = [0u8; 5];
    match reader.read_exact(&mut magic) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => return Ok(()),
        Err(error) => return Err(error),
    }
    let Some(format) = Format::of(&magic) else {
        return Ok(());
    };
    let entry_size = format.entry_size();
    let mut names = Vec::new();
    let mut head = [0u8; FRAME_HEAD];
    let mut raw = Vec::new();
    let mut frames = 0usize;
    loop {
        if frames >= MAX_DAY_FRAMES {
            return Ok(());
        }
        let mut tag = [0u8; 1];
        match reader.read_exact(&mut tag) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => return Ok(()),
            Err(error) => return Err(error),
        }
        match tag[0] {
            TAG_NAME => {
                let mut header = [0u8; 3];
                match reader.read_exact(&mut header) {
                    Ok(()) => {}
                    Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => return Ok(()),
                    Err(error) => return Err(error),
                }
                let len = header[2] as usize;
                let mut bytes = vec![0u8; len];
                match reader.read_exact(&mut bytes) {
                    Ok(()) => {}
                    Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => return Ok(()),
                    Err(error) => return Err(error),
                }
                let index = u16::from_le_bytes([header[0], header[1]]) as usize;
                if index == names.len() {
                    names.push(String::from_utf8_lossy(&bytes).into_owned());
                }
            }
            TAG_FRAME => {
                match reader.read_exact(&mut head) {
                    Ok(()) => {}
                    Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => return Ok(()),
                    Err(error) => return Err(error),
                }
                let point = frame_point(&head);
                let count = head[60] as usize;
                if count > MAX_FRAME_ENTRIES {
                    return Ok(());
                }
                frames += 1;
                raw.resize(count * entry_size, 0);
                match reader.read_exact(&mut raw) {
                    Ok(()) => {}
                    Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => return Ok(()),
                    Err(error) => return Err(error),
                }
                if point.ts >= from && point.ts <= to {
                    let processes = entries(&raw, &names, format);
                    on_frame(&point, processes)?;
                }
            }
            _ => return Ok(()),
        }
    }
}

fn quote_number(value: &str) -> String {
    format!("\"{}\"", value.replace('"', "\"\""))
}

fn push_export_row(out: &mut String, cells: impl Iterator<Item = (bool, String)>) {
    let row = cells
        .map(|(text, value)| {
            if text {
                crate::audit::report::cell(&value)
            } else {
                quote_number(&value)
            }
        })
        .collect::<Vec<_>>();
    out.push_str(&row.join(","));
    out.push_str("\r\n");
}

fn write_export_header(out: &mut dyn Write, columns: &[&str]) -> io::Result<()> {
    out.write_all(b"\xEF\xBB\xBF")?;
    let mut row = String::new();
    push_export_row(
        &mut row,
        columns.iter().map(|column| (true, (*column).to_owned())),
    );
    out.write_all(row.as_bytes())
}

fn system_export_row(out: &mut String, point: &HistoryPoint) {
    push_export_row(
        out,
        [
            (true, utc_iso(point.ts)),
            (false, point.cpu.to_string()),
            (false, point.cpu_peak.to_string()),
            (false, point.gpu.to_string()),
            (false, point.mem_used.to_string()),
            (false, point.mem_total.to_string()),
            (false, point.disk.to_string()),
            (false, point.net.to_string()),
            (
                false,
                point
                    .battery
                    .map(|value| value.to_string())
                    .unwrap_or_default(),
            ),
            (
                false,
                point
                    .battery_rate
                    .map(|value| value.to_string())
                    .unwrap_or_default(),
            ),
        ]
        .into_iter(),
    );
}

fn process_export_row(out: &mut String, time: &str, process: &HistoryProcess) {
    push_export_row(
        out,
        [
            (true, time.to_owned()),
            (true, process.name.clone()),
            (false, process.pid.to_string()),
            (false, process.cpu.to_string()),
            (false, process.gpu.to_string()),
            (false, process.mem.to_string()),
            (false, process.io.to_string()),
            (
                false,
                process
                    .net
                    .map(|value| value.to_string())
                    .unwrap_or_default(),
            ),
        ]
        .into_iter(),
    );
}

/// Writes the system and process tables of frames in `[from, to]` as CSV,
/// one header and one UTF-8 BOM per output. Each day file is read under its
/// history read lock, then streamed outside the lock so output never blocks
/// recording.
pub fn export_csv(
    dir: &Path,
    from: i64,
    to: i64,
    systems: &mut dyn Write,
    processes: &mut dyn Write,
) -> io::Result<()> {
    write_export_header(systems, &EXPORT_SYSTEM_COLUMNS)?;
    write_export_header(processes, &EXPORT_PROCESS_COLUMNS)?;
    if to < from {
        return Ok(());
    }
    let mut system_row = String::new();
    let mut process_row = String::new();
    for day in days(dir) {
        if (day + 1) * DAY_MS <= from || day * DAY_MS > to {
            continue;
        }
        let path = day_path(dir, day);
        if is_pending_delete(&path) {
            continue;
        }
        let bytes = match read_locked(&path, || read_day_file(&path)) {
            Ok(Some(bytes)) => bytes,
            Ok(None) => continue,
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            Err(error) => return Err(error),
        };
        if Format::of(&bytes).is_none() {
            continue;
        }
        stream_day(&bytes, from, to, |point, entries| {
            system_export_row(&mut system_row, point);
            systems.write_all(system_row.as_bytes())?;
            system_row.clear();
            let time = utc_iso(point.ts);
            for process in &entries {
                process_export_row(&mut process_row, &time, process);
                processes.write_all(process_row.as_bytes())?;
                process_row.clear();
            }
            Ok(())
        })?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hardware::Hardware;
    use crate::process::ProcessRow;
    use crate::system::SystemStats;

    fn temp_dir(tag: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("goodgood-history-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        dir
    }

    fn proc(pid: u32, name: &str, cpu: f32, mem: u64) -> ProcessRow {
        ProcessRow {
            listed_by_roster: false,
            counters_pending: false,
            sequence_number: None,
            instance_key: None,
            stale: false,
            sample_reused: false,
            counters: Default::default(),
            pid,
            ppid: 0,
            create_time: 1,
            name: name.into(),
            path: None,
            description: None,
            company: None,
            version: None,
            signature: None,
            listening_ports: None,
            image_on_disk: None,
            image_in_temp: false,
            facts: Default::default(),
            icon: None,
            web_view: None,
            windows_process: false,
            cpu,
            cpu_time: 0,
            private_ws: mem,
            working_set: mem,
            commit: mem,
            io_read: 0,
            io_write: 0,
            io_other: 0,
            disk_read: None,
            disk_write: None,
            gpu: 0.0,
            gpu_engine: None,
            gpu_engines: Vec::new(),
            gpu_dedicated: Some(0),
            gpu_shared: Some(0),
            net_sent: None,
            net_received: None,
            threads: 1,
            handles: 1,
            session_id: 1,
            base_priority: 8,
            suspended: false,
            frozen: false,
            efficiency: false,
            io_priority: None,
            memory_priority: None,
            app_window: false,
        }
    }

    fn snapshot(ts: i64, cpu: f32, procs: Vec<ProcessRow>) -> Snapshot {
        Snapshot {
            seq: 0,
            timestamp: ts,
            system: SystemStats {
                cpu,
                mem_used: 8 << 30,
                mem_total: 16 << 30,
                ..Default::default()
            },
            hardware: Hardware::default(),
            processes: procs,
            sessions: Vec::new(),
            process_network: false,
            local_network: Default::default(),
        }
    }

    fn battery(percent: f32, rate: Option<i32>) -> crate::hardware::BatteryStats {
        crate::hardware::BatteryStats {
            info: std::sync::Arc::new(crate::hardware::BatteryInfo {
                id: "0".to_string(),
                name: String::new(),
                manufacturer: String::new(),
                serial: String::new(),
                chemistry: String::new(),
                designed_capacity: None,
                full_capacity: None,
                cycle_count: None,
                manufactured: None,
            }),
            percent,
            capacity: None,
            rate,
            voltage: None,
            state: if rate.is_some_and(|r| r < 0) {
                "discharging"
            } else {
                "charging"
            },
            plugged_in: false,
            critical: false,
            remaining: None,
            temperature: None,
        }
    }

    #[test]
    fn bucket_addresses_a_real_frame_and_the_earliest_cpu_peak() {
        let dir = temp_dir("peak-frame");
        let base = 20_738 * DAY_MS - FRAME_MS;
        let mut rec = HistoryRecorder::new(dir.clone());
        for (offset, cpu, name) in [
            (0, 98., "burst.exe"),
            (5000, 2., "quiet.exe"),
            (10000, 2., "quiet.exe"),
            (15000, 0., "end.exe"),
        ] {
            rec.record(&snapshot(
                base + offset,
                cpu,
                vec![proc(42, name, cpu, 1024)],
            ));
        }
        let bucket = series(&dir, base, base + 10000, 1).remove(0);
        assert_eq!((bucket.cpu, bucket.cpu_peak), (34., 98.));
        assert_eq!(bucket.ts, base + 5000);
        assert_eq!(bucket.cpu_peak_ts, base);
        assert_eq!(bucket.frame_ts, base);
        assert_eq!(
            moment(&dir, bucket.cpu_peak_ts).unwrap().processes[0].name,
            "burst.exe"
        );
        // Equal peaks keep the earliest actual frame, including across UTC midnight.
        rec.clear().unwrap();
        for offset in [0, 5000, 10000] {
            rec.record(&snapshot(base + offset, 98., Vec::new()));
        }
        assert_eq!(series(&dir, base, base + 10000, 1)[0].cpu_peak_ts, base);
        // An average timestamp can lie in a long gap. Its representative cannot.
        rec.clear().unwrap();
        for offset in [0, 600000, 605000] {
            rec.record(&snapshot(
                base + offset,
                1.,
                vec![proc(42, "sample.exe", 1., 1024)],
            ));
        }
        let bucket = series(&dir, base, base + 7 * DAY_MS, 500).remove(0);
        assert!(moment(&dir, bucket.ts).is_none());
        assert!(moment(&dir, bucket.frame_ts).is_some());
        assert!(moment(&dir, bucket.cpu_peak_ts).is_some());
        drop(rec);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn keeps_legacy_frames_and_appends_without_inventing_identity() {
        let dir = temp_dir("legacy-identity");
        let base = 20_737 * DAY_MS;
        fs::create_dir_all(&dir).unwrap();
        let mut bytes = LEGACY_MAGIC.to_vec();
        bytes.extend_from_slice(&[TAG_NAME, 0, 0, 10]);
        bytes.extend_from_slice(b"worker.exe");
        bytes.push(TAG_FRAME);
        let mut head = vec![0u8; FRAME_HEAD];
        head[..8].copy_from_slice(&base.to_le_bytes());
        head[60] = 1;
        bytes.extend_from_slice(&head);
        let mut entry = vec![0u8; ENTRY];
        entry[2..6].copy_from_slice(&42u32.to_le_bytes());
        bytes.extend_from_slice(&entry);
        let path = day_path(&dir, 20_737);
        fs::write(&path, &bytes).unwrap();
        let old = moment(&dir, base).unwrap();
        assert_eq!(old.processes[0].create_time, None);
        let mut rec = HistoryRecorder::new(dir.clone());
        rec.record(&snapshot(
            base + FRAME_MS,
            1.,
            vec![proc(42, "worker.exe", 1., 1024)],
        ));
        rec.record(&snapshot(base + 2 * FRAME_MS, 1., Vec::new()));
        drop(rec);
        assert!(fs::read(&path).unwrap().starts_with(&bytes));
        assert_eq!(
            moment(&dir, base + FRAME_MS).unwrap().processes[0].create_time,
            None
        );
        assert_eq!(series(&dir, base, base + 2 * FRAME_MS, 10).len(), 2);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn keeps_v3_frames_and_appends_in_v3_format() {
        let dir = temp_dir("v3-identity");
        let base = 20_737 * DAY_MS;
        fs::create_dir_all(&dir).unwrap();
        let mut bytes = V3_MAGIC.to_vec();
        bytes.extend_from_slice(&[TAG_NAME, 0, 0, 10]);
        bytes.extend_from_slice(b"worker.exe");
        bytes.push(TAG_FRAME);
        let mut head = vec![0u8; FRAME_HEAD];
        head[..8].copy_from_slice(&base.to_le_bytes());
        head[52..56].copy_from_slice(&(-1.0f32).to_le_bytes());
        head[56..60].copy_from_slice(&f32::NAN.to_le_bytes());
        head[60] = 1;
        bytes.extend_from_slice(&head);
        let mut entry = vec![0u8; ENTRY_V3];
        entry[2..6].copy_from_slice(&42u32.to_le_bytes());
        entry[22..26].copy_from_slice(&777u32.to_le_bytes());
        entry[ENTRY..ENTRY_V3].copy_from_slice(&5i64.to_le_bytes());
        bytes.extend_from_slice(&entry);
        let path = day_path(&dir, 20_737);
        fs::write(&path, &bytes).unwrap();
        let old = moment(&dir, base).unwrap();
        assert_eq!(old.processes[0].create_time, Some(5));
        assert_eq!(old.processes[0].net, Some(777));
        let mut rec = HistoryRecorder::new(dir.clone());
        let mut fresh = proc(42, "worker.exe", 1., 1024);
        fresh.net_sent = Some(0);
        fresh.net_received = Some(0);
        for i in 0..6 {
            rec.record(&snapshot(
                base + FRAME_MS + i as i64 * 1000,
                1.,
                vec![fresh.clone()],
            ));
        }
        drop(rec);
        assert!(fs::read(&path).unwrap().starts_with(&bytes));
        assert!(fs::read(&path).unwrap().starts_with(V3_MAGIC));
        let appended = moment(&dir, base + FRAME_MS).unwrap();
        assert_eq!(appended.processes[0].create_time, Some(1));
        // An all-zero v3 frame has no measurement flag, so it reads as unmeasured.
        assert_eq!(appended.processes[0].net, None);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn legacy_history_reads_all_zero_network_as_unmeasured() {
        for (tag, format) in [("v2", Format::V2), ("v3", Format::V3)] {
            let dir = temp_dir(&format!("legacy-net-{tag}"));
            let base = 20_737 * DAY_MS;
            fs::create_dir_all(&dir).unwrap();
            fs::write(day_path(&dir, 20_737), format.magic()).unwrap();
            let mut unmeasured = proc(1, "unmeasured.exe", 30., 1024);
            unmeasured.net_sent = None;
            unmeasured.net_received = None;
            let mut rec = HistoryRecorder::new(dir.clone());
            for i in 0..6 {
                rec.record(&snapshot(base + i * 1000, 5., vec![unmeasured.clone()]));
            }
            drop(rec);
            let frame = moment(&dir, base).unwrap();
            assert_eq!(frame.processes.len(), 1, "{tag}");
            assert_eq!(frame.processes[0].net, None, "{tag}");

            // Any nonzero process keeps the zeros in that frame measured.
            let mut zero = proc(1, "zero.exe", 30., 1024);
            zero.net_sent = Some(0);
            zero.net_received = Some(0);
            let mut busy = proc(2, "busy.exe", 40., 1024);
            busy.net_sent = Some(100);
            busy.net_received = Some(200);
            let next = base + FRAME_MS;
            let mut rec = HistoryRecorder::new(dir.clone());
            for i in 0..6 {
                rec.record(&snapshot(
                    next + i * 1000,
                    5.,
                    vec![zero.clone(), busy.clone()],
                ));
            }
            drop(rec);
            let frame = moment(&dir, next).unwrap();
            let zero = frame.processes.iter().find(|p| p.pid == 1).unwrap();
            let busy = frame.processes.iter().find(|p| p.pid == 2).unwrap();
            assert_eq!(zero.net, Some(0), "{tag}");
            assert_eq!(busy.net, Some(300), "{tag}");
            let _ = fs::remove_dir_all(&dir);
        }
    }

    #[test]
    fn missing_process_network_stays_absent_in_v4_history() {
        let dir = temp_dir("net-missing");
        let base = 20_737 * DAY_MS;
        let mut rec = HistoryRecorder::new(dir.clone());
        let mut measured = proc(1, "measured.exe", 30., 1024);
        measured.net_sent = Some(0);
        measured.net_received = Some(0);
        let mut missing = proc(2, "missing.exe", 40., 1024);
        missing.net_sent = None;
        missing.net_received = None;
        for i in 0..6 {
            rec.record(&snapshot(
                base + i * 1000,
                5.,
                vec![measured.clone(), missing.clone()],
            ));
        }
        drop(rec);
        assert!(fs::read(day_path(&dir, 20_737)).unwrap().starts_with(MAGIC));
        let frame = moment(&dir, base).unwrap();
        let measured = frame.processes.iter().find(|p| p.pid == 1).unwrap();
        let missing = frame.processes.iter().find(|p| p.pid == 2).unwrap();
        assert_eq!(measured.net, Some(0));
        assert_eq!(missing.net, None);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn persists_separate_instances_and_resolved_creation_time() {
        let dir = temp_dir("instances");
        let base = 20_737 * DAY_MS;
        let mut rec = HistoryRecorder::new(dir.clone());
        let mut first = proc(42, "worker.exe", 20., 1024);
        first.create_time = base - 1000;
        let mut second = first.clone();
        second.create_time = base + 1000;
        rec.record(&snapshot(base, 20., vec![first]));
        rec.record(&snapshot(base + 1000, 20., vec![second]));
        rec.record(&snapshot(base + FRAME_MS, 1., Vec::new()));
        drop(rec);
        let frame = moment(&dir, base).unwrap();
        let mut created = frame
            .processes
            .iter()
            .map(|p| p.create_time)
            .collect::<Vec<_>>();
        created.sort();
        assert_eq!(created, vec![Some(base - 1000), Some(base + 1000)]);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn exports_utc_csv_with_units_missing_blanks_and_formula_guards() {
        let dir = temp_dir("export-csv");
        let base = 20_737 * DAY_MS + 3_600_000; // 2026-10-11 01:00 UTC
        let mut rec = HistoryRecorder::new(dir.clone());
        let mut measured = proc(7, "=evil.exe", 30., 1024);
        measured.net_sent = Some(0);
        measured.net_received = Some(0);
        let mut missing = proc(8, "-dash.exe", 40., 2048);
        missing.net_sent = None;
        missing.net_received = None;
        for i in 0..6 {
            let mut s = snapshot(base + i * 1000, 5., vec![measured.clone(), missing.clone()]);
            s.hardware.batteries.push(battery(40., Some(-10_000)));
            rec.record(&s);
        }
        drop(rec);
        let (mut systems, mut processes) = (Vec::new(), Vec::new());
        export_csv(&dir, base, base, &mut systems, &mut processes).unwrap();
        let systems = String::from_utf8(systems).unwrap();
        let processes = String::from_utf8(processes).unwrap();
        assert!(systems.starts_with('\u{feff}'));
        assert!(processes.starts_with('\u{feff}'));
        let system_lines: Vec<_> = systems.split("\r\n").collect();
        assert_eq!(
            system_lines[0],
            "\u{feff}\"time_utc\",\"cpu_avg_percent\",\"cpu_peak_percent\",\"gpu_percent\",\"memory_used_bytes\",\"memory_total_bytes\",\"disk_bytes_per_second\",\"network_bytes_per_second\",\"battery_percent\",\"battery_power_mw\""
        );
        assert_eq!(system_lines.len(), 3);
        assert!(system_lines[1].starts_with("\"2026-10-11T01:00:00Z\","));
        assert!(system_lines[1].ends_with(",\"40\",\"-10000\""));
        let process_lines: Vec<_> = processes.split("\r\n").collect();
        assert_eq!(
            process_lines[0],
            "\u{feff}\"time_utc\",\"process\",\"pid\",\"cpu_percent\",\"gpu_percent\",\"private_working_set_bytes\",\"io_bytes_per_second\",\"network_bytes_per_second\""
        );
        let measured_line = process_lines
            .iter()
            .find(|line| line.contains("evil.exe"))
            .unwrap();
        assert!(measured_line.starts_with("\"2026-10-11T01:00:00Z\",\"'=evil.exe\",\"7\","));
        assert!(measured_line.ends_with(",\"0\""));
        let missing_line = process_lines
            .iter()
            .find(|line| line.contains("dash.exe"))
            .unwrap();
        assert!(missing_line.contains("\"'-dash.exe\""));
        assert!(missing_line.ends_with(",\"\""));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn export_filters_the_range_and_ignores_a_torn_tail() {
        let dir = temp_dir("export-range-torn");
        let base = 20_737 * DAY_MS;
        let mut rec = HistoryRecorder::new(dir.clone());
        for i in 0..12 {
            rec.record(&snapshot(
                base + i * 1000,
                5.,
                vec![proc(1, "a.exe", 10., 1024)],
            ));
        }
        drop(rec);
        let path = day_path(&dir, 20_737);
        fs::OpenOptions::new()
            .append(true)
            .open(&path)
            .unwrap()
            .write_all(&[TAG_FRAME, 1, 2, 3])
            .unwrap();
        let (mut systems, mut processes) = (Vec::new(), Vec::new());
        export_csv(&dir, base, base + 4_999, &mut systems, &mut processes).unwrap();
        let systems = String::from_utf8(systems).unwrap();
        let processes = String::from_utf8(processes).unwrap();
        assert_eq!(systems.matches("\r\n").count(), 2);
        assert_eq!(processes.matches("\r\n").count(), 2);
        assert!(systems.contains("\"2026-10-11T00:00:00Z\""));
        assert!(!systems.contains("\"2026-10-11T00:00:05Z\""));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn export_streams_under_the_read_lock_without_blocking_recording() {
        use std::sync::mpsc;
        struct Blocking {
            writes: usize,
            entered: mpsc::Sender<()>,
            release: mpsc::Receiver<()>,
            inner: Vec<u8>,
        }
        impl Write for Blocking {
            fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
                if self.writes == 2 {
                    let _ = self.entered.send(());
                    let _ = self.release.recv();
                }
                self.writes += 1;
                self.inner.extend_from_slice(buf);
                Ok(buf.len())
            }
            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }
        let dir = temp_dir("export-lock");
        let base = 20_737 * DAY_MS;
        let mut rec = HistoryRecorder::new(dir.clone());
        for i in 0..6 {
            rec.record(&snapshot(
                base + i * 1000,
                5.,
                vec![proc(1, "a.exe", 10., 1024)],
            ));
        }
        let (entered, entered_rx) = mpsc::channel();
        let (release, release_rx) = mpsc::channel();
        let export_dir = dir.clone();
        let exporter = std::thread::spawn(move || {
            let mut systems = Blocking {
                writes: 0,
                entered,
                release: release_rx,
                inner: Vec::new(),
            };
            let mut processes = Vec::new();
            export_csv(
                &export_dir,
                base,
                base + 10_000,
                &mut systems,
                &mut processes,
            )
            .unwrap();
            systems.inner
        });
        entered_rx.recv_timeout(Duration::from_secs(2)).unwrap();
        let before = Instant::now();
        for i in 6..12 {
            rec.record(&snapshot(
                base + i * 1000,
                6.,
                vec![proc(2, "b.exe", 12., 1024)],
            ));
        }
        assert!(
            before.elapsed() < Duration::from_secs(1),
            "recording waited for an export output"
        );
        release.send(()).unwrap();
        let systems = exporter.join().unwrap();
        assert!(
            String::from_utf8(systems)
                .unwrap()
                .contains("2026-10-11T00:00:00Z")
        );
        drop(rec);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn recording_waits_for_readers_so_frames_are_never_seen_partial() {
        use std::sync::mpsc;
        let dir = temp_dir("write-lock");
        let base = 20_737 * DAY_MS;
        let mut rec = HistoryRecorder::new(dir.clone());
        for i in 0..6 {
            rec.record(&snapshot(
                base + i * 1000,
                5.,
                vec![proc(1, "a.exe", 10., 1024)],
            ));
        }
        let path = day_path(&dir, 20_737);
        let lock = file_lock(&path);
        let guard = lock.read().unwrap();
        let (started_tx, started_rx) = mpsc::channel();
        let (done_tx, done_rx) = mpsc::channel();
        let writer = std::thread::spawn(move || {
            started_tx.send(()).unwrap();
            for i in 6..12 {
                rec.record(&snapshot(
                    base + i * 1000,
                    6.,
                    vec![proc(2, "b.exe", 12., 1024)],
                ));
            }
            drop(rec);
            done_tx.send(()).unwrap();
        });
        started_rx.recv().unwrap();
        assert!(
            done_rx.recv_timeout(Duration::from_millis(400)).is_err(),
            "recording wrote under a shared read lock"
        );
        drop(guard);
        drop(lock);
        writer.join().unwrap();
        done_rx.recv_timeout(Duration::from_secs(2)).unwrap();
        let frame = moment(&dir, base + 5_000).unwrap();
        assert_eq!(frame.processes[0].name, "b.exe");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn records_battery_level_and_rate() {
        let dir = temp_dir("battery");
        let base = 20_737 * DAY_MS + 3_600_000;
        let mut rec = HistoryRecorder::new(dir.clone());
        // Frame A: 40% drawing 10 W; frame B: 50% charging 5 W.
        for i in 0..10 {
            let mut s = snapshot(base + i * 1000, 5.0, Vec::new());
            let (pct, rate) = if i < 5 {
                (40.0, Some(-10_000))
            } else {
                (50.0, Some(5_000))
            };
            s.hardware.batteries.push(battery(pct, rate));
            rec.record(&s);
        }
        // A machine without a battery writes frames without battery data.
        // (The sample at +15 s only closes frame C; frames need a successor.)
        for i in 10..16 {
            rec.record(&snapshot(base + i * 1000, 5.0, Vec::new()));
        }
        drop(rec);
        let m = moment(&dir, base + 1_000).unwrap();
        assert_eq!(m.system.battery, Some(40.0));
        assert_eq!(m.system.battery_rate, Some(-10_000.0));
        let m = moment(&dir, base + 6_000).unwrap();
        assert_eq!(m.system.battery, Some(50.0));
        assert_eq!(m.system.battery_rate, Some(5_000.0));
        // The battery-less frames keep both absent.
        let m = moment(&dir, base + 12_000).unwrap();
        assert_eq!(m.system.battery, None);
        assert_eq!(m.system.battery_rate, None);
        // Buckets carry the average of the frames that had a battery.
        let points = series(&dir, base, base + 15_000, 3);
        assert_eq!(points[0].battery, Some(40.0));
        assert_eq!(points[1].battery, Some(50.0));
        assert_eq!(points[2].battery, None);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn averages_multiple_batteries() {
        let dir = temp_dir("batteries");
        let base = 20_737 * DAY_MS;
        let mut rec = HistoryRecorder::new(dir.clone());
        // Six one-second samples: the first frame is complete and written.
        for i in 0..6 {
            let mut s = snapshot(base + i * 1000, 5.0, Vec::new());
            // Two batteries: 20% drawing 8 W, 80% with an unknown rate.
            s.hardware.batteries.push(battery(20.0, Some(-8_000)));
            s.hardware.batteries.push(battery(80.0, None));
            rec.record(&s);
        }
        drop(rec);
        let m = moment(&dir, base).unwrap();
        assert_eq!(m.system.battery, Some(50.0));
        assert_eq!(m.system.battery_rate, Some(-8_000.0));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn day_names_round_trip() {
        for day in [0, 19_000, 20_737, -1, 11_016] {
            assert_eq!(day_number(&day_name(day)), Some(day));
        }
        assert_eq!(day_name(20_737), "2026-10-11");
    }

    #[test]
    fn one_pending_process_does_not_inflate_other_process_history() {
        let dir = temp_dir("mixed-pending");
        let base = 20_737 * DAY_MS;
        let mut rec = HistoryRecorder::new(dir.clone());
        for i in 0..6 {
            let ready = proc(1, "ready.exe", 20., 1024);
            let mut new = proc(2, "new.exe", 40., 1024);
            new.instance_key = Some("2:seq:50".into());
            new.create_time = if i < 4 { -1 } else { 123 };
            new.counters_pending = i < 4;
            rec.record(&snapshot(base + i * 1000, 10., vec![ready, new]));
        }
        drop(rec);
        let data = moment(&dir, base + 1000).unwrap();
        assert_eq!(data.processes.iter().find(|p| p.pid == 1).unwrap().cpu, 20.);
        assert_eq!(data.processes.iter().find(|p| p.pid == 2).unwrap().cpu, 40.);
        assert_eq!(
            data.processes
                .iter()
                .find(|p| p.pid == 2)
                .unwrap()
                .create_time,
            Some(123)
        );
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn reused_readings_do_not_repeat_or_dilute_history() {
        let dir = temp_dir("reused-processes");
        let base = 20_737 * DAY_MS;
        let mut rec = HistoryRecorder::new(dir.clone());
        for i in 0..6 {
            let mut process = proc(42, "busy.exe", if i == 0 { 30. } else { 90. }, 1 << 30);
            process.sample_reused = i > 0;
            rec.record(&snapshot(base + i * 1000, 10. + i as f32, vec![process]));
        }
        drop(rec);
        let m = moment(&dir, base + 1000).unwrap();
        assert_eq!(m.system.cpu, 12.);
        assert_eq!(m.processes.len(), 1);
        assert_eq!(m.processes[0].cpu, 30.);
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn unavailable_process_counters_do_not_repeat_or_dilute_history() {
        let dir = temp_dir("stale-processes");
        let base = 20_737 * DAY_MS;
        let mut rec = HistoryRecorder::new(dir.clone());
        for i in 0..6 {
            let mut process = proc(42, "busy.exe", if i == 0 { 30. } else { 90. }, 1 << 30);
            process.stale = i > 0;
            rec.record(&snapshot(base + i * 1000, 10. + i as f32, vec![process]));
        }
        drop(rec);
        let m = moment(&dir, base + 1000).unwrap();
        assert_eq!(m.system.cpu, 12.);
        assert_eq!(m.processes.len(), 1);
        assert_eq!(m.processes[0].cpu, 30.);
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn records_and_reads_back() {
        let dir = temp_dir("rw");
        let base = 20_737 * DAY_MS + 3_600_000; // 2026-10-11 01:00 UTC
        let mut rec = HistoryRecorder::new(dir.clone());
        for i in 0..12 {
            let ts = base + i * 1000;
            rec.record(&snapshot(
                ts,
                10.0 + i as f32,
                vec![
                    proc(42, "busy.exe", 30.0, 1 << 30),
                    proc(7, "idle.exe", 0.0, 10 << 20),
                ],
            ));
        }
        drop(rec);
        // 12 one-second samples: frames at base and base+5s are complete.
        let (first, last) = range(&dir).unwrap();
        assert_eq!((first, last), (base, base + 5_000));
        let m = moment(&dir, base + 1_000).unwrap();
        assert_eq!(m.system.ts, base);
        assert!((m.system.cpu - 12.0).abs() < 0.01); // average of 10..=14
        assert_eq!(m.system.cpu_peak, 14.0);
        let busy = m.processes.iter().find(|p| p.name == "busy.exe").unwrap();
        assert_eq!((busy.pid, busy.cpu, busy.mem), (42, 30.0, 1 << 30));
        let points = series(&dir, base, base + 10_000, 100);
        assert_eq!(points.len(), 2);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn cuts_a_torn_record_and_keeps_appending() {
        let dir = temp_dir("torn");
        let base = 20_737 * DAY_MS;
        let mut rec = HistoryRecorder::new(dir.clone());
        for i in 0..11 {
            rec.record(&snapshot(
                base + i * 1000,
                5.0,
                vec![proc(1, "a.exe", 1.0, 1 << 20)],
            ));
        }
        drop(rec);
        let path = day_path(&dir, 20_737);
        let len = fs::metadata(&path).unwrap().len();
        // A crash mid-write leaves half a frame behind.
        fs::OpenOptions::new()
            .append(true)
            .open(&path)
            .unwrap()
            .write_all(&[TAG_FRAME, 1, 2, 3])
            .unwrap();
        let mut rec = HistoryRecorder::new(dir.clone());
        for i in 20..26 {
            rec.record(&snapshot(
                base + i * 1000,
                6.0,
                vec![proc(1, "a.exe", 1.0, 1 << 20)],
            ));
        }
        drop(rec);
        assert!(fs::metadata(&path).unwrap().len() > len);
        let points = series(&dir, base, base + 60_000, 60);
        assert_eq!(
            points.iter().map(|p| p.ts).collect::<Vec<_>>(),
            vec![base, base + 5_000, base + 20_000]
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn parsing_rejects_oversized_entries_and_caps_frames() {
        let mut over_entries = MAGIC.to_vec();
        over_entries.push(TAG_FRAME);
        let mut head = [0u8; FRAME_HEAD];
        head[60] = (MAX_FRAME_ENTRIES + 1) as u8;
        over_entries.extend_from_slice(&head);
        over_entries.extend_from_slice(&vec![0u8; (MAX_FRAME_ENTRIES + 1) * ENTRY_V4]);
        let mut names = Vec::new();
        let mut seen = 0usize;
        let valid = parse(&over_entries, &mut names, |_, _, _, _| {
            seen += 1;
            true
        });
        assert_eq!(seen, 0);
        assert_eq!(valid, MAGIC.len());
        let mut exported = 0usize;
        stream_day(&over_entries, i64::MIN, i64::MAX, |_, _| {
            exported += 1;
            Ok(())
        })
        .unwrap();
        assert_eq!(exported, 0);

        let mut accepted = MAGIC.to_vec();
        accepted.push(TAG_FRAME);
        let mut head = [0u8; FRAME_HEAD];
        head[60] = MAX_FRAME_ENTRIES as u8;
        accepted.extend_from_slice(&head);
        accepted.extend_from_slice(&vec![0u8; MAX_FRAME_ENTRIES * ENTRY_V4]);
        let mut seen = 0usize;
        let valid = parse(&accepted, &mut Vec::new(), |_, _, _, _| {
            seen += 1;
            true
        });
        assert_eq!(seen, 1);
        assert_eq!(valid, accepted.len());

        let frame = {
            let mut frame = vec![TAG_FRAME];
            frame.extend_from_slice(&[0u8; FRAME_HEAD]);
            frame
        };
        let mut bytes = MAGIC.to_vec();
        for _ in 0..MAX_DAY_FRAMES + 3 {
            bytes.extend_from_slice(&frame);
        }
        let mut seen = 0usize;
        let valid = parse(&bytes, &mut Vec::new(), |_, _, _, _| {
            seen += 1;
            true
        });
        assert_eq!(seen, MAX_DAY_FRAMES);
        assert_eq!(valid, MAGIC.len() + MAX_DAY_FRAMES * frame.len());
        let mut exported = 0usize;
        stream_day(&bytes, i64::MIN, i64::MAX, |_, _| {
            exported += 1;
            Ok(())
        })
        .unwrap();
        assert_eq!(exported, MAX_DAY_FRAMES);
    }

    #[test]
    fn oversized_day_files_are_skipped_without_reading_them() {
        assert!(read_limited(&b"abc"[..], 2).unwrap().is_none());
        assert_eq!(read_limited(&b"abc"[..], 3).unwrap().unwrap(), b"abc");
        let dir = temp_dir("oversize");
        fs::create_dir_all(&dir).unwrap();
        let path = day_path(&dir, 20_737);
        let mut file = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .open(&path)
            .unwrap();
        file.write_all(MAGIC).unwrap();
        file.set_len(DAY_FILE_LIMIT as u64 + 1).unwrap();
        drop(file);
        assert!(read_day(&dir, 20_737).is_none());
        let (mut systems, mut processes) = (Vec::new(), Vec::new());
        export_csv(&dir, i64::MIN, i64::MAX, &mut systems, &mut processes).unwrap();
        assert_eq!(
            String::from_utf8(systems).unwrap().matches("\r\n").count(),
            1
        );
        assert_eq!(
            String::from_utf8(processes)
                .unwrap()
                .matches("\r\n")
                .count(),
            1
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn open_day_rejects_linked_files_and_starts_unknown_magic_fresh() {
        let dir = temp_dir("open-links");
        fs::create_dir_all(&dir).unwrap();
        let day = 20_737;
        let base = day * DAY_MS;
        let path = day_path(&dir, day);
        let victim = dir.join("victim.bin");
        fs::write(&victim, b"untouched victim").unwrap();
        fs::hard_link(&victim, &path).unwrap();
        let error = match open_day(&dir, day) {
            Err(error) => error,
            Ok(_) => panic!("a hard link was accepted as a day file"),
        };
        assert_eq!(error.kind(), io::ErrorKind::InvalidData);
        assert_eq!(fs::read(&victim).unwrap(), b"untouched victim");
        fs::remove_file(&path).unwrap();

        if std::os::windows::fs::symlink_file(&victim, &path).is_ok() {
            let error = match open_day(&dir, day) {
                Err(error) => error,
                Ok(_) => panic!("a symlink was accepted as a day file"),
            };
            assert_eq!(error.kind(), io::ErrorKind::InvalidData);
            assert_eq!(fs::read(&victim).unwrap(), b"untouched victim");
            fs::remove_file(&path).unwrap();
        }

        fs::write(&path, b"unknown magic file contents").unwrap();
        let mut rec = HistoryRecorder::new(dir.clone());
        for i in 0..11 {
            rec.record(&snapshot(
                base + i * 1000,
                5.0,
                vec![proc(1, "a.exe", 1.0, 1 << 20)],
            ));
        }
        drop(rec);
        let bytes = fs::read(&path).unwrap();
        assert!(bytes.starts_with(MAGIC));
        assert!(!bytes.windows(7).any(|window| window == b"unknown"));
        assert_eq!(
            series(&dir, base, base + 10_000, 10)
                .into_iter()
                .map(|point| point.ts)
                .collect::<Vec<_>>(),
            vec![base, base + 5_000]
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn finds_moments_across_midnight() {
        let dir = temp_dir("midnight");
        let midnight = 20_738 * DAY_MS;
        let mut rec = HistoryRecorder::new(dir.clone());
        // One sample per frame: 23:59:50, 23:59:55, 00:00:00, 00:00:05 (UTC).
        for i in -2..=2 {
            rec.record(&snapshot(
                midnight + i * 5_000,
                1.0,
                vec![proc(1, "a.exe", 1.0, 1 << 20)],
            ));
        }
        drop(rec);
        assert_eq!(days(&dir), vec![20_737, 20_738]);
        // The closest frame is in the other day's file.
        assert_eq!(moment(&dir, midnight - 2_000).unwrap().system.ts, midnight);
        assert_eq!(
            moment(&dir, midnight + 30_000).unwrap().system.ts,
            midnight + 5_000
        );
        assert_eq!(
            moment(&dir, midnight - 60_000).unwrap().system.ts,
            midnight - 10_000
        );
        assert!(moment(&dir, midnight + 70_000).is_none());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn clears_and_records_afresh() {
        let dir = temp_dir("clear");
        let base = 20_737 * DAY_MS;
        let mut rec = HistoryRecorder::new(dir.clone());
        for i in 0..11 {
            rec.record(&snapshot(
                base + i * 1000,
                5.0,
                vec![proc(1, "a.exe", 1.0, 1 << 20)],
            ));
        }
        assert!(usage(&dir).bytes > 0);
        rec.clear().unwrap();
        assert!(days(&dir).is_empty());
        assert_eq!(usage(&dir), HistoryUsage::default());
        for i in 20..31 {
            rec.record(&snapshot(
                base + i * 1000,
                6.0,
                vec![proc(2, "b.exe", 1.0, 1 << 20)],
            ));
        }
        drop(rec);
        // A new file with its own name table.
        let m = moment(&dir, base + 20_000).unwrap();
        assert_eq!(m.processes[0].name, "b.exe");
        assert_eq!(usage(&dir).first, Some(base + 20_000));
        clear(&dir).unwrap();
        assert!(days(&dir).is_empty());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn prunes_old_days() {
        let dir = temp_dir("prune");
        fs::create_dir_all(&dir).unwrap();
        for day in [20_729, 20_730, 20_736] {
            fs::write(day_path(&dir, day), MAGIC).unwrap();
        }
        prune(&dir, 20_737);
        assert_eq!(days(&dir), vec![20_736]);
        let _ = fs::remove_dir_all(&dir);
    }

    fn external_backing(path: &Path) -> bool {
        use windows::Win32::Foundation::HANDLE;
        use windows::Win32::System::IO::DeviceIoControl;
        let file = OpenOptions::new().read(true).open(path).unwrap();
        let mut probe = [0u32; 16];
        let mut returned = 0u32;
        unsafe {
            DeviceIoControl(
                HANDLE(file.as_raw_handle()),
                FSCTL_GET_EXTERNAL_BACKING,
                None,
                0,
                Some(probe.as_mut_ptr().cast()),
                size_of_val(&probe) as u32,
                Some(&mut returned),
                None,
            )
        }
        .is_ok()
    }

    /// Writes `frames` complete five-second frames into one UTC day file.
    fn record_day(dir: &Path, day: i64, frames: usize) {
        let base = day * DAY_MS + 3_600_000;
        let mut rec = HistoryRecorder::new(dir.to_path_buf());
        let busy = proc(42, "compressible.exe", 25.0, 64 << 20);
        for i in 0..=(frames * 5) {
            rec.record(&snapshot(base + i as i64 * 1000, 25.0, vec![busy.clone()]));
        }
    }

    #[test]
    fn wof_compression_keeps_day_file_readable_and_shrinks_disk_usage() {
        let dir = temp_dir("compress-readable");
        let day = 20_737;
        let base = day * DAY_MS + 3_600_000;
        record_day(&dir, day, 1200);
        let path = day_path(&dir, day);
        let raw_before = fs::read(&path).unwrap();
        let logical = raw_before.len() as u64;
        let series_before = series(&dir, base, base + 1200 * FRAME_MS, 200);
        let moment_before = moment(&dir, base + 1000).unwrap();
        assert!(!external_backing(&path));

        let status = write_locked(&path, || compress_file(&path));
        assert!(
            matches!(status, Compression::Compressed),
            "WOF compression was not available for the temp file"
        );
        assert!(external_backing(&path));
        assert_eq!(fs::read(&path).unwrap(), raw_before);
        assert_eq!(
            series(&dir, base, base + 1200 * FRAME_MS, 200),
            series_before
        );
        let moment_after = moment(&dir, base + 1000).unwrap();
        assert_eq!(moment_after.system, moment_before.system);
        assert_eq!(moment_after.processes, moment_before.processes);

        let on_disk = compressed_file_size(&path).unwrap();
        assert!(
            on_disk < logical,
            "compressed size {on_disk} did not shrink from {logical}"
        );
        assert_eq!(usage(&dir).bytes, on_disk);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn compression_rejects_linked_day_files_without_compressing_the_target() {
        let dir = temp_dir("compress-links");
        fs::create_dir_all(&dir).unwrap();
        let day = 20_737;
        let path = day_path(&dir, day);
        let victim = dir.join("victim.bin");
        fs::write(&victim, b"untouched victim").unwrap();

        fs::hard_link(&victim, &path).unwrap();
        assert!(matches!(
            compress_file(&path),
            Compression::Failed(code) if code == ERROR_INVALID_DATA.0
        ));
        assert!(!external_backing(&victim));
        assert_eq!(fs::read(&victim).unwrap(), b"untouched victim");
        fs::remove_file(&path).unwrap();

        if std::os::windows::fs::symlink_file(&victim, &path).is_ok() {
            assert!(matches!(
                compress_file(&path),
                Compression::Failed(code) if code == ERROR_INVALID_DATA.0
            ));
            assert!(!external_backing(&victim));
            assert_eq!(fs::read(&victim).unwrap(), b"untouched victim");
            fs::remove_file(&path).unwrap();
        }

        let other = dir.join("other.bin");
        fs::write(&other, b"not a day file").unwrap();
        assert!(matches!(
            compress_file(&other),
            Compression::Failed(code) if code == ERROR_INVALID_DATA.0
        ));
        assert!(!external_backing(&other));

        fs::remove_file(&other).unwrap();
        fs::remove_file(&victim).unwrap();
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn appending_to_a_compressed_day_file_keeps_old_and_new_frames_readable() {
        let dir = temp_dir("compress-append");
        let day = 20_737;
        let base = day * DAY_MS + 3_600_000;
        record_day(&dir, day, 600);
        let path = day_path(&dir, day);
        assert!(matches!(
            write_locked(&path, || compress_file(&path)),
            Compression::Compressed
        ));
        assert!(external_backing(&path));

        // The UTC date boundary or a clock change can reopen a compressed
        // past day for appending; Windows decompresses it on write and keeps
        // the existing frames intact.
        let later = day * DAY_MS + 12 * 3_600_000;
        let mut rec = HistoryRecorder::new(dir.clone());
        let busy = proc(7, "later.exe", 12.0, 16 << 20);
        for i in 0..6 {
            rec.record(&snapshot(later + i as i64 * 1000, 12.0, vec![busy.clone()]));
        }
        drop(rec);
        assert!(!external_backing(&path));
        let old = moment(&dir, base + 1000).unwrap();
        assert_eq!(old.processes[0].name, "compressible.exe");
        let new = moment(&dir, later + 1000).unwrap();
        assert_eq!(new.processes[0].name, "later.exe");
        let points = series(&dir, base, later + 10_000, 500);
        assert!(points.len() >= 2);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn compressor_skips_todays_file_and_compresses_previous_days() {
        let dir = temp_dir("compress-today");
        let today = 20_738;
        let yesterday = today - 1;
        record_day(&dir, yesterday, 1200);
        record_day(&dir, today, 1200);
        let yesterday_path = day_path(&dir, yesterday);
        let today_path = day_path(&dir, today);
        let today_before = fs::read(&today_path).unwrap();
        assert!(!external_backing(&yesterday_path));
        assert!(!external_backing(&today_path));

        let mut state = CompressorState::default();
        assert!(compress_past_days(&dir, today, &mut state, Instant::now()).is_none());
        assert!(external_backing(&yesterday_path));
        assert!(!external_backing(&today_path));
        assert_eq!(fs::read(&today_path).unwrap(), today_before);
        assert!(state.skipped.contains_key(&yesterday_path));
        assert!(compressed_file_size(&yesterday_path).unwrap() < today_before.len() as u64);
        // A second scan remembers the compressed file and leaves it alone.
        assert!(compress_past_days(&dir, today, &mut state, Instant::now()).is_none());
        assert!(external_backing(&yesterday_path));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn clear_and_prune_return_while_compression_holds_the_lock() {
        use std::sync::mpsc;
        let dir = temp_dir("clear-locked");
        fs::create_dir_all(&dir).unwrap();
        let day = 20_737;
        let path = day_path(&dir, day);
        fs::write(&path, MAGIC).unwrap();
        let (entered_tx, entered_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel();
        let held = path.clone();
        let holder = std::thread::spawn(move || {
            write_locked(&held, || {
                entered_tx.send(()).unwrap();
                release_rx.recv().unwrap();
            });
        });
        entered_rx.recv().unwrap();
        let started = Instant::now();
        clear(&dir).unwrap();
        assert!(started.elapsed() < Duration::from_millis(250));
        // A scheduled file is already absent from reads and usage.
        assert_eq!(usage(&dir), HistoryUsage::default());
        assert!(days(&dir).is_empty());
        assert!(read_day(&dir, day).is_none());
        assert!(path.exists());
        release_tx.send(()).unwrap();
        holder.join().unwrap();
        assert!(!path.exists());
        let _ = fs::remove_dir_all(&dir);

        let dir = temp_dir("prune-locked");
        fs::create_dir_all(&dir).unwrap();
        let old_day = 20_729;
        let old_path = day_path(&dir, old_day);
        fs::write(&old_path, MAGIC).unwrap();
        let (entered_tx, entered_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel();
        let held = old_path.clone();
        let holder = std::thread::spawn(move || {
            write_locked(&held, || {
                entered_tx.send(()).unwrap();
                release_rx.recv().unwrap();
            });
        });
        entered_rx.recv().unwrap();
        let started = Instant::now();
        prune(&dir, 20_737);
        assert!(started.elapsed() < Duration::from_millis(250));
        assert_eq!(usage(&dir), HistoryUsage::default());
        assert!(days(&dir).is_empty());
        assert!(old_path.exists());
        release_tx.send(()).unwrap();
        holder.join().unwrap();
        assert!(!old_path.exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn recording_again_on_the_same_day_cancels_a_pending_clear() {
        let dir = temp_dir("clear-reopen");
        let base = 20_737 * DAY_MS;
        let path = day_path(&dir, 20_737);
        let mut rec = HistoryRecorder::new(dir.clone());
        for i in 0..6 {
            rec.record(&snapshot(
                base + i * 1000,
                5.0,
                vec![proc(1, "old.exe", 1.0, 1 << 20)],
            ));
        }
        assert_eq!(moment(&dir, base).unwrap().processes[0].name, "old.exe");
        // Hold a reader lock so clear schedules today's file instead of
        // deleting it on the sampler thread, then release before reopening.
        let lock = file_lock(&path);
        let guard = lock.read().unwrap();
        rec.clear().unwrap();
        assert!(path.exists());
        assert_eq!(usage(&dir), HistoryUsage::default());
        drop(guard);
        drop(lock);
        for i in 6..12 {
            rec.record(&snapshot(
                base + i * 1000,
                6.0,
                vec![proc(2, "new.exe", 1.0, 1 << 20)],
            ));
        }
        drain_pending_deletes();
        assert!(path.exists());
        // Recording restarts the cleared day file empty with only the new frames.
        assert_eq!(range(&dir), Some((base + 5_000, base + 5_000)));
        let fresh = moment(&dir, base + 5_000).unwrap();
        assert_eq!(fresh.processes[0].name, "new.exe");
        assert!(usage(&dir).bytes > 0);
        drop(rec);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn failed_files_are_retried_once_per_day() {
        let dir = temp_dir("failed-once");
        fs::create_dir_all(&dir).unwrap();
        let day = 20_737;
        let path = day_path(&dir, day);
        // A directory at the day path makes opening the file fail.
        fs::create_dir(&path).unwrap();
        let mut state = CompressorState::default();
        let now = Instant::now();
        assert!(compress_past_days(&dir, 20_738, &mut state, now).is_none());
        assert_eq!(state.failed.get(&path), Some(&20_738));
        // A later scan on the same day does not try it again even after the
        // obstacle is gone.
        fs::remove_dir(&path).unwrap();
        fs::write(&path, MAGIC).unwrap();
        assert!(
            compress_past_days(&dir, 20_738, &mut state, now + Duration::from_secs(5)).is_none()
        );
        assert_eq!(state.failed.get(&path), Some(&20_738));
        assert!(!external_backing(&path));
        // The next UTC day retries it once.
        assert!(
            compress_past_days(&dir, 20_739, &mut state, now + Duration::from_secs(86_400))
                .is_none()
        );
        assert!(!state.failed.contains_key(&path));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn busy_and_open_files_back_off_and_a_just_closed_file_is_immediate() {
        let dir = temp_dir("busy-backoff");
        fs::create_dir_all(&dir).unwrap();
        let day = 20_737;
        let path = day_path(&dir, day);
        fs::write(&path, MAGIC).unwrap();
        let t0 = Instant::now();
        let mut state = CompressorState::default();
        let mut now = t0;
        for expected in [5u64, 10, 20] {
            let deadline = state.retry_deadline(&path, now, false);
            assert_eq!(
                deadline.saturating_duration_since(now),
                Duration::from_secs(expected)
            );
            now = deadline;
        }
        for _ in 0..10 {
            let deadline = state.retry_deadline(&path, now, false);
            now = deadline;
        }
        let deadline = state.retry_deadline(&path, now, false);
        assert_eq!(deadline.saturating_duration_since(now), COMPRESS_RETRY_MAX);
        // A file held open by the recorder grows the same way, and closing it
        // resets the schedule so the next scan processes it immediately.
        state.retries.clear();
        let first = state.retry_deadline(&path, t0, true);
        assert_eq!(first.saturating_duration_since(t0), COMPRESS_RETRY);
        let second = state.retry_deadline(&path, first, true);
        assert_eq!(
            second.saturating_duration_since(first),
            Duration::from_secs(10)
        );
        register_open(&path);
        assert_eq!(
            compress_past_days(&dir, 20_738, &mut state, second),
            Some(Duration::from_secs(20))
        );
        unregister_open(&path);
        let mut state = CompressorState::default();
        state.retries.insert(
            path.clone(),
            RetryState {
                delay: Duration::from_secs(320),
                next: t0 + Duration::from_secs(320),
                open: true,
            },
        );
        // The file just closed: it is compressed now, not after the retry.
        assert!(compress_past_days(&dir, 20_738, &mut state, t0).is_none());
        assert!(!state.retries.contains_key(&path));
        let _ = fs::remove_dir_all(&dir);
    }

    fn record_window(rec: &mut HistoryRecorder, slot: i64, samples: &[Snapshot]) {
        for (index, sample) in samples.iter().enumerate() {
            let mut sample = sample.clone();
            sample.timestamp = slot + index as i64 * 1000;
            rec.record(&sample);
        }
    }

    fn record_constant_frame(rec: &mut HistoryRecorder, slot: i64, sample: &Snapshot) {
        let samples: Vec<Snapshot> = (0..5).map(|_| sample.clone()).collect();
        record_window(rec, slot, &samples);
    }

    fn close_window(rec: &mut HistoryRecorder, next_slot: i64) {
        let mut sample = snapshot(next_slot, 0., Vec::new());
        sample.timestamp = next_slot;
        rec.record(&sample);
    }

    fn disk_stats(read: u64, write: u64) -> crate::hardware::DiskStats {
        crate::hardware::DiskStats {
            info: std::sync::Arc::new(crate::hardware::DiskInfo::default()),
            active: None,
            read: Some(read),
            write: Some(write),
            response_ms: None,
            temperature: None,
            temperature_warning: None,
            performance_volumes: None,
            volume_spaces: Vec::new(),
        }
    }

    fn nic_stats(rx: u64, tx: u64) -> crate::hardware::NicStats {
        crate::hardware::NicStats {
            info: std::sync::Arc::new(crate::hardware::NicInfo {
                id: "test-nic".into(),
                name: "test".into(),
                description: "test".into(),
                kind: "other",
                link_speed: 0,
                mac: None,
                ipv4: Vec::new(),
                ipv6: Vec::new(),
                ipv4_gateways: Vec::new(),
                ipv6_gateways: Vec::new(),
                dns_servers: Vec::new(),
            }),
            rx,
            tx,
        }
    }

    fn gpu_stats(util: f32) -> crate::hardware::GpuStats {
        crate::hardware::GpuStats {
            info: std::sync::Arc::new(crate::hardware::GpuInfo {
                id: "test-gpu".into(),
                name: "test".into(),
                dedicated_total: 0,
                shared_total: 0,
                engines: Vec::new(),
                temperature_max: None,
                intel_integrated: false,
                driver_version: None,
                driver_date: None,
                direct_x: None,
            }),
            util,
            util_source: crate::hardware::GpuUtilSource::Windows,
            engines: Vec::new(),
            dedicated_used: 0,
            shared_used: 0,
            temperature: None,
            fan_rpm: None,
            power: None,
            board_power: None,
            board_power_limit: None,
            power_source: None,
            clock_mhz: None,
            clock_max_mhz: None,
            voltage_mv: None,
            memory_clock_mhz: None,
            core_vid_mv: None,
            kernel_sensor_state: None,
            kernel_sensor_supported: false,
            integrated_sensors: None,
        }
    }

    #[test]
    fn lists_recorded_metrics_and_marks_unavailable_ones() {
        let dir = temp_dir("metrics");
        let base = 20_737 * DAY_MS + 3_600_000;
        let mut rec = HistoryRecorder::new(dir.clone());
        let mut process = proc(10, "worker.exe", 20., 2048);
        process.io_read = 128;
        process.gpu = 5.;
        process.net_sent = Some(10);
        process.net_received = Some(20);
        for slot in [base, base + FRAME_MS] {
            let mut sample = snapshot(slot, 10., vec![process.clone()]);
            sample.hardware.batteries.push(battery(50., Some(-5_000)));
            record_constant_frame(&mut rec, slot, &sample);
        }
        close_window(&mut rec, base + 2 * FRAME_MS);
        let listed = metrics(&dir, base, base + FRAME_MS);
        assert_eq!(listed.len(), 14);
        for metric in &listed {
            assert!(metric.available, "{} should be available", metric.key);
            assert_eq!(metric.samples, 2);
            assert_eq!(metric.first, Some(base));
            assert_eq!(metric.last, Some(base + FRAME_MS));
            assert!(!metric.label.is_empty());
            assert!(!metric.unit.is_empty());
        }
        let keys: Vec<_> = listed.iter().map(|metric| metric.key.as_str()).collect();
        assert!(keys.contains(&"cpuPeak"));
        assert!(keys.contains(&"memTotal"));
        assert!(keys.contains(&"batteryRate"));
        assert!(keys.contains(&"process.net"));
        assert!(
            !keys
                .iter()
                .any(|key| key.contains("npu") || key.contains("temp"))
        );
        let cpu = listed.iter().find(|metric| metric.key == "cpu").unwrap();
        assert_eq!(
            (cpu.label.as_str(), cpu.unit.as_str(), cpu.group),
            ("CPU", "%", HistoryMetricGroup::System)
        );
        let process_net = listed
            .iter()
            .find(|metric| metric.key == "process.net")
            .unwrap();
        assert_eq!(
            (
                process_net.label.as_str(),
                process_net.unit.as_str(),
                process_net.group
            ),
            ("Process network", "bytes/s", HistoryMetricGroup::Process)
        );

        rec.clear().unwrap();
        for slot in [base, base + FRAME_MS] {
            record_constant_frame(&mut rec, slot, &snapshot(slot, 10., Vec::new()));
        }
        close_window(&mut rec, base + 2 * FRAME_MS);
        let listed = metrics(&dir, base, base + FRAME_MS);
        let available = |key: &str| {
            listed
                .iter()
                .find(|metric| metric.key == key)
                .unwrap()
                .available
        };
        assert!(available("cpu"));
        assert!(!available("battery"));
        assert!(!available("batteryRate"));
        assert!(!available("process.cpu"));
        assert!(!available("process.net"));
        let battery_metric = listed
            .iter()
            .find(|metric| metric.key == "battery")
            .unwrap();
        assert_eq!(
            (
                battery_metric.samples,
                battery_metric.first,
                battery_metric.last
            ),
            (0, None, None)
        );
        assert!(
            metrics(&dir, base + FRAME_MS, base)
                .iter()
                .all(|metric| !metric.available && metric.samples == 0)
        );
        drop(rec);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn reports_gaps_and_normal_sample_spacing() {
        let dir = temp_dir("events-gaps");
        let base = 20_737 * DAY_MS + 3_600_000;
        let mut rec = HistoryRecorder::new(dir.clone());
        for slot in [
            base,
            base + FRAME_MS,
            base + 2 * FRAME_MS,
            base + 4 * FRAME_MS,
            base + 5 * FRAME_MS,
        ] {
            record_constant_frame(&mut rec, slot, &snapshot(slot, 10., Vec::new()));
        }
        close_window(&mut rec, base + 6 * FRAME_MS);
        drop(rec);

        let normal = events(&dir, base, base + 2 * FRAME_MS, 20);
        assert_eq!(normal.sample_interval_ms, FRAME_MS);
        assert!(normal.events.is_empty());
        assert_eq!(normal.found, 0);
        assert!(!normal.truncated);

        let told = events(&dir, base, base + 5 * FRAME_MS, 20);
        assert_eq!(told.events.len(), 1);
        let HistoryEvent::Gap {
            from,
            to,
            reason,
            missing_frames,
        } = &told.events[0]
        else {
            panic!("expected a gap: {:?}", told.events);
        };
        assert_eq!(
            (*from, *to, *reason, *missing_frames),
            (
                base + 3 * FRAME_MS,
                base + 4 * FRAME_MS,
                HistoryGapReason::BetweenFrames,
                1
            )
        );

        let edges = events(&dir, base - FRAME_MS, base + 6 * FRAME_MS, 20);
        assert_eq!(edges.found, 3);
        let reasons: Vec<_> = edges
            .events
            .iter()
            .map(|event| match event {
                HistoryEvent::Gap { reason, .. } => *reason,
                HistoryEvent::HighUsage { .. } => panic!("unexpected high usage"),
            })
            .collect();
        assert_eq!(
            reasons,
            vec![
                HistoryGapReason::AfterLastFrame,
                HistoryGapReason::BetweenFrames,
                HistoryGapReason::BeforeFirstFrame,
            ]
        );

        let empty = events(&dir, base + 10 * FRAME_MS, base + 13 * FRAME_MS - 1, 20);
        assert_eq!(empty.events.len(), 1);
        let HistoryEvent::Gap {
            from,
            to,
            reason,
            missing_frames,
        } = &empty.events[0]
        else {
            panic!("expected a gap");
        };
        assert_eq!(
            (*from, *to, *reason, *missing_frames),
            (
                base + 10 * FRAME_MS,
                base + 13 * FRAME_MS - 1,
                HistoryGapReason::NoFrames,
                3
            )
        );

        let limited = events(&dir, base - FRAME_MS, base + 6 * FRAME_MS, 2);
        assert_eq!(
            (limited.found, limited.events.len(), limited.truncated),
            (3, 2, true)
        );
        let reversed = events(&dir, base + FRAME_MS, base, 20);
        assert_eq!(
            (reversed.found, reversed.events.len(), reversed.truncated),
            (0, 0, false)
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn finds_high_usage_intervals_with_peak_processes_newest_first() {
        let dir = temp_dir("events-high");
        let base = 20_737 * DAY_MS + 3_600_000;
        let mib = 1u64 << 20;
        let mut rec = HistoryRecorder::new(dir.clone());

        let mut t2 = snapshot(
            base + 2 * FRAME_MS,
            99.,
            vec![
                proc(44, "peak.exe", 99., mib),
                proc(45, "memhog.exe", 1., 8 << 30),
            ],
        );
        t2.system.mem_used = 15 << 30;

        let mut t4 = snapshot(
            base + 4 * FRAME_MS,
            10.,
            vec![
                {
                    let mut process = proc(50, "io.exe", 1., 1024);
                    process.io_read = 10 * mib;
                    process
                },
                {
                    let mut process = proc(51, "net.exe", 1., 1024);
                    process.net_sent = Some(4 * mib);
                    process.net_received = Some(4 * mib);
                    process
                },
                {
                    let mut process = proc(52, "gpu.exe", 1., 1024);
                    process.gpu = 80.;
                    process
                },
            ],
        );
        t4.hardware.disks.push(disk_stats(60 * mib, 0));
        t4.hardware.nics.push(nic_stats(7 * mib, 5 * mib));
        t4.hardware.gpus.push(gpu_stats(90.));

        let frames = [
            (base, snapshot(base, 10., Vec::new())),
            (
                base + FRAME_MS,
                snapshot(base + FRAME_MS, 95., vec![proc(42, "hog.exe", 90., 1024)]),
            ),
            (base + 2 * FRAME_MS, t2),
            (
                base + 3 * FRAME_MS,
                snapshot(base + 3 * FRAME_MS, 10., Vec::new()),
            ),
            (base + 4 * FRAME_MS, t4),
            (
                base + 5 * FRAME_MS,
                snapshot(base + 5 * FRAME_MS, 10., Vec::new()),
            ),
            (
                base + 6 * FRAME_MS,
                snapshot(
                    base + 6 * FRAME_MS,
                    85.,
                    vec![proc(70, "later.exe", 80., 1024)],
                ),
            ),
        ];
        for (slot, sample) in &frames {
            record_constant_frame(&mut rec, *slot, sample);
        }
        close_window(&mut rec, base + 7 * FRAME_MS);
        drop(rec);

        let told = events(&dir, base, base + 6 * FRAME_MS, 20);
        assert_eq!(told.found, 6);
        assert_eq!(told.events.len(), 6);
        assert!(!told.truncated);
        let first = event_span(&told.events[0]);
        assert_eq!(first.0, base + 6 * FRAME_MS);

        let high = |resource: HistoryResource, from: i64| {
            told.events.iter().find_map(|event| match event {
                HistoryEvent::HighUsage {
                    resource: found,
                    from: start,
                    to,
                    peak,
                    peak_at,
                    top_process,
                } if *found == resource && *start == from => {
                    Some((*to, *peak, *peak_at, top_process.clone()))
                }
                _ => None,
            })
        };

        let (to, peak, peak_at, top) = high(HistoryResource::Cpu, base + 6 * FRAME_MS).unwrap();
        assert_eq!(
            (to, peak, peak_at),
            (base + 7 * FRAME_MS, 85.0, base + 6 * FRAME_MS)
        );
        let top = top.unwrap();
        assert_eq!(
            (top.name.as_str(), top.pid, top.create_time, top.value),
            ("later.exe", 70, Some(1), 80.0)
        );

        let (to, peak, peak_at, top) = high(HistoryResource::Cpu, base + FRAME_MS).unwrap();
        assert_eq!(
            (to, peak, peak_at),
            (base + 3 * FRAME_MS, 99.0, base + 2 * FRAME_MS)
        );
        let top = top.unwrap();
        assert_eq!(
            (top.name.as_str(), top.pid, top.value),
            ("peak.exe", 44, 99.0)
        );

        let (to, peak, peak_at, top) = high(HistoryResource::Memory, base + 2 * FRAME_MS).unwrap();
        assert_eq!((to, peak_at), (base + 3 * FRAME_MS, base + 2 * FRAME_MS));
        assert!((peak - 93.75).abs() < 0.01);
        let top = top.unwrap();
        assert_eq!(top.name, "memhog.exe");
        assert!((top.value - 50.0).abs() < 0.01);

        let (to, peak, peak_at, top) = high(HistoryResource::Disk, base + 4 * FRAME_MS).unwrap();
        assert_eq!(
            (to, peak, peak_at),
            (base + 5 * FRAME_MS, (60 * mib) as f64, base + 4 * FRAME_MS)
        );
        let top = top.unwrap();
        assert_eq!(
            (top.name.as_str(), top.value),
            ("io.exe", (10 * mib) as f64)
        );

        let (to, peak, peak_at, top) = high(HistoryResource::Network, base + 4 * FRAME_MS).unwrap();
        assert_eq!(
            (to, peak, peak_at),
            (base + 5 * FRAME_MS, (12 * mib) as f64, base + 4 * FRAME_MS)
        );
        let top = top.unwrap();
        assert_eq!(
            (top.name.as_str(), top.value),
            ("net.exe", (8 * mib) as f64)
        );

        let (to, peak, peak_at, top) = high(HistoryResource::Gpu, base + 4 * FRAME_MS).unwrap();
        assert_eq!(
            (to, peak, peak_at),
            (base + 5 * FRAME_MS, 90.0, base + 4 * FRAME_MS)
        );
        let top = top.unwrap();
        assert_eq!((top.name.as_str(), top.value), ("gpu.exe", 80.0));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn summarizes_processes_with_sort_order_and_limit() {
        let dir = temp_dir("process-table");
        let base = 20_737 * DAY_MS + 3_600_000;
        let mib = 1u64 << 20;
        let mut rec = HistoryRecorder::new(dir.clone());
        for (index, spike_cpu) in [10., 95.].into_iter().enumerate() {
            let slot = base + index as i64 * FRAME_MS;
            let mut steady = proc(1, "steady.exe", 70., mib);
            steady.create_time = 100;
            steady.io_read = 100;
            steady.net_sent = Some(50);
            steady.net_received = Some(50);
            steady.gpu = 5.;
            let mut spike = proc(2, "spike.exe", spike_cpu, 4 * mib);
            spike.create_time = 200;
            spike.io_read = 1000;
            spike.gpu = 20.;
            let mut torrent = proc(3, "torrent.exe", 30., 2 * mib);
            torrent.create_time = 300;
            torrent.io_read = 10;
            torrent.net_sent = Some(1500);
            torrent.net_received = Some(1500);
            torrent.gpu = 1.;
            record_constant_frame(
                &mut rec,
                slot,
                &snapshot(slot, 10., vec![steady, spike, torrent]),
            );
        }
        close_window(&mut rec, base + 2 * FRAME_MS);
        drop(rec);

        let names = |sort: HistoryProcessSort, limit: usize| {
            process_table(&dir, base, base + FRAME_MS, sort, limit)
                .processes
                .into_iter()
                .map(|process| process.name)
                .collect::<Vec<_>>()
        };
        assert_eq!(
            names(HistoryProcessSort::Cpu, 10),
            vec!["steady.exe", "spike.exe", "torrent.exe"]
        );
        assert_eq!(
            names(HistoryProcessSort::CpuPeak, 10),
            vec!["spike.exe", "steady.exe", "torrent.exe"]
        );
        assert_eq!(
            names(HistoryProcessSort::Memory, 10),
            vec!["spike.exe", "torrent.exe", "steady.exe"]
        );
        assert_eq!(
            names(HistoryProcessSort::Disk, 10),
            vec!["spike.exe", "steady.exe", "torrent.exe"]
        );
        assert_eq!(
            names(HistoryProcessSort::Network, 10),
            vec!["torrent.exe", "steady.exe", "spike.exe"]
        );
        assert_eq!(
            names(HistoryProcessSort::Gpu, 10),
            vec!["spike.exe", "steady.exe", "torrent.exe"]
        );

        let table = process_table(&dir, base, base + FRAME_MS, HistoryProcessSort::Cpu, 10);
        assert_eq!((table.frames, table.total), (2, 3));
        let steady = table
            .processes
            .iter()
            .find(|process| process.name == "steady.exe")
            .unwrap();
        assert_eq!(
            (
                steady.pid,
                steady.create_time,
                steady.cpu,
                steady.cpu_peak,
                steady.mem_peak,
                steady.io_total,
                steady.net_total,
                steady.gpu,
                steady.first,
                steady.last,
                steady.frames,
            ),
            (
                1,
                Some(100),
                70.0,
                70.0,
                mib,
                100 * 5 * 2,
                Some(100 * 5 * 2),
                5.0,
                base,
                base + FRAME_MS,
                2,
            )
        );
        let spike = table
            .processes
            .iter()
            .find(|process| process.name == "spike.exe")
            .unwrap();
        assert_eq!(
            (
                spike.cpu,
                spike.cpu_peak,
                spike.mem_peak,
                spike.io_total,
                spike.net_total,
                spike.gpu
            ),
            (52.5, 95.0, 4 * mib, 1000 * 5 * 2, None, 20.0)
        );
        let limited = process_table(&dir, base, base + FRAME_MS, HistoryProcessSort::Cpu, 2);
        assert_eq!((limited.total, limited.processes.len()), (3, 2));
        let none = process_table(&dir, base, base + FRAME_MS, HistoryProcessSort::Cpu, 0);
        assert_eq!((none.total, none.processes.len()), (3, 0));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn tracks_one_process_and_distinguishes_missing_history() {
        let dir = temp_dir("process-history");
        let base = 20_737 * DAY_MS + 3_600_000;
        let mib = 1u64 << 20;
        let mut rec = HistoryRecorder::new(dir.clone());
        let frame = |slot: i64, app: Option<(f32, u64, u64, Option<u64>, f32)>| -> Snapshot {
            let mut sample = snapshot(slot, 10., Vec::new());
            if let Some((cpu, mem, io, net, gpu)) = app {
                let mut process = proc(10, "app.exe", cpu, mem);
                process.create_time = 500;
                process.io_read = io;
                process.gpu = gpu;
                if let Some(rate) = net {
                    process.net_sent = Some(rate / 2);
                    process.net_received = Some(rate / 2);
                }
                sample.processes.push(process);
            }
            sample
        };
        let frames = [
            (base, frame(base, Some((20., mib, 10, Some(100), 1.)))),
            (base + FRAME_MS, frame(base + FRAME_MS, None)),
            (
                base + 2 * FRAME_MS,
                frame(base + 2 * FRAME_MS, Some((40., 2 * mib, 20, None, 2.))),
            ),
            (
                base + 3 * FRAME_MS,
                frame(base + 3 * FRAME_MS, Some((60., 3 * mib, 30, Some(300), 3.))),
            ),
        ];
        for (slot, sample) in &frames {
            record_constant_frame(&mut rec, *slot, sample);
        }
        close_window(&mut rec, base + 4 * FRAME_MS);
        drop(rec);

        let trend = process_history(
            &dir,
            10,
            None,
            Some("app.exe"),
            base,
            base + 4 * FRAME_MS,
            4,
        );
        assert!(trend.recorded);
        assert_eq!(
            trend.ts,
            vec![
                base,
                base + FRAME_MS,
                base + 2 * FRAME_MS,
                base + 3 * FRAME_MS
            ]
        );
        assert_eq!(trend.processes.len(), 1);
        let app = &trend.processes[0];
        assert_eq!(
            (app.name.as_str(), app.pid, app.create_time),
            ("app.exe", 10, Some(500))
        );
        assert_eq!(
            (app.first, app.last, app.frames),
            (base, base + 3 * FRAME_MS, 3)
        );
        assert_eq!(app.cpu, vec![Some(20.0), None, Some(40.0), Some(60.0)]);
        assert_eq!(app.mem, vec![Some(mib), None, Some(2 * mib), Some(3 * mib)]);
        assert_eq!(app.io, vec![Some(10), None, Some(20), Some(30)]);
        assert_eq!(app.net, vec![Some(100), None, None, Some(300)]);
        assert_eq!(app.gpu, vec![Some(1.0), None, Some(2.0), Some(3.0)]);

        let folded = process_history(
            &dir,
            10,
            Some(500),
            Some("app.exe"),
            base,
            base + 4 * FRAME_MS,
            2,
        );
        assert_eq!(folded.ts, vec![base + 2500, base + 12_500]);
        let app = &folded.processes[0];
        assert_eq!(app.cpu, vec![Some(20.0), Some(50.0)]);
        assert_eq!(app.mem, vec![Some(mib), Some(3 * mib)]);
        assert_eq!(app.io, vec![Some(10), Some(25)]);
        assert_eq!(app.net, vec![Some(100), Some(300)]);
        assert_eq!(app.gpu, vec![Some(1.0), Some(2.5)]);

        for (pid, create_time, name) in [
            (10, Some(999), Some("app.exe")),
            (10, Some(500), Some("other.exe")),
            (99, None, None),
        ] {
            let absent =
                process_history(&dir, pid, create_time, name, base, base + 4 * FRAME_MS, 4);
            assert!(absent.recorded);
            assert!(absent.processes.is_empty());
        }
        let nothing = process_history(
            &dir,
            10,
            None,
            None,
            base + 100 * FRAME_MS,
            base + 104 * FRAME_MS,
            4,
        );
        assert!(!nothing.recorded);
        assert!(nothing.ts.is_empty());
        assert!(nothing.processes.is_empty());
        let reversed = process_history(&dir, 10, None, None, base + 4 * FRAME_MS, base, 4);
        assert!(!reversed.recorded);
        assert!(reversed.ts.is_empty());
        assert!(reversed.processes.is_empty());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn history_identity_separates_a_reused_pid() {
        let dir = temp_dir("pid-reuse");
        let base = 20_737 * DAY_MS + 3_600_000;
        let mut rec = HistoryRecorder::new(dir.clone());
        for (index, (created, cpu)) in [(100, 20.), (200, 80.)].into_iter().enumerate() {
            let slot = base + index as i64 * FRAME_MS;
            let mut process = proc(10, "app.exe", cpu, 1024);
            process.create_time = created;
            record_constant_frame(&mut rec, slot, &snapshot(slot, 10., vec![process]));
        }
        close_window(&mut rec, base + 2 * FRAME_MS);
        drop(rec);

        let table = process_table(&dir, base, base + FRAME_MS, HistoryProcessSort::Cpu, 10);
        assert_eq!(table.total, 2);
        assert_eq!(table.processes.len(), 2);
        assert_eq!(table.processes[0].create_time, Some(200));
        assert_eq!(table.processes[1].create_time, Some(100));

        let trend = process_history(
            &dir,
            10,
            None,
            Some("app.exe"),
            base,
            base + 2 * FRAME_MS,
            2,
        );
        assert!(trend.recorded);
        assert_eq!(trend.processes.len(), 2);
        assert_eq!(trend.processes[0].create_time, Some(200));
        assert_eq!(trend.processes[1].create_time, Some(100));
        assert_eq!(trend.processes[0].cpu, vec![None, Some(80.0)]);
        assert_eq!(trend.processes[1].cpu, vec![Some(20.0), None]);
        let selected = process_history(
            &dir,
            10,
            Some(100),
            Some("app.exe"),
            base,
            base + 2 * FRAME_MS,
            2,
        );
        assert_eq!(selected.processes.len(), 1);
        assert_eq!(selected.processes[0].create_time, Some(100));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn series_keys_keep_series_buckets_and_cover_optional_metrics() {
        let dir = temp_dir("series-keys");
        let base = 20_737 * DAY_MS + 3_600_000;
        let mut rec = HistoryRecorder::new(dir.clone());
        let samples: Vec<Snapshot> = [10., 20., 30., 40., 50.]
            .into_iter()
            .enumerate()
            .map(|(index, cpu)| {
                let mut sample = snapshot(base, cpu, Vec::new());
                sample.timestamp = base + index as i64 * 1000;
                sample.hardware.batteries.push(battery(40., Some(-10_000)));
                sample
            })
            .collect();
        record_window(&mut rec, base, &samples);
        record_constant_frame(
            &mut rec,
            base + FRAME_MS,
            &snapshot(base + FRAME_MS, 60., Vec::new()),
        );
        close_window(&mut rec, base + 2 * FRAME_MS);
        drop(rec);

        let series_points = series(&dir, base, base + 2 * FRAME_MS, 2);
        let keys = series_keys(
            &dir,
            base,
            base + 2 * FRAME_MS,
            2,
            &[
                "cpu",
                "cpuPeak",
                "memTotal",
                "battery",
                "batteryRate",
                "npu",
                "process.cpu",
            ],
        );
        assert_eq!(
            keys.ts,
            series_points
                .iter()
                .map(|point| point.ts)
                .collect::<Vec<_>>()
        );
        assert_eq!(keys.ts, vec![base, base + FRAME_MS]);
        assert_eq!(keys.unknown, vec!["npu", "process.cpu"]);
        let column = |key: &str| &keys.columns[key];
        assert_eq!(column("cpu").unit, "%");
        assert_eq!(column("cpu").mean, vec![Some(30.0), Some(60.0)]);
        assert_eq!(column("cpu").max, vec![Some(30.0), Some(60.0)]);
        assert_eq!(column("cpuPeak").mean, vec![Some(50.0), Some(60.0)]);
        assert_eq!(column("cpuPeak").max, vec![Some(50.0), Some(60.0)]);
        let total = (16u64 << 30) as f64;
        assert_eq!(column("memTotal").mean, vec![Some(total), Some(total)]);
        assert_eq!(column("battery").mean, vec![Some(40.0), None]);
        assert_eq!(column("battery").max, vec![Some(40.0), None]);
        assert_eq!(column("batteryRate").mean, vec![Some(-10_000.0), None]);
        assert_eq!(column("batteryRate").unit, "mW");

        let empty = series_keys(
            &dir,
            base + 100 * FRAME_MS,
            base + 101 * FRAME_MS,
            5,
            &["cpu", "npu"],
        );
        assert!(empty.ts.is_empty());
        assert!(empty.columns["cpu"].mean.is_empty());
        assert_eq!(empty.unknown, vec!["npu"]);
        let reversed = series_keys(&dir, base + FRAME_MS, base, 5, &["cpu"]);
        assert!(reversed.ts.is_empty());
        assert!(reversed.columns["cpu"].max.is_empty());
        let zero = series_keys(&dir, base, base + FRAME_MS, 0, &["cpu"]);
        assert!(zero.ts.is_empty());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn range_queries_handle_empty_and_reversed_ranges() {
        let dir = temp_dir("range-empty");
        let base = 20_737 * DAY_MS + 3_600_000;
        let listed = metrics(&dir, base, base + FRAME_MS);
        assert_eq!(listed.len(), 14);
        assert!(listed.iter().all(|metric| !metric.available
            && metric.samples == 0
            && metric.first.is_none()
            && metric.last.is_none()));
        let listed = metrics(&dir, base + FRAME_MS, base);
        assert!(
            listed
                .iter()
                .all(|metric| !metric.available && metric.samples == 0)
        );
        let table = process_table(&dir, base, base + FRAME_MS, HistoryProcessSort::Cpu, 10);
        assert_eq!(
            (table.frames, table.total, table.processes.len()),
            (0, 0, 0)
        );
        let trend = process_history(&dir, 42, None, None, base, base + FRAME_MS, 10);
        assert!(!trend.recorded);
        assert!(trend.ts.is_empty() && trend.processes.is_empty());
        let reversed_trend = process_history(&dir, 42, None, None, base + FRAME_MS, base, 10);
        assert!(!reversed_trend.recorded);
        assert!(reversed_trend.ts.is_empty());
        assert!(reversed_trend.processes.is_empty());
        let told = events(&dir, base, base + 3 * FRAME_MS - 1, 10);
        assert_eq!(told.sample_interval_ms, FRAME_MS);
        assert_eq!(told.found, 1);
        assert_eq!(told.events.len(), 1);
        let HistoryEvent::Gap {
            from,
            to,
            reason,
            missing_frames,
        } = &told.events[0]
        else {
            panic!("expected a gap");
        };
        assert_eq!(
            (*from, *to, *reason, *missing_frames),
            (base, base + 3 * FRAME_MS - 1, HistoryGapReason::NoFrames, 3)
        );
        let reversed = events(&dir, base + FRAME_MS, base, 10);
        assert_eq!(
            (reversed.found, reversed.events.len(), reversed.truncated),
            (0, 0, false)
        );
        let reversed_table =
            process_table(&dir, base + FRAME_MS, base, HistoryProcessSort::Memory, 5);
        assert_eq!((reversed_table.frames, reversed_table.total), (0, 0));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn queries_read_a_compressed_day_file() {
        let dir = temp_dir("queries-compressed");
        let day = 20_737;
        let base = day * DAY_MS + 3_600_000;
        let to = base + 599 * FRAME_MS;
        record_day(&dir, day, 600);
        let before_metrics = metrics(&dir, base, to);
        let before_table = process_table(&dir, base, to, HistoryProcessSort::Cpu, 10);
        let before_trend = process_history(&dir, 42, None, Some("compressible.exe"), base, to, 20);
        let before_events = events(&dir, base, to, 20);
        let before_series = series_keys(&dir, base, to, 10, &["cpu", "cpuPeak"]);
        let path = day_path(&dir, day);
        assert!(matches!(
            write_locked(&path, || compress_file(&path)),
            Compression::Compressed
        ));
        assert!(external_backing(&path));
        assert_eq!(metrics(&dir, base, to), before_metrics);
        assert_eq!(
            process_table(&dir, base, to, HistoryProcessSort::Cpu, 10),
            before_table
        );
        assert_eq!(
            process_history(&dir, 42, None, Some("compressible.exe"), base, to, 20),
            before_trend
        );
        assert_eq!(events(&dir, base, to, 20), before_events);
        assert_eq!(
            series_keys(&dir, base, to, 10, &["cpu", "cpuPeak"]),
            before_series
        );
        assert!(
            before_metrics
                .iter()
                .find(|metric| metric.key == "cpu")
                .unwrap()
                .available
        );
        assert_eq!(before_table.processes[0].name, "compressible.exe");
        assert!(before_trend.recorded);
        assert_eq!(before_trend.processes.len(), 1);
        assert_eq!(before_events.found, 0);
        let _ = fs::remove_dir_all(&dir);
    }
    #[test]
    fn memory_trends_find_steady_growth_and_skip_short_or_flat_series() {
        let dir = temp_dir("memory-trends");
        let mut rec = HistoryRecorder::new(dir.clone());
        let base = 1_800_000_000_000i64;
        let base = base - base.rem_euclid(FRAME_MS);
        let mib = 1024 * 1024u64;
        for i in 0..14u64 {
            let ts = base + i as i64 * FRAME_MS;
            rec.record(&snapshot(
                ts,
                1.,
                vec![
                    proc(42, "growing.exe", 1., (100 + i * 2) * mib),
                    proc(43, "flat.exe", 1., 100 * mib),
                    proc(
                        44,
                        "drops.exe",
                        1.,
                        if i % 2 == 0 { 100 * mib } else { 20 * mib },
                    ),
                ],
            ));
        }
        // A later empty frame flushes the last populated one.
        rec.record(&snapshot(base + 14 * FRAME_MS, 1., Vec::new()));
        let trends = memory_trends(&dir, base, base + 13 * FRAME_MS);
        assert!(trends.recorded);
        assert_eq!(trends.processes.len(), 1);
        let trend = &trends.processes[0];
        assert_eq!(trend.name, "growing.exe");
        assert_eq!(trend.pid, 42);
        assert_eq!(trend.samples, 14);
        assert_eq!(trend.increase, 26 * mib);
        assert_eq!(trend.first, base);
        assert_eq!(trend.last, base + 13 * FRAME_MS);

        // Five frames and a minute are not enough evidence.
        let short = memory_trends(&dir, base, base + 4 * FRAME_MS);
        assert!(short.processes.is_empty());
        // A range without recorded frames reports so and has no trends.
        let empty = memory_trends(&dir, base + 2 * DAY_MS, base + 2 * DAY_MS + FRAME_MS);
        assert!(!empty.recorded);
        assert!(empty.processes.is_empty());
        let _ = rec.clear();
        let _ = fs::remove_dir_all(&dir);
    }
}
