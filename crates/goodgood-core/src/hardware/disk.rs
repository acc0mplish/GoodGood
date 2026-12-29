//! Physical disks: identity via storage IOCTLs, activity via IOCTL_DISK_PERFORMANCE.
//! Device presence is independent of performance counter support.
mod access;
mod discovery;
#[cfg(test)]
mod tests;
mod volume_probe;
mod volume_space;
mod volumes;
mod worker;

pub use volume_space::VolumeSpace;

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::time::{Duration, Instant};

use serde::Serialize;
use windows::Win32::Foundation::HANDLE;
use windows::Win32::System::IO::DeviceIoControl;
use windows::Win32::System::Ioctl::{
    DEVICE_SEEK_PENALTY_DESCRIPTOR, DISK_GEOMETRY_EX, DISK_PERFORMANCE,
    IOCTL_DISK_GET_DRIVE_GEOMETRY_EX, IOCTL_DISK_PERFORMANCE, IOCTL_STORAGE_QUERY_PROPERTY,
    PropertyStandardQuery, STORAGE_DEVICE_DESCRIPTOR, STORAGE_PROPERTY_QUERY,
    STORAGE_TEMPERATURE_DATA_DESCRIPTOR, StorageDeviceProperty, StorageDeviceSeekPenaltyProperty,
    StorageDeviceTemperatureProperty, VOLUME_DISK_EXTENTS,
};

use crate::util::AlignedBuf;
use access::DeviceHandle;

const IOCTL_VOLUME_GET_VOLUME_DISK_EXTENTS: u32 = 0x0056_0000;

/// Present disk interface paths from PnP, without opening any device.
pub(crate) fn interface_paths() -> Option<Vec<String>> {
    discovery::enumerate_interfaces()
        .map(|entries| entries.into_iter().map(|entry| entry.path).collect())
}

/// Reads one disk interface's physical drive number through the protected handle.
pub(crate) fn interface_number(path: &str) -> Result<u32, u32> {
    let interface = DeviceHandle::open(path)?;
    interface.read(|raw, _| discovery::device_number(raw))
}

pub(super) fn bus_name(code: u32) -> &'static str {
    match code {
        1 => "scsi",
        2 => "atapi",
        3 => "ata",
        4 => "1394",
        5 => "ssa",
        6 => "fibre",
        7 => "usb",
        8 => "raid",
        9 => "iscsi",
        10 => "sas",
        11 => "sata",
        12 => "sd",
        13 => "mmc",
        14 | 15 => "virtual",
        16 => "spaces",
        17 => "nvme",
        18 => "scm",
        19 => "ufs",
        _ => "other",
    }
}
/// Buses on which a disk is asked for its temperature.
///
/// Storport hands `StorageDeviceTemperatureProperty` to the adapter's miniport
/// driver, and nothing in user mode can cancel a request the miniport never
/// completes. Microsoft's NVMe and AHCI miniports answer or decline at once.
/// RAID-class miniports (Intel RST and VMD, vendor RAID) serve every disk
/// behind them, the system disk included: an Intel RST release has been seen
/// to leave the request for an NVMe drive pending forever, which stalls the
/// controller and with it Windows until the PC is powered off. Disks on every
/// other bus therefore report no temperature rather than risk that.
pub(super) fn temperature_query_allowed(bus: &str) -> bool {
    matches!(bus, "nvme" | "sata" | "ata") && !super::disk_details::guard::sampler_held()
}

/// Whether a disk that declines the temperature property is read from its
/// NVMe SMART / Health log instead: a native NVMe disk on Microsoft's NVMe
/// driver, the only one the NVMe protocol queries are sent to.
fn health_log_allowed(bus: &str, controller: Option<&str>) -> bool {
    bus == "nvme" && controller.is_some_and(|name| name.eq_ignore_ascii_case("stornvme"))
}

/// Where a disk's temperature is read from.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum Thermometer {
    /// `StorageDeviceTemperatureProperty`.
    #[default]
    Property,
    /// The SMART / Health log of an NVMe disk that declined the property,
    /// until its handle is reopened.
    HealthLog(super::disk_details::HealthLog),
}

/// (°C, warning °C), or the Win32 error, if any, of a declined query.
type Reading = Result<(f32, Option<f32>), Option<u32>>;

/// Whole degrees as a reading; unreported values come back as 0 or wildly
/// out of range.
fn plausible(celsius: i32, warning: Option<i32>) -> Reading {
    if celsius > 0 && celsius < 120 {
        Ok((celsius as f32, warning.filter(|w| *w > 0).map(|w| w as f32)))
    } else {
        Err(None)
    }
}

/// Asks the disk's thermometer. A drive that declines the property is asked
/// for its health log at once where that is allowed, and only for the log
/// once that has answered: some NVMe drives fail the property with
/// `ERROR_IO_DEVICE` yet answer the log, and add an entry to their error log
/// for every declined property query. A log that has never answered leaves
/// the next query to the property again.
fn read_temperature(
    thermometer: &mut Thermometer,
    health_log: bool,
    index: u32,
    raw: HANDLE,
    query: &mut impl FnMut(HANDLE, &mut Thermometer) -> Reading,
) -> Option<(f32, Option<f32>)> {
    let reading = query(raw, thermometer);
    let declined = match reading {
        Err(code) if health_log && *thermometer == Thermometer::Property => code,
        reading => return reading.ok(),
    };
    *thermometer = Thermometer::HealthLog(Default::default());
    let reading = query(raw, thermometer);
    let describe =
        |code: Option<u32>| code.map_or_else(|| "no reading".into(), crate::diagnostics::code);
    match reading {
        Ok(_) => log::info!(
            target: "goodgood_diagnostics",
            "disk temperature read from the NVMe health log; disk={index}; property: {}",
            describe(declined)
        ),
        Err(code) => {
            if !matches!(thermometer, Thermometer::HealthLog(log) if log.answered()) {
                *thermometer = Thermometer::Property;
            }
            crate::diagnostics::warn(
                "disk.temperature",
                format!(
                    "disk={index}; property: {}; health log: {}",
                    describe(declined),
                    describe(code)
                ),
            );
        }
    }
    reading.ok()
}
const DRIVE_REMOVABLE: u32 = 2;
const DRIVE_FIXED: u32 = 3;
/// Zero-I/O fallback reconciliation interval when no PnP notification arrives.
const TOPOLOGY_RECONCILE_EVERY: Duration = Duration::from_secs(15);
/// How often a drive that previously declined temperature queries is re-armed
/// in memory (no handles reopened, no geometry IOCTLs sent).
const TEMPERATURE_REARM_EVERY: Duration = Duration::from_secs(60);
/// Startup budget for disk and volume discovery (overlaps GPU/battery init).
const INIT_WAIT_BUDGET: Duration = Duration::from_millis(400);
/// Per-sample wait budget across all active disk workers.
const SAMPLE_WAIT_BUDGET: Duration = Duration::from_millis(50);
/// The drive reads its sensor for every query; temperature moves slowly anyway.
const TEMPERATURE_EVERY: Duration = Duration::from_secs(5);
const LEGACY_PROBE_DISKS: u32 = 32;
const ERROR_SEM_TIMEOUT: u32 = 121;
const SLOW_STALL_THRESHOLD: Duration = Duration::from_secs(2);
const STALE_AFTER: Duration = Duration::from_secs(10);
/// Retry interval for fast non-timeout init/geometry failures (e.g. empty card
/// readers or transient `ERROR_NOT_READY`).
const FAST_RETRY_AFTER: Duration = Duration::from_secs(15);
/// Low-frequency safety refresh for settled local volumes (e.g. dynamic extent changes).
const SETTLED_REFRESH_AFTER: Duration = Duration::from_secs(300);
const BACKOFF_STEPS: [Duration; 3] = [
    Duration::from_secs(30),
    Duration::from_secs(60),
    Duration::from_secs(120),
];
const MAX_WORKERS: usize = 64;

/// Bounded-wait and retry timings. Tests inject short values.
#[derive(Clone, Copy, Debug)]
pub(super) struct Timings {
    pub(super) init_budget: Duration,
    pub(super) sample_budget: Duration,
    pub(super) stale_after: Duration,
    pub(super) slow_stall_threshold: Duration,
    pub(super) fast_retry_after: Duration,
    pub(super) settled_refresh_after: Duration,
    pub(super) topology_reconcile_every: Duration,
    pub(super) temperature_rearm_every: Duration,
    pub(super) backoff_steps: [Duration; 3],
    pub(super) max_workers: usize,
}

impl Default for Timings {
    fn default() -> Self {
        Self {
            init_budget: INIT_WAIT_BUDGET,
            sample_budget: SAMPLE_WAIT_BUDGET,
            stale_after: STALE_AFTER,
            slow_stall_threshold: SLOW_STALL_THRESHOLD,
            fast_retry_after: FAST_RETRY_AFTER,
            settled_refresh_after: SETTLED_REFRESH_AFTER,
            topology_reconcile_every: TOPOLOGY_RECONCILE_EVERY,
            temperature_rearm_every: TEMPERATURE_REARM_EVERY,
            backoff_steps: BACKOFF_STEPS,
            max_workers: MAX_WORKERS,
        }
    }
}

/// Exponential cooldown for a stalled disk or drive letter (`30s -> 60s -> 120s`).
#[derive(Default, Clone, Copy)]
pub(super) struct Backoff {
    stalls: u8,
    until: Option<Instant>,
}

impl Backoff {
    pub(super) fn active(&self, now: Instant) -> bool {
        self.until.is_some_and(|until| now < until)
    }

    pub(super) fn reset(&mut self) {
        self.stalls = 0;
        self.until = None;
    }

    /// Arms exponential backoff on timeouts, slow failures (`>= slow_stall_threshold`),
    /// or severe stalls (`>= stale_after`). A slow-but-successful drive spin-up under
    /// `stale_after` resets backoff instead of locking out a healthy disk.
    pub(super) fn observe(
        &mut self,
        now: Instant,
        elapsed: Duration,
        error: Option<u32>,
        timings: &Timings,
    ) -> Option<Duration> {
        let should_backoff = error == Some(ERROR_SEM_TIMEOUT)
            || (error.is_some() && elapsed >= timings.slow_stall_threshold)
            || elapsed >= timings.stale_after;
        if should_backoff {
            let step = timings
                .backoff_steps
                .get(usize::from(self.stalls))
                .copied()
                .unwrap_or(timings.backoff_steps[2]);
            self.stalls = self.stalls.saturating_add(1);
            self.until = Some(now + step);
            Some(step)
        } else if error.is_none() {
            self.reset();
            None
        } else {
            None
        }
    }
}

/// Keeps the number of live disk workers within a fixed cap, including threads
/// still blocked in device I/O after their device disappeared.
pub(super) struct WorkerPermit {
    live: Arc<AtomicUsize>,
}

impl WorkerPermit {
    pub(super) fn try_acquire(live: &Arc<AtomicUsize>, max: usize) -> Option<Self> {
        let mut current = live.load(Ordering::Acquire);
        loop {
            if current >= max {
                return None;
            }
            match live.compare_exchange(current, current + 1, Ordering::AcqRel, Ordering::Acquire) {
                Ok(_) => {
                    return Some(Self { live: live.clone() });
                }
                Err(seen) => current = seen,
            }
        }
    }
}

impl Drop for WorkerPermit {
    fn drop(&mut self) {
        self.live.fetch_sub(1, Ordering::AcqRel);
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DiskInfo {
    pub index: u32,
    /// Empty when the drive does not report one.
    pub model: String,
    pub size: u64,
    /// `nvme` | `iscsi` | `sata` | `usb` | `sd` | `other`
    pub bus: &'static str,
    /// False for spinning disks; None when the drive does not say.
    pub ssd: Option<bool>,
    pub removable: bool,
    /// Drive letters on this disk, e.g. `["C:", "D:"]`.
    pub volumes: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DiskStats {
    pub info: Arc<DiskInfo>,
    /// Percent of time the disk was busy, 0–100; unknown without a valid interval.
    pub active: Option<f32>,
    /// Bytes per second; unavailable counters remain unknown.
    pub read: Option<u64>,
    pub write: Option<u64>,
    /// Average time per transfer, ms.
    pub response_ms: Option<f32>,
    /// °C, for drives that report it (most NVMe and SATA SSDs).
    pub temperature: Option<f32>,
    /// The drive's own warning threshold, °C.
    pub temperature_warning: Option<f32>,
    /// Mounted-volume coverage when physical-device counters are unavailable.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub performance_volumes: Option<Vec<String>>,
    /// Capacity and free space of this disk's mounted local volumes.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub volume_spaces: Vec<VolumeSpace>,
}

struct Disk {
    handle: Option<DeviceHandle>,
    generation: u64,
    info: Arc<DiskInfo>,
    prev: Option<DISK_PERFORMANCE>,
    fallback: volumes::Counters,
    fallback_reported: bool,
    /// Last reading as (°C, warning °C); None once the drive declines.
    temperature: Option<(f32, Option<f32>)>,
    temperature_at: Option<Instant>,
    temperature_supported: bool,
    thermometer: Thermometer,
    /// Whether a declined property may fall back to the NVMe health log.
    health_log: bool,
}

impl Disk {
    fn new(handle: Option<DeviceHandle>, info: DiskInfo, health_log: bool) -> Self {
        Self {
            handle,
            generation: 0,
            temperature_supported: temperature_query_allowed(info.bus),
            info: Arc::new(info),
            prev: None,
            fallback: volumes::Counters::default(),
            fallback_reported: false,
            temperature: None,
            temperature_at: None,
            thermometer: Thermometer::Property,
            health_log,
        }
    }

    /// Lets a drive that declined the temperature query be asked again, only
    /// on the buses where the query is sent at all.
    fn arm_temperature(&mut self) {
        self.temperature_supported = temperature_query_allowed(self.info.bus);
        if !self.temperature_supported {
            self.temperature = None;
        }
    }

    #[cfg(test)]
    fn sample_with(
        &mut self,
        read: impl FnOnce(HANDLE) -> Result<DISK_PERFORMANCE, u32>,
    ) -> Option<DISK_PERFORMANCE> {
        self.sample_with_queries(read, thermometer)
    }

    #[cfg(test)]
    fn sample_with_queries(
        &mut self,
        read: impl FnOnce(HANDLE) -> Result<DISK_PERFORMANCE, u32>,
        temperature: impl FnMut(HANDLE, &mut Thermometer) -> Reading,
    ) -> Option<DISK_PERFORMANCE> {
        self.sample_with_power_result(read, temperature, true).ok()
    }

    fn sample_with_power_result(
        &mut self,
        read: impl FnOnce(HANDLE) -> Result<DISK_PERFORMANCE, u32>,
        mut temperature: impl FnMut(HANDLE, &mut Thermometer) -> Reading,
        log_failure: bool,
    ) -> Result<DISK_PERFORMANCE, Option<u32>> {
        let Some(handle) = self.handle.as_ref() else {
            return Err(None);
        };
        let result = handle.read(|raw, generation| {
            if self.generation != generation {
                self.generation = generation;
                self.prev = None;
                self.fallback.clear();
                self.temperature_at = None;
                self.temperature_supported = temperature_query_allowed(self.info.bus);
                self.thermometer = Thermometer::Property;
            }
            if self.temperature_supported
                && self
                    .temperature_at
                    .is_none_or(|t| t.elapsed() > TEMPERATURE_EVERY)
            {
                // The only request here that reaches the miniport driver:
                // leave a durable record before it when startup is traced.
                let health_log = self.health_log;
                self.temperature = crate::diagnostics::startup_query(
                    "hardware.disk-temperature",
                    u64::from(self.info.index),
                    0,
                    || {
                        read_temperature(
                            &mut self.thermometer,
                            health_log,
                            self.info.index,
                            raw,
                            &mut temperature,
                        )
                    },
                );
                self.temperature_supported = self.temperature.is_some();
                self.temperature_at = Some(Instant::now());
            }
            read(raw)
        });
        match result {
            Ok(now) => Ok(now),
            Err(code) => {
                if handle.suspended() || handle.removed() {
                    self.temperature = None;
                    self.temperature_at = None;
                    Err(None)
                } else {
                    if log_failure {
                        failure("disk.performance", self.info.index, code);
                    }
                    Err(Some(code))
                }
            }
        }
    }

    /// Samples one disk's physical counters, falling back to volume counters
    /// inside the physical device's read guard when the storage stack rejects
    /// `IOCTL_DISK_PERFORMANCE`.
    pub(super) fn sample_one(
        &mut self,
        mut primary: impl FnMut(HANDLE) -> Result<DISK_PERFORMANCE, u32>,
        mut volume: impl FnMut(u32, &str) -> Result<volumes::Reading, u32>,
        fallback_volumes: Option<&[String]>,
    ) -> worker::SampleOutput {
        let index = self.info.index;
        let mut fallback_result = None;
        let result = self.sample_with_power_result(
            |handle| {
                let res = primary(handle);
                if matches!(res, Err(1 | 5 | 13 | 50 | 87))
                    && let Some(paths) = fallback_volumes
                {
                    // The physical read guard covers every child volume query.
                    // Removal waits until these scoped handles have all closed.
                    fallback_result = Some(volumes::read_set(index, paths, &mut volume));
                }
                res
            },
            thermometer,
            false,
        );
        let mut output = worker::SampleOutput {
            active: None,
            read: None,
            write: None,
            response_ms: None,
            temperature: self.temperature.map(|t| t.0),
            temperature_warning: self.temperature.and_then(|t| t.1),
            performance_volumes: None,
            error: None,
        };
        match result {
            Ok(now) => {
                self.fallback.clear();
                if let Some(prev) = self.prev
                    && let Some(r) = rates(&prev, &now)
                {
                    output.apply(r);
                }
                self.prev = Some(now);
            }
            Err(primary_err) => {
                // Failure resets the baseline, so recovery never averages across
                // a missing interval or reports an old sample as current activity.
                self.prev = None;
                match fallback_result {
                    Some(Ok(readings)) => {
                        let reading = self.fallback.update(readings);
                        if !self.fallback_reported {
                            log::info!(target: "goodgood::disk", "disk performance compatibility path active; disk={}; volume_counters={}", index, reading.volumes.is_some());
                            self.fallback_reported = true;
                        }
                        output.performance_volumes = reading.volumes;
                        if let Some(r) = reading.rates {
                            output.apply(r);
                        }
                    }
                    Some(Err(code)) => {
                        self.fallback.clear();
                        failure("disk.performance.volume", index, code);
                        output.error = Some(code);
                    }
                    None => {
                        self.fallback.clear();
                        if let Some(code) = primary_err {
                            failure("disk.performance", index, code);
                            output.error = Some(code);
                        }
                    }
                }
            }
        }
        output
    }
}

enum DiskEvent {
    Volume(volume_probe::VolumeReply),
    Space(volume_space::SpaceReply),
    Worker {
        slot_id: u64,
        message: worker::WorkerMessage,
    },
}

trait TopologySource: Send {
    fn interfaces(&mut self) -> Option<Vec<discovery::InterfaceEntry>>;
    fn dos_physical_drives(&mut self) -> Vec<(u32, String)>;
    fn make_worker(&mut self, target: &worker::DiskTarget) -> Box<dyn worker::DiskWorkerOps>;
}

struct NativeTopology;

impl TopologySource for NativeTopology {
    fn interfaces(&mut self) -> Option<Vec<discovery::InterfaceEntry>> {
        discovery::enumerate_interfaces()
    }

    fn dos_physical_drives(&mut self) -> Vec<(u32, String)> {
        discovery::dos_physical_drives()
    }

    fn make_worker(&mut self, target: &worker::DiskTarget) -> Box<dyn worker::DiskWorkerOps> {
        Box::new(worker::NativeDiskOps::new(target.clone()))
    }
}

/// Non-blocking coordinator for physical disks and drive-letter mappings.
///
/// Discovery and sampling run on isolated per-disk workers and per-letter
/// volume probes so a stalled USB or SATA drive never stalls the sampler,
/// startup readiness, or healthy disks.
pub(crate) struct DiskTracker {
    event_tx: Sender<DiskEvent>,
    event_rx: Receiver<DiskEvent>,
    slots: Vec<worker::DiskSlot>,
    next_slot_id: u64,
    volumes: volume_probe::VolumeMapper,
    spaces: volume_space::SpaceTracker,
    topology: Box<dyn TopologySource>,
    created_at: Instant,
    reconciled_at: Instant,
    priming: bool,
    timings: Timings,
    live_workers: Arc<AtomicUsize>,
}

impl DiskTracker {
    pub fn new() -> Self {
        let timings = Timings::default();
        Self::with_sources(
            Box::new(NativeTopology),
            volume_probe::VolumeMapper::new(timings),
            timings,
        )
    }

    fn with_sources(
        topology: Box<dyn TopologySource>,
        volumes: volume_probe::VolumeMapper,
        timings: Timings,
    ) -> Self {
        let (event_tx, event_rx) = mpsc::channel();
        let now = Instant::now();
        let mut tracker = Self {
            event_tx,
            event_rx,
            slots: Vec::new(),
            next_slot_id: 1,
            volumes,
            spaces: volume_space::SpaceTracker::new(),
            topology,
            created_at: now,
            reconciled_at: now,
            priming: true,
            timings,
            live_workers: Arc::new(AtomicUsize::new(0)),
        };
        tracker.reconcile_interfaces(now);
        tracker
            .volumes
            .sync(now, false, &tracker.event_tx, DiskEvent::Volume);
        tracker
    }

    fn spawn_slot(&mut self, target: worker::DiskTarget) {
        let id = self.next_slot_id;
        self.next_slot_id = self.next_slot_id.wrapping_add(1);
        let Some(permit) = WorkerPermit::try_acquire(&self.live_workers, self.timings.max_workers)
        else {
            crate::diagnostics::warn(
                "disk.worker",
                format!(
                    "stage=spawn; active={}; {}",
                    self.live_workers.load(Ordering::Acquire),
                    "worker limit reached"
                ),
            );
            return;
        };
        let ops = self.topology.make_worker(&target);
        match worker::DiskSlot::spawn(
            id,
            target,
            ops,
            self.event_tx.clone(),
            |slot_id, message| DiskEvent::Worker { slot_id, message },
            self.timings,
            permit,
        ) {
            Ok(slot) => self.slots.push(slot),
            Err(error) => {
                crate::diagnostics::warn("disk.worker", crate::diagnostics::io(&error));
            }
        }
    }

    fn drain_events(&mut self) {
        while let Ok(event) = self.event_rx.try_recv() {
            self.apply_event(event);
        }
    }

    fn apply_event(&mut self, event: DiskEvent) -> Option<u64> {
        match event {
            DiskEvent::Volume(reply) => {
                self.volumes.apply(reply);
                None
            }
            DiskEvent::Space(reply) => {
                self.spaces.apply(reply);
                None
            }
            DiskEvent::Worker { slot_id, message } => {
                let slot = self.slots.iter_mut().find(|s| s.id == slot_id)?;
                match message {
                    worker::WorkerMessage::Init(reply) => slot.apply_init(reply),
                    worker::WorkerMessage::Describe(reply) => slot.apply_describe(reply),
                    worker::WorkerMessage::Sample(reply) => slot.apply_sample(reply),
                }
                Some(slot_id)
            }
        }
    }

    fn retire_removed(&mut self, now: Instant) {
        let before = self.slots.len();
        self.slots.retain(|slot| !slot.removed());
        if self.slots.len() != before {
            // Finish removal before the next regular zero-I/O reconciliation.
            self.reconciled_at = now;
        }
    }

    /// Discards the previous performance counter baselines so the first
    /// sample after Modern Standby has no rate averaged across the sleep.
    pub fn reset_baselines(&mut self) {
        for slot in &mut self.slots {
            slot.reset_baseline();
        }
    }

    /// Zero-I/O SetupDi + `QueryDosDeviceW` reconciliation: spawns workers only
    /// for newly arrived interfaces or genuine non-PnP legacy drives.
    fn reconcile_interfaces(&mut self, now: Instant) {
        if let Some(entries) = self.topology.interfaces() {
            let live_keys: HashSet<String> = entries.iter().map(|e| e.key.clone()).collect();
            self.slots.retain(|slot| match &slot.target {
                worker::DiskTarget::Interface { key, .. } => {
                    live_keys.contains(key) || slot.suspended()
                }
                worker::DiskTarget::Legacy { .. } => true,
            });
            for entry in entries {
                if self.slots.iter().any(|s| s.key == entry.key) {
                    continue;
                }
                self.spawn_slot(worker::DiskTarget::Interface {
                    key: entry.key,
                    path: entry.path,
                });
            }
        }
        // During cold-start priming, defer legacy probing until SetupDi workers
        // resolve their indices (or init_budget expires) so pigeonhole matching
        // does not double-probe SetupDi disks when a legacy drive also exists.
        if !self.priming {
            self.reconcile_legacy();
        }
        self.reconciled_at = now;
    }

    /// Spawns legacy `PhysicalDriveN` workers only when `\GLOBAL??` exposes
    /// more unclaimed drives than SetupDi interfaces still awaiting an index
    /// (pigeonhole rule: prevents double-probing a stalled SetupDi disk when no
    /// legacy drive is present; if a legacy drive does coexist with a hung
    /// SetupDi disk, all unclaimed drives are probed and the SetupDi entry
    /// replaces any duplicate once resolved).
    fn reconcile_legacy(&mut self) {
        let dos_drives = self.topology.dos_physical_drives();
        let dos_map: HashMap<u32, String> = dos_drives.iter().cloned().collect();
        let setupdi_indices: HashSet<u32> = self
            .slots
            .iter()
            .filter(|s| matches!(s.target, worker::DiskTarget::Interface { .. }))
            .filter_map(|s| s.index)
            .collect();
        let mut replaced_legacy = Vec::new();
        self.slots.retain(|slot| match &slot.target {
            worker::DiskTarget::Legacy { index, dos_target } => {
                if setupdi_indices.contains(index) {
                    return false;
                }
                if slot.suspended() {
                    return true;
                }
                match dos_map.get(index) {
                    Some(current) if current == dos_target => true,
                    Some(current) => {
                        replaced_legacy.push((*index, current.clone()));
                        false
                    }
                    None => false,
                }
            }
            worker::DiskTarget::Interface { .. } => true,
        });
        for (index, dos_target) in replaced_legacy {
            self.spawn_slot(worker::DiskTarget::Legacy { index, dos_target });
        }
        let claimed: HashSet<u32> = self.slots.iter().filter_map(|s| s.index).collect();
        let unresolved_interfaces = self
            .slots
            .iter()
            .filter(|s| matches!(s.target, worker::DiskTarget::Interface { .. }) && s.unresolved())
            .count();
        let unclaimed: Vec<(u32, String)> = dos_drives
            .into_iter()
            .filter(|(index, _)| !claimed.contains(index))
            .collect();
        if unclaimed.len() > unresolved_interfaces {
            for (index, dos_target) in unclaimed {
                self.spawn_slot(worker::DiskTarget::Legacy { index, dos_target });
            }
        }
    }

    fn sync_volumes_and_log(&mut self) {
        let vol_map = self.volumes.volumes().clone();
        for slot in &mut self.slots {
            if let Some(index) = slot.index {
                let vols = vol_map.get(&index).map_or(&[][..], Vec::as_slice);
                slot.sync_volumes(vols);
            }
            if !slot.logged
                && let Some(info) = slot.info.as_deref()
                && !no_media(info, slot.geometry_error)
                && matches!(info.bus, "raid" | "scsi" | "sas")
            {
                // Answers "why is there no temperature" for an internal drive.
                log::info!(target: "goodgood::disk", "disk temperature is not queried on this bus; disk={}; bus={}", info.index, info.bus);
                slot.logged = true;
            }
        }
    }

    pub fn sample(&mut self) -> Vec<DiskStats> {
        let poll_started = Instant::now();
        self.drain_events();
        self.retire_removed(poll_started);
        let paused = self.slots.iter().any(worker::DiskSlot::suspended);
        if !paused {
            self.volumes
                .sync(poll_started, false, &self.event_tx, DiskEvent::Volume);
            let letters: Vec<String> = self.volumes.volumes().values().flatten().cloned().collect();
            self.spaces.sync(
                poll_started,
                &letters,
                false,
                &self.event_tx,
                DiskEvent::Space,
            );
            if poll_started.saturating_duration_since(self.reconciled_at)
                >= self.timings.topology_reconcile_every
            {
                self.reconcile_interfaces(poll_started);
            }
        }

        let was_priming = self.priming;
        let init_deadline = (self.created_at + self.timings.init_budget)
            .max(poll_started + self.timings.sample_budget);
        if self.priming {
            let mut legacy_checked = false;
            loop {
                let init_pending = self
                    .slots
                    .iter()
                    .filter(|s| s.state == worker::SlotPhase::InitInFlight)
                    .count();
                if init_pending == 0 && !legacy_checked && !paused {
                    legacy_checked = true;
                    self.reconcile_legacy();
                    if self
                        .slots
                        .iter()
                        .any(|s| s.state == worker::SlotPhase::InitInFlight)
                    {
                        continue;
                    }
                }
                let vol_pending = self.volumes.pending_initial();
                if init_pending == 0 && vol_pending == 0 {
                    break;
                }
                let Some(rem) = init_deadline.checked_duration_since(Instant::now()) else {
                    break;
                };
                match self.event_rx.recv_timeout(rem) {
                    Ok(event) => {
                        self.apply_event(event);
                    }
                    Err(RecvTimeoutError::Timeout | RecvTimeoutError::Disconnected) => break,
                }
            }
            let mut delayed_disks = 0usize;
            for slot in &mut self.slots {
                if slot.state == worker::SlotPhase::InitInFlight {
                    slot.state = worker::SlotPhase::InitDelayed;
                    delayed_disks += 1;
                }
            }
            if delayed_disks > 0 {
                crate::diagnostics::warn(
                    "disk.init",
                    format!(
                        "pending={delayed_disks}; continuing asynchronously; budget_ms={}",
                        self.timings.init_budget.as_millis()
                    ),
                );
            }
            if !legacy_checked && !paused {
                self.reconcile_legacy();
            }
            let delayed_vols = self.volumes.pending_initial();
            if delayed_vols > 0 {
                crate::diagnostics::warn(
                    "disk.volume",
                    format!(
                        "pending={delayed_vols}; continuing asynchronously; budget_ms={}",
                        self.timings.init_budget.as_millis()
                    ),
                );
            }
            self.priming = false;
        }

        self.retire_removed(Instant::now());
        let paused = self.slots.iter().any(worker::DiskSlot::suspended);
        self.sync_volumes_and_log();

        let exclusive =
            volumes::exclusive_paths(self.slots.iter().filter_map(|s| s.info.as_deref()));
        let dispatch_at = Instant::now();
        let mut waiting: HashMap<u64, &'static str> = HashMap::new();
        for slot in &mut self.slots {
            if slot.suspended() || slot.removed() || slot.backoff.active(dispatch_at) {
                continue;
            }
            match slot.state {
                worker::SlotPhase::InitFailed => {
                    if !paused
                        && slot.next_retry.is_none_or(|t| dispatch_at >= t)
                        && slot.dispatch(worker::WorkerCommand::RefreshDescribe)
                    {
                        waiting.insert(slot.id, "disk.describe");
                    }
                }
                worker::SlotPhase::Idle => {
                    if slot.needs_describe {
                        if !paused
                            && slot.next_retry.is_none_or(|t| dispatch_at >= t)
                            && slot.dispatch(worker::WorkerCommand::RefreshDescribe)
                        {
                            waiting.insert(slot.id, "disk.describe");
                        }
                    } else if !slot
                        .info
                        .as_deref()
                        .is_some_and(|i| no_media(i, slot.geometry_error))
                    {
                        let arm = dispatch_at.saturating_duration_since(slot.last_armed_at)
                            >= self.timings.temperature_rearm_every;
                        if arm {
                            slot.last_armed_at = dispatch_at;
                        }
                        let fallback_volumes =
                            slot.index.and_then(|index| exclusive.get(&index).cloned());
                        if slot.dispatch_sample(fallback_volumes, arm) {
                            waiting.insert(slot.id, "disk.sample");
                        }
                    }
                }
                worker::SlotPhase::InitInFlight
                | worker::SlotPhase::InitDelayed
                | worker::SlotPhase::InFlight
                | worker::SlotPhase::Delayed
                | worker::SlotPhase::Stopped => {}
            }
        }

        if !waiting.is_empty() {
            let sample_deadline = if was_priming {
                init_deadline.max(dispatch_at + self.timings.sample_budget)
            } else {
                dispatch_at + self.timings.sample_budget
            };
            let wait_budget = sample_deadline.saturating_duration_since(dispatch_at);
            while !waiting.is_empty() {
                let Some(rem) = sample_deadline.checked_duration_since(Instant::now()) else {
                    break;
                };
                match self.event_rx.recv_timeout(rem) {
                    Ok(event) => {
                        if let Some(done) = self.apply_event(event) {
                            waiting.remove(&done);
                        }
                    }
                    Err(RecvTimeoutError::Timeout | RecvTimeoutError::Disconnected) => break,
                }
            }
            for slot in &mut self.slots {
                if let Some(&event) = waiting.get(&slot.id) {
                    slot.state = match slot.state {
                        worker::SlotPhase::InitInFlight => worker::SlotPhase::InitDelayed,
                        worker::SlotPhase::InFlight => worker::SlotPhase::Delayed,
                        other => other,
                    };
                    if !slot.delay_logged {
                        let disk = slot
                            .index
                            .map_or_else(|| "unknown".into(), |i| i.to_string());
                        crate::diagnostics::warn(
                            event,
                            format!(
                                "disk={disk}; continuing asynchronously; budget_ms={}",
                                wait_budget.as_millis()
                            ),
                        );
                        slot.delay_logged = true;
                    }
                }
            }
        }

        self.sync_volumes_and_log();
        let now = Instant::now();
        let mut by_index: HashMap<u32, (bool, DiskStats)> = HashMap::new();
        for slot in &self.slots {
            let Some(stats) = slot.snapshot(now) else {
                continue;
            };
            let index = stats.info.index;
            let preferred = matches!(slot.target, worker::DiskTarget::Interface { .. });
            match by_index.get(&index) {
                Some((true, _)) if !preferred => {}
                _ => {
                    by_index.insert(index, (preferred, stats));
                }
            }
        }
        // Preserve volume-only disks when opening the physical device fails.
        let volumes: Vec<(u32, Vec<String>)> = self
            .volumes
            .volumes()
            .iter()
            .map(|(&index, vols)| (index, vols.clone()))
            .collect();
        for (index, vols) in volumes {
            if by_index.contains_key(&index) || index > 4095 || vols.is_empty() {
                continue;
            }
            let info = Arc::new(DiskInfo {
                index,
                model: String::new(),
                size: 0,
                bus: "other",
                ssd: None,
                removable: false,
                volumes: vols,
            });
            by_index.insert(index, (false, worker::empty_stats(info)));
        }
        let mut out: Vec<DiskStats> = by_index.into_values().map(|(_, s)| s).collect();
        for stats in &mut out {
            stats.volume_spaces = self.spaces.spaces_for(&stats.info.volumes);
        }
        out.sort_by_key(|d| d.info.index);
        out
    }
}

#[derive(Clone, Copy)]
struct Rates {
    active: Option<f32>,
    read: u64,
    write: u64,
    io_time: f64,
    transfers: u64,
}

impl DiskStats {
    #[cfg(test)]
    fn apply(&mut self, rates: Rates) {
        self.active = rates.active;
        self.read = Some(rates.read);
        self.write = Some(rates.write);
        self.response_ms = Some(if rates.transfers == 0 {
            0.
        } else {
            (rates.io_time / rates.transfers as f64 / 10_000.) as f32
        });
    }
}

fn rates(previous: &DISK_PERFORMANCE, now: &DISK_PERFORMANCE) -> Option<Rates> {
    if !valid_performance(previous)
        || !valid_performance(now)
        || previous.StorageDeviceNumber != now.StorageDeviceNumber
        || previous.StorageManagerName != now.StorageManagerName
        || now.QueryTime <= previous.QueryTime
        || now.BytesRead < previous.BytesRead
        || now.BytesWritten < previous.BytesWritten
        || now.IdleTime < previous.IdleTime
        || now.ReadTime < previous.ReadTime
        || now.WriteTime < previous.WriteTime
    {
        return None;
    }
    let elapsed = (now.QueryTime - previous.QueryTime) as f64;
    let rate = |bytes: i64| {
        let value = bytes as f64 * 1e7 / elapsed;
        (value.is_finite() && value >= 0. && value < u64::MAX as f64).then_some(value as u64)
    };
    Some(Rates {
        active: Some(
            ((1. - (now.IdleTime - previous.IdleTime) as f64 / elapsed) * 100.).clamp(0., 100.)
                as f32,
        ),
        read: rate(now.BytesRead - previous.BytesRead)?,
        write: rate(now.BytesWritten - previous.BytesWritten)?,
        io_time: (now.ReadTime - previous.ReadTime) as f64
            + (now.WriteTime - previous.WriteTime) as f64,
        transfers: u64::from(now.ReadCount.wrapping_sub(previous.ReadCount))
            + u64::from(now.WriteCount.wrapping_sub(previous.WriteCount)),
    })
}

fn unknown_disk(index: u32, volumes: Vec<String>) -> DiskInfo {
    DiskInfo {
        index,
        model: String::new(),
        size: 0,
        bus: "other",
        ssd: None,
        removable: false,
        volumes,
    }
}

fn no_media(info: &DiskInfo, geometry_error: Option<u32>) -> bool {
    info.size == 0
        && info.volumes.is_empty()
        && (geometry_error == Some(1112) || (info.removable && geometry_error == Some(21)))
}

fn native_code(error: windows::core::Error) -> u32 {
    let code = error.code().0 as u32;
    if code >> 16 == 0x8007 {
        code & 0xffff
    } else {
        code
    }
}

fn failure(stage: &'static str, index: u32, code: u32) {
    crate::diagnostics::warn(
        stage,
        format!("disk={index}; {}", crate::diagnostics::code(code)),
    );
}

fn ioctl(
    handle: HANDLE,
    code: u32,
    input: Option<&[u8]>,
    out: &mut AlignedBuf,
) -> Result<u32, u32> {
    let mut returned = 0u32;
    unsafe {
        DeviceIoControl(
            handle,
            code,
            input.map(|i| i.as_ptr().cast()),
            input.map_or(0, |i| i.len() as u32),
            Some(out.as_mut_ptr()),
            out.len() as u32,
            Some(&mut returned),
            None,
        )
    }
    .map_err(native_code)
    .map(|_| returned)
}

fn performance(handle: HANDLE) -> Result<DISK_PERFORMANCE, u32> {
    let mut buf = AlignedBuf::with_capacity(std::mem::size_of::<DISK_PERFORMANCE>());
    let returned = ioctl(handle, IOCTL_DISK_PERFORMANCE, None, &mut buf)?;
    if returned as usize != std::mem::size_of::<DISK_PERFORMANCE>() {
        return Err(13);
    }
    let value = unsafe { std::ptr::read(buf.as_ptr() as *const DISK_PERFORMANCE) };
    if !valid_performance(&value) {
        return Err(13);
    }
    Ok(value)
}

fn valid_performance(value: &DISK_PERFORMANCE) -> bool {
    value.QueryTime > 0
        && value.BytesRead >= 0
        && value.BytesWritten >= 0
        && value.IdleTime >= 0
        && value.ReadTime >= 0
        && value.WriteTime >= 0
}

fn query_property(
    handle: HANDLE,
    id: windows::Win32::System::Ioctl::STORAGE_PROPERTY_ID,
) -> Result<(AlignedBuf, usize), u32> {
    let query = STORAGE_PROPERTY_QUERY {
        PropertyId: id,
        QueryType: PropertyStandardQuery,
        AdditionalParameters: [0],
    };
    let input = unsafe {
        std::slice::from_raw_parts(
            (&query as *const STORAGE_PROPERTY_QUERY).cast::<u8>(),
            std::mem::size_of::<STORAGE_PROPERTY_QUERY>(),
        )
    };
    let mut buf = AlignedBuf::with_capacity(1024);
    let returned = ioctl(handle, IOCTL_STORAGE_QUERY_PROPERTY, Some(input), &mut buf)? as usize;
    if returned > buf.len() {
        return Err(13);
    }
    Ok((buf, returned))
}

/// The drive's composite temperature and warning threshold (°C).
fn temperature(handle: HANDLE) -> Reading {
    let (buf, returned) = query_property(handle, StorageDeviceTemperatureProperty).map_err(Some)?;
    if returned < std::mem::size_of::<STORAGE_TEMPERATURE_DATA_DESCRIPTOR>() {
        return Err(None);
    }
    // SAFETY: the buffer holds the descriptor the IOCTL wrote (1 KB, aligned).
    let d = unsafe { &*(buf.as_ptr() as *const STORAGE_TEMPERATURE_DATA_DESCRIPTOR) };
    if d.InfoCount == 0 {
        return Err(None);
    }
    plausible(
        i32::from(d.TemperatureInfo[0].Temperature),
        Some(i32::from(d.WarningTemperature)),
    )
}

/// The reading of a disk's thermometer.
fn thermometer(handle: HANDLE, thermometer: &mut Thermometer) -> Reading {
    match thermometer {
        Thermometer::Property => temperature(handle),
        Thermometer::HealthLog(log) => log
            .read(handle)
            .and_then(|(celsius, warning)| plausible(celsius, warning)),
    }
}

fn describe(handle: HANDLE, index: u32, mut volumes: Vec<String>) -> (DiskInfo, Option<u32>) {
    volumes.sort();
    let mut info = DiskInfo {
        index,
        model: String::new(),
        size: 0,
        bus: "other",
        ssd: None,
        removable: false,
        volumes,
    };

    if let Ok((buf, returned)) = query_property(handle, StorageDeviceProperty)
        .and_then(|(buf, returned)| {
            if returned >= std::mem::offset_of!(STORAGE_DEVICE_DESCRIPTOR, RawDeviceProperties) {
                Ok((buf, returned))
            } else {
                Err(13)
            }
        })
        .inspect_err(|code| failure("disk.identity", index, *code))
    {
        let desc = unsafe { &*(buf.as_ptr() as *const STORAGE_DEVICE_DESCRIPTOR) };
        let raw = unsafe { std::slice::from_raw_parts(buf.as_ptr(), returned) };
        let string_at = |offset: u32| -> String {
            let o = offset as usize;
            if o == 0 || o >= raw.len() {
                return String::new();
            }
            let end = raw[o..]
                .iter()
                .position(|&b| b == 0)
                .map_or(raw.len(), |p| o + p);
            String::from_utf8_lossy(&raw[o..end]).trim().to_owned()
        };
        let vendor = string_at(desc.VendorIdOffset);
        let product = string_at(desc.ProductIdOffset);
        let model = if vendor.is_empty() || product.starts_with(&vendor) {
            product
        } else {
            format!("{vendor} {product}")
        };
        if !model.is_empty() {
            info.model = model;
        }
        info.removable = desc.RemovableMedia;
        info.bus = bus_name(desc.BusType.0 as u32);
    }

    if let Ok((buf, returned)) = query_property(handle, StorageDeviceSeekPenaltyProperty)
        && returned >= std::mem::size_of::<DEVICE_SEEK_PENALTY_DESCRIPTOR>()
    {
        let desc = unsafe { &*(buf.as_ptr() as *const DEVICE_SEEK_PENALTY_DESCRIPTOR) };
        info.ssd = Some(!desc.IncursSeekPenalty);
    }
    if info.bus == "nvme" {
        info.ssd = Some(true);
    }

    let mut geo = AlignedBuf::with_capacity(256);
    let geometry =
        ioctl(handle, IOCTL_DISK_GET_DRIVE_GEOMETRY_EX, None, &mut geo).and_then(|returned| {
            if (returned as usize) < std::mem::offset_of!(DISK_GEOMETRY_EX, DiskSize) + 8 {
                return Err(13);
            }
            Ok(())
        });
    if geometry.is_ok() {
        let g = unsafe { &*(geo.as_ptr() as *const DISK_GEOMETRY_EX) };
        info.size = g.DiskSize.max(0) as u64;
    } else if let Err(code) = geometry
        && !no_media(&info, Some(code))
    {
        failure("disk.geometry", index, code);
    }
    (info, geometry.err())
}

fn volume_disks(handle: HANDLE) -> Result<Vec<u32>, u32> {
    let mut buf = AlignedBuf::with_capacity(512);
    let returned = ioctl(handle, IOCTL_VOLUME_GET_VOLUME_DISK_EXTENTS, None, &mut buf)? as usize;
    let offset = std::mem::offset_of!(VOLUME_DISK_EXTENTS, Extents);
    if returned < offset || returned > buf.len() {
        return Err(13);
    }
    let ext = unsafe { &*(buf.as_ptr() as *const VOLUME_DISK_EXTENTS) };
    let count = ext.NumberOfDiskExtents as usize;
    let available = (returned - offset) / std::mem::size_of_val(&ext.Extents[0]);
    if count == 0 || count > available {
        return Err(13);
    }
    let extents = unsafe { std::slice::from_raw_parts(ext.Extents.as_ptr(), count) };
    let mut disks: Vec<_> = extents.iter().map(|extent| extent.DiskNumber).collect();
    disks.sort_unstable();
    disks.dedup();
    Ok(disks)
}

pub(crate) use volume_probe::volume_map_bounded;
