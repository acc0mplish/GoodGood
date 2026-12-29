use super::*;
use crate::util::wide;
use std::cell::RefCell;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicUsize, Ordering},
    mpsc,
};
use windows::Win32::Foundation::HANDLE;
use windows::core::PCWSTR;

pub(super) struct FileFixture {
    pub(super) path: std::path::PathBuf,
}
impl FileFixture {
    pub(super) fn new() -> Self {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let next = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "goodgood-disk-removal-{}-{next}.tmp",
            std::process::id()
        ));
        use std::io::Write;
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
            .unwrap();
        file.write_all(b"disk handle fixture").unwrap();
        Self { path }
    }
}
impl Drop for FileFixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
        let _ = std::fs::remove_file(self.path.with_extension("moved"));
    }
}

fn disk(index: u32) -> Disk {
    Disk {
        handle: None,
        generation: 0,
        info: Arc::new(DiskInfo {
            index,
            model: format!("Disk {index}"),
            size: 1024,
            bus: "nvme",
            ssd: Some(true),
            removable: false,
            volumes: vec![],
        }),
        prev: None,
        fallback: volumes::Counters::default(),
        fallback_reported: false,
        temperature: Some((37., None)),
        temperature_at: None,
        temperature_supported: true,
        thermometer: Thermometer::Property,
        health_log: false,
    }
}
pub(super) fn counters(second: i64, bytes: i64) -> DISK_PERFORMANCE {
    DISK_PERFORMANCE {
        QueryTime: second * 10_000_000,
        IdleTime: second * 5_000_000,
        BytesRead: bytes,
        BytesWritten: bytes * 2,
        ReadCount: second as u32,
        WriteCount: second as u32,
        ..Default::default()
    }
}

struct SyncDisks {
    disks: Vec<Disk>,
}

impl SyncDisks {
    fn collect_with_fallback(
        &mut self,
        mut primary: impl FnMut(HANDLE) -> Result<DISK_PERFORMANCE, u32>,
        mut volume: impl FnMut(u32, &str) -> Result<volumes::Reading, u32>,
    ) -> Vec<DiskStats> {
        let paths = volumes::exclusive_paths(self.disks.iter().map(|disk| &*disk.info));
        self.disks
            .iter_mut()
            .map(|d| {
                let index = d.info.index;
                let fallback_volumes = paths.get(&index).map(Vec::as_slice);
                d.sample_one(&mut primary, &mut volume, fallback_volumes)
                    .into_stats(d.info.clone())
            })
            .collect()
    }

    fn collect(
        &mut self,
        mut read: impl FnMut(&mut Disk) -> Option<DISK_PERFORMANCE>,
    ) -> Vec<DiskStats> {
        self.disks
            .iter_mut()
            .map(|d| {
                let now = read(d);
                let mut stats = DiskStats {
                    info: d.info.clone(),
                    active: None,
                    read: None,
                    write: None,
                    response_ms: None,
                    temperature: d.temperature.map(|t| t.0),
                    temperature_warning: d.temperature.and_then(|t| t.1),
                    performance_volumes: None,
                    volume_spaces: Vec::new(),
                };
                if let (Some(prev), Some(now)) = (d.prev, now)
                    && let Some(rates) = rates(&prev, &now)
                {
                    stats.apply(rates);
                }
                d.prev = now;
                stats
            })
            .collect()
    }
}

#[test]
fn invalid_function_uses_volume_counters_and_preserves_primary_recovery() {
    let file = FileFixture::new();
    let mut d = disk(0);
    Arc::make_mut(&mut d.info).volumes = vec!["E:".into()];
    d.handle = Some(DeviceHandle::fixture(&file.path));
    d.temperature_supported = false;
    let mut tracker = SyncDisks { disks: vec![d] };
    let volume = |second, bytes| {
        let mut value = counters(second, bytes);
        value
            .StorageManagerName
            .copy_from_slice(&wide("VOLMGR  ")[..8]);
        value.StorageDeviceNumber = 6;
        volumes::Reading::Volume(value)
    };
    assert!(
        tracker.collect_with_fallback(|_| Err(1), |_, _| Ok(volume(1, 100)))[0]
            .read
            .is_none()
    );
    let next = tracker.collect_with_fallback(
        |_| Err(1),
        |index, path| {
            assert_eq!((index, path), (0, "E:"));
            Ok(volume(2, 300))
        },
    );
    assert_eq!(next[0].read, Some(200));
    assert_eq!(next[0].write, Some(400));
    assert_eq!(next[0].active, Some(50.));
    assert_eq!(next[0].temperature, Some(37.));
    assert_eq!(
        next[0].performance_volumes.as_deref(),
        Some(["E:".into()].as_slice())
    );
    let recovered = tracker.collect_with_fallback(
        |_| Ok(counters(3, 500)),
        |_, _| panic!("healthy device needs no fallback"),
    );
    assert!(recovered[0].read.is_none());
    assert!(recovered[0].performance_volumes.is_none());
    assert_eq!(
        tracker.collect_with_fallback(|_| Ok(counters(4, 900)), |_, _| unreachable!())[0].read,
        Some(400)
    );
}

#[test]
fn removal_and_volume_failures_do_not_read_other_sources_or_reuse_old_rates() {
    use windows::Win32::Devices::DeviceAndDriverInstallation::CM_NOTIFY_ACTION_DEVICEQUERYREMOVE;
    let file = FileFixture::new();
    let mut d = disk(0);
    Arc::make_mut(&mut d.info).volumes = vec!["E:".into()];
    d.handle = Some(DeviceHandle::fixture(&file.path));
    let mut tracker = SyncDisks { disks: vec![d] };
    let missing = tracker.collect_with_fallback(|_| Err(1), |_, _| Err(1));
    assert!(missing[0].read.is_none());
    assert!(missing[0].active.is_none());
    tracker.disks[0]
        .handle
        .as_ref()
        .unwrap()
        .notify(CM_NOTIFY_ACTION_DEVICEQUERYREMOVE);
    assert!(
        tracker.collect_with_fallback(
            |_| panic!("read during removal"),
            |_, _| panic!("fallback during removal")
        )[0]
        .read
        .is_none()
    );
}
#[test]
fn unsupported_performance_keeps_both_disks_and_independent_temperature() {
    let mut tracker = SyncDisks {
        disks: vec![disk(0), disk(1)],
    };
    tracker.collect(|d| (d.info.index == 1).then(|| counters(1, 100)));
    let readings = tracker.collect(|d| (d.info.index == 1).then(|| counters(2, 300)));
    assert_eq!(
        readings.iter().map(|d| d.info.index).collect::<Vec<_>>(),
        [0, 1]
    );
    assert!(
        readings[0].active.is_none()
            && readings[0].read.is_none()
            && readings[0].response_ms.is_none()
    );
    assert_eq!(readings[0].temperature, Some(37.));
    assert_eq!(readings[1].active, Some(50.));
    assert_eq!(readings[1].read, Some(200));
    let json = serde_json::to_value(&readings).unwrap();
    assert!(json[0]["active"].is_null());
    assert_eq!(json[0]["info"]["size"], 1024);
}
#[test]
fn a_counter_outage_or_reset_reprimes_without_cross_gap_rates() {
    let mut tracker = SyncDisks {
        disks: vec![disk(0)],
    };
    assert_eq!(tracker.collect(|_| Some(counters(1, 100)))[0].read, None);
    assert_eq!(
        tracker.collect(|_| Some(counters(2, 300)))[0].read,
        Some(200)
    );
    assert_eq!(tracker.collect(|_| None)[0].read, None);
    assert_eq!(tracker.collect(|_| Some(counters(10, 10000)))[0].read, None);
    assert_eq!(
        tracker.collect(|_| Some(counters(11, 10100)))[0].read,
        Some(100)
    );
    assert_eq!(tracker.collect(|_| Some(counters(12, 10)))[0].read, None);
    assert_eq!(tracker.collect(|_| Some(counters(13, 10)))[0].read, Some(0));
}

#[test]
fn removal_and_cancellation_between_samples_reset_the_rate_baseline() {
    use windows::Win32::Devices::DeviceAndDriverInstallation::{
        CM_NOTIFY_ACTION_DEVICEQUERYREMOVE, CM_NOTIFY_ACTION_DEVICEQUERYREMOVEFAILED,
    };
    let file = FileFixture::new();
    let mut d = disk(42);
    d.handle = Some(DeviceHandle::fixture(&file.path));
    let mut tracker = SyncDisks { disks: vec![d] };
    tracker.collect(|d| d.sample_with(|_| Ok(counters(1, 100))));
    let handle = tracker.disks[0].handle.as_ref().unwrap();
    handle.notify(CM_NOTIFY_ACTION_DEVICEQUERYREMOVE);
    handle.notify(CM_NOTIFY_ACTION_DEVICEQUERYREMOVEFAILED);
    let resumed = tracker.collect(|d| d.sample_with(|_| Ok(counters(9, 900))));
    assert!(resumed[0].read.is_none());
    let next = tracker.collect(|d| d.sample_with(|_| Ok(counters(10, 1100))));
    assert_eq!(next[0].read, Some(200));
}

type WorkerFactory = Box<dyn FnMut(&worker::DiskTarget) -> Box<dyn worker::DiskWorkerOps> + Send>;

struct FakeTopology {
    interfaces: Arc<Mutex<Vec<discovery::InterfaceEntry>>>,
    dos: Arc<Mutex<Vec<(u32, String)>>>,
    scans: Arc<AtomicUsize>,
    factory: WorkerFactory,
}

impl TopologySource for FakeTopology {
    fn interfaces(&mut self) -> Option<Vec<discovery::InterfaceEntry>> {
        self.scans.fetch_add(1, Ordering::SeqCst);
        Some(self.interfaces.lock().unwrap().clone())
    }

    fn dos_physical_drives(&mut self) -> Vec<(u32, String)> {
        self.dos.lock().unwrap().clone()
    }

    fn make_worker(&mut self, target: &worker::DiskTarget) -> Box<dyn worker::DiskWorkerOps> {
        (self.factory)(target)
    }
}

struct MockOps {
    info: DiskInfo,
    phase: Option<access::PhaseWatch>,
    init_gate: Option<mpsc::Receiver<Option<u32>>>,
    init_outcome: Option<worker::InitOutcome>,
    describe_outcomes: Option<mpsc::Receiver<worker::DescribeOutcome>>,
    sample_gate: Option<mpsc::Receiver<Option<u32>>>,
    sample_count: Arc<AtomicUsize>,
    baseline_resets: Arc<AtomicUsize>,
    exit: Option<mpsc::Sender<()>>,
}

impl MockOps {
    fn simple(info: DiskInfo) -> Self {
        Self {
            info,
            phase: None,
            init_gate: None,
            init_outcome: None,
            describe_outcomes: None,
            sample_gate: None,
            sample_count: Arc::new(AtomicUsize::new(0)),
            baseline_resets: Arc::new(AtomicUsize::new(0)),
            exit: None,
        }
    }

    fn with_phase(mut self, phase: access::PhaseWatch) -> Self {
        self.phase = Some(phase);
        self
    }
}

impl Drop for MockOps {
    fn drop(&mut self) {
        if let Some(exit) = &self.exit {
            let _ = exit.send(());
        }
    }
}

impl worker::DiskWorkerOps for MockOps {
    fn init(&mut self) -> worker::InitOutcome {
        let mut geometry_error = None;
        if let Some(gate) = self.init_gate.take() {
            geometry_error = gate.recv().ok().flatten();
        }
        if let Some(outcome) = self.init_outcome.take() {
            return outcome;
        }
        worker::InitOutcome::Ready(worker::InitSuccess {
            index: self.info.index,
            info: self.info.clone(),
            geometry_error,
            phase: self.phase.clone(),
        })
    }

    fn refresh_describe(&mut self) -> worker::DescribeOutcome {
        if let Some(rx) = &self.describe_outcomes
            && let Ok(outcome) = rx.recv()
        {
            if let worker::DescribeOutcome::Updated { ref info, .. } = outcome {
                self.info = info.clone();
            }
            return outcome;
        }
        worker::DescribeOutcome::Updated {
            info: self.info.clone(),
            geometry_error: None,
        }
    }

    fn sample(
        &mut self,
        _fallback_volumes: Option<&[String]>,
        _arm_temperature: bool,
    ) -> worker::SampleOutput {
        let n = self.sample_count.fetch_add(1, Ordering::SeqCst) + 1;
        if let Some(gate) = &self.sample_gate
            && let Ok(Some(err)) = gate.recv()
        {
            return worker::SampleOutput {
                active: Some(10.0),
                read: Some(n as u64 * 1024),
                write: Some(n as u64 * 512),
                response_ms: Some(0.5),
                temperature: Some(40.0),
                temperature_warning: Some(45.0),
                performance_volumes: Some(vec!["C:".into()]),
                error: Some(err),
            };
        }
        worker::SampleOutput {
            active: Some(10.0),
            read: Some(n as u64 * 1024),
            write: Some(n as u64 * 512),
            response_ms: Some(0.5),
            temperature: Some(40.0),
            temperature_warning: None,
            performance_volumes: None,
            error: None,
        }
    }

    fn reset_baseline(&mut self) {
        self.baseline_resets.fetch_add(1, Ordering::SeqCst);
    }
}

fn fast_timings() -> Timings {
    Timings {
        init_budget: Duration::from_millis(120),
        sample_budget: Duration::from_millis(60),
        stale_after: Duration::from_millis(500),
        slow_stall_threshold: Duration::from_millis(150),
        fast_retry_after: Duration::from_millis(60),
        settled_refresh_after: Duration::from_secs(60),
        topology_reconcile_every: Duration::from_secs(60),
        temperature_rearm_every: Duration::from_secs(60),
        backoff_steps: [
            Duration::from_millis(100),
            Duration::from_millis(200),
            Duration::from_millis(400),
        ],
        max_workers: 64,
    }
}

fn empty_volumes(timings: Timings) -> volume_probe::VolumeMapper {
    volume_probe::VolumeMapper::with_backends(
        timings,
        Box::new(|| std::array::from_fn(|_| None)),
        Arc::new(|_| volume_probe::LetterOutcome::NotLocal),
    )
}

fn single_interface_entries(index: u32) -> Vec<discovery::InterfaceEntry> {
    let key = format!("fake-{index}");
    vec![discovery::InterfaceEntry {
        key: key.clone(),
        path: key,
    }]
}

#[test]
fn standby_reset_baseline_reaches_each_disk_worker_before_the_next_sample() {
    let resets = Arc::new(AtomicUsize::new(0));
    let resets_factory = resets.clone();
    let info = (*disk(42).info).clone();
    let timings = fast_timings();
    let mut tracker = DiskTracker::with_sources(
        Box::new(FakeTopology {
            interfaces: Arc::new(Mutex::new(single_interface_entries(42))),
            dos: Arc::new(Mutex::new(vec![])),
            scans: Arc::new(AtomicUsize::new(0)),
            factory: Box::new(move |_| {
                let mut ops = MockOps::simple(info.clone());
                ops.baseline_resets = resets_factory.clone();
                Box::new(ops)
            }),
        }),
        empty_volumes(timings),
        timings,
    );
    assert_eq!(tracker.sample().len(), 1);
    assert_eq!(resets.load(Ordering::SeqCst), 0);
    tracker.reset_baselines();
    assert_eq!(tracker.sample().len(), 1);
    assert_eq!(resets.load(Ordering::SeqCst), 1);
}

#[test]
fn enumeration_pauses_during_query_remove_and_retirement_drops_the_disk() {
    use windows::Win32::Devices::DeviceAndDriverInstallation::{
        CM_NOTIFY_ACTION_DEVICEQUERYREMOVE, CM_NOTIFY_ACTION_DEVICEREMOVEPENDING,
    };
    let file = FileFixture::new();
    let handle = DeviceHandle::fixture(&file.path);
    let phase = handle.phase_watch();
    let scans = Arc::new(AtomicUsize::new(0));
    let vol_scans = Arc::new(AtomicUsize::new(0));
    let info = (*disk(42).info).clone();
    let timings = fast_timings();
    let mut tracker = DiskTracker::with_sources(
        Box::new(FakeTopology {
            interfaces: Arc::new(Mutex::new(single_interface_entries(42))),
            dos: Arc::new(Mutex::new(vec![(42, r"\Device\Harddisk42\DR42".into())])),
            scans: scans.clone(),
            factory: Box::new(move |_| {
                Box::new(MockOps::simple(info.clone()).with_phase(phase.clone()))
            }),
        }),
        volume_probe::VolumeMapper::with_backends(
            timings,
            Box::new({
                let vol_scans = vol_scans.clone();
                move || {
                    vol_scans.fetch_add(1, Ordering::SeqCst);
                    std::array::from_fn(|_| None)
                }
            }),
            Arc::new(|_| volume_probe::LetterOutcome::NotLocal),
        ),
        timings,
    );
    let initial = tracker.sample();
    assert_eq!(initial.len(), 1);
    assert_eq!(initial[0].info.index, 42);
    let scans_before = scans.load(Ordering::SeqCst);
    let vol_scans_before = vol_scans.load(Ordering::SeqCst);
    tracker.reconciled_at = Instant::now() - TOPOLOGY_RECONCILE_EVERY * 2;
    handle.notify(CM_NOTIFY_ACTION_DEVICEQUERYREMOVE);
    let paused = tracker.sample();
    assert_eq!(paused.len(), 1);
    assert_eq!(paused[0].info.index, 42);
    assert!(paused[0].read.is_none());
    assert!(paused[0].temperature.is_none());
    assert_eq!(scans.load(Ordering::SeqCst), scans_before);
    assert_eq!(vol_scans.load(Ordering::SeqCst), vol_scans_before);
    handle.notify(CM_NOTIFY_ACTION_DEVICEREMOVEPENDING);
    assert!(tracker.sample().is_empty());
    assert!(tracker.reconciled_at.elapsed() < TOPOLOGY_RECONCILE_EVERY);
}

#[test]
fn stalled_disk_init_does_not_delay_healthy_disks_or_exceed_budget() {
    let (release_usb, usb_gate) = mpsc::channel::<Option<u32>>();
    let usb_gate = Arc::new(Mutex::new(Some(usb_gate)));
    let usb_samples = Arc::new(AtomicUsize::new(0));
    let usb_samples_factory = usb_samples.clone();
    let nvme_info = (*disk(2).info).clone();
    let mut usb_info = (*disk(3).info).clone();
    usb_info.bus = "usb";
    usb_info.size = 0;

    let interfaces = Arc::new(Mutex::new(vec![
        discovery::InterfaceEntry {
            key: "nvme-2".into(),
            path: "nvme-2".into(),
        },
        discovery::InterfaceEntry {
            key: "usb-3".into(),
            path: "usb-3".into(),
        },
    ]));
    let dos = Arc::new(Mutex::new(vec![
        (2, r"\Device\Harddisk2\DR2".into()),
        (3, r"\Device\Harddisk3\DR3".into()),
    ]));
    let timings = Timings {
        init_budget: Duration::from_millis(80),
        sample_budget: Duration::from_millis(30),
        ..fast_timings()
    };
    let mut tracker = DiskTracker::with_sources(
        Box::new(FakeTopology {
            interfaces,
            dos,
            scans: Arc::new(AtomicUsize::new(0)),
            factory: Box::new(move |target| match target {
                worker::DiskTarget::Interface { key, .. } if key == "nvme-2" => {
                    Box::new(MockOps::simple(nvme_info.clone()))
                }
                _ => {
                    let mut ops = MockOps::simple(usb_info.clone());
                    ops.init_gate = usb_gate.lock().unwrap().take();
                    ops.sample_count = usb_samples_factory.clone();
                    Box::new(ops)
                }
            }),
        }),
        empty_volumes(timings),
        timings,
    );
    let started = Instant::now();
    let first = tracker.sample();
    assert!(
        started.elapsed() < Duration::from_millis(400),
        "first sample exceeded bounded init budget: {:?}",
        started.elapsed()
    );
    assert_eq!(
        first.iter().map(|d| d.info.index).collect::<Vec<_>>(),
        vec![2]
    );
    assert_eq!(first[0].read, Some(1024));

    // Steady-state sample stays fast while disk 3 is still hung.
    let tick = Instant::now();
    let second = tracker.sample();
    assert!(tick.elapsed() < Duration::from_millis(200));
    assert_eq!(second[0].read, Some(2048));

    // Unblock disk 3 with ERROR_SEM_TIMEOUT (121): it enters backoff rather
    // than immediately being hammered by a performance sample.
    release_usb.send(Some(ERROR_SEM_TIMEOUT)).unwrap();
    let deadline = Instant::now() + Duration::from_secs(2);
    loop {
        let snap = tracker.sample();
        if snap.iter().any(|d| d.info.index == 3) {
            let usb = snap.iter().find(|d| d.info.index == 3).unwrap();
            assert!(usb.read.is_none());
            assert_eq!(usb_samples.load(Ordering::SeqCst), 0);
            break;
        }
        assert!(
            Instant::now() < deadline,
            "usb disk never reported after release"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn stalled_disk_sample_does_not_block_healthy_disks_clears_values_and_recovers() {
    let (gate_tx, gate_rx) = mpsc::channel::<Option<u32>>();
    let gate_rx = Arc::new(Mutex::new(Some(gate_rx)));
    let resets = Arc::new(AtomicUsize::new(0));
    let resets_factory = resets.clone();
    let healthy_info = (*disk(0).info).clone();
    let slow_info = (*disk(1).info).clone();
    let slow_count = Arc::new(AtomicUsize::new(0));
    let slow_count_factory = slow_count.clone();
    let interfaces = Arc::new(Mutex::new(vec![
        discovery::InterfaceEntry {
            key: "d0".into(),
            path: "d0".into(),
        },
        discovery::InterfaceEntry {
            key: "d1".into(),
            path: "d1".into(),
        },
    ]));
    let timings = Timings {
        init_budget: Duration::from_millis(120),
        sample_budget: Duration::from_millis(40),
        stale_after: Duration::from_millis(200),
        slow_stall_threshold: Duration::from_millis(80),
        fast_retry_after: Duration::from_millis(20),
        backoff_steps: [
            Duration::from_millis(80),
            Duration::from_millis(160),
            Duration::from_millis(320),
        ],
        ..fast_timings()
    };
    let mut tracker = DiskTracker::with_sources(
        Box::new(FakeTopology {
            interfaces,
            dos: Arc::new(Mutex::new(vec![])),
            scans: Arc::new(AtomicUsize::new(0)),
            factory: Box::new(move |target| match target {
                worker::DiskTarget::Interface { key, .. } if key == "d0" => {
                    Box::new(MockOps::simple(healthy_info.clone()))
                }
                _ => {
                    let mut ops = MockOps::simple(slow_info.clone());
                    ops.sample_gate = gate_rx.lock().unwrap().take();
                    ops.sample_count = slow_count_factory.clone();
                    ops.baseline_resets = resets_factory.clone();
                    Box::new(ops)
                }
            }),
        }),
        empty_volumes(timings),
        timings,
    );
    // Allow first sample on disk 1 to succeed so it has a live reading.
    gate_tx.send(None).unwrap();
    let first = tracker.sample();
    assert_eq!(first.len(), 2);
    assert_eq!(first[0].read, Some(1024));
    assert_eq!(first[1].read, Some(1024));

    // Next sample blocks disk 1. Disk 0 advances in time; disk 1 clears its
    // readings instead of repeating old values.
    let started = Instant::now();
    let delayed = tracker.sample();
    assert!(
        started.elapsed() < Duration::from_millis(250),
        "slow disk blocked sampling: {:?}",
        started.elapsed()
    );
    assert_eq!(delayed[0].read, Some(2048));
    assert!(delayed[1].read.is_none());
    assert!(delayed[1].write.is_none());
    assert!(delayed[1].active.is_none());
    assert!(delayed[1].temperature.is_none());
    assert_eq!(slow_count.load(Ordering::SeqCst), 2);

    // A request already in flight is not sent again to the same device.
    let tick = Instant::now();
    let again = tracker.sample();
    assert!(tick.elapsed() < Duration::from_millis(250));
    assert_eq!(again[0].read, Some(3072));
    assert!(again[1].read.is_none());
    assert_eq!(slow_count.load(Ordering::SeqCst), 2);

    // Release the stalled request with ERROR_SEM_TIMEOUT: the baseline resets
    // and a cooldown delays the next try.
    gate_tx.send(Some(ERROR_SEM_TIMEOUT)).unwrap();
    let deadline = Instant::now() + Duration::from_secs(2);
    loop {
        let snap = tracker.sample();
        let active = tracker
            .slots
            .iter()
            .find(|s| s.index == Some(1))
            .is_some_and(|s| s.backoff.active(Instant::now()));
        if active {
            assert!(resets.load(Ordering::SeqCst) >= 1);
            assert!(
                snap.iter()
                    .find(|d| d.info.index == 1)
                    .unwrap()
                    .read
                    .is_none()
            );
            break;
        }
        assert!(Instant::now() < deadline, "timeout backoff never engaged");
        std::thread::sleep(Duration::from_millis(5));
    }
    // After the cooldown the device is retried and delivers readings again.
    std::thread::sleep(Duration::from_millis(110));
    gate_tx.send(None).unwrap();
    let deadline = Instant::now() + Duration::from_secs(2);
    loop {
        let snap = tracker.sample();
        if snap.iter().any(|d| d.info.index == 1 && d.read.is_some()) {
            let slow = snap.iter().find(|d| d.info.index == 1).unwrap();
            assert_eq!(slow.read, Some(3072));
            break;
        }
        assert!(
            Instant::now() < deadline,
            "disk 1 never recovered after backoff"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn a_stalled_sample_clears_partial_values_and_keeps_the_error() {
    let (events_tx, events_rx) = mpsc::channel::<(u64, worker::WorkerMessage)>();
    let live = Arc::new(AtomicUsize::new(0));
    let permit = WorkerPermit::try_acquire(&live, 1).unwrap();
    let (gate_tx, gate_rx) = mpsc::channel::<Option<u32>>();
    let mut ops = MockOps::simple((*disk(1).info).clone());
    ops.sample_gate = Some(gate_rx);
    let mut slot = worker::DiskSlot::spawn(
        1,
        worker::DiskTarget::Legacy {
            index: 1,
            dos_target: r"\Device\HarddiskVolume1".into(),
        },
        Box::new(ops),
        events_tx,
        |id, message| (id, message),
        fast_timings(),
        permit,
    )
    .unwrap();
    assert!(matches!(
        events_rx.recv_timeout(Duration::from_secs(2)).unwrap().1,
        worker::WorkerMessage::Init(_)
    ));
    assert!(slot.dispatch_sample(None, false));
    gate_tx.send(Some(ERROR_SEM_TIMEOUT)).unwrap();
    let worker::WorkerMessage::Sample(reply) =
        events_rx.recv_timeout(Duration::from_secs(2)).unwrap().1
    else {
        panic!("expected a sample reply");
    };
    assert_eq!(reply.output.error, Some(ERROR_SEM_TIMEOUT));
    assert!(reply.output.active.is_none());
    assert!(reply.output.read.is_none());
    assert!(reply.output.write.is_none());
    assert!(reply.output.response_ms.is_none());
    assert!(reply.output.temperature.is_none());
    assert!(reply.output.temperature_warning.is_none());
    assert!(reply.output.performance_volumes.is_none());
}

#[test]
fn worker_threads_are_capped_and_dropping_tracker_does_not_wait_for_stuck_workers() {
    let senders: Arc<Mutex<Vec<mpsc::Sender<Option<u32>>>>> = Arc::new(Mutex::new(Vec::new()));
    let senders_factory = senders.clone();
    let made = Arc::new(AtomicUsize::new(0));
    let made_factory = made.clone();
    let interfaces = Arc::new(Mutex::new(
        (0..3)
            .map(|index| discovery::InterfaceEntry {
                key: format!("i{index}"),
                path: format!("i{index}"),
            })
            .collect::<Vec<_>>(),
    ));
    let timings = Timings {
        init_budget: Duration::from_millis(60),
        sample_budget: Duration::from_millis(30),
        max_workers: 2,
        ..fast_timings()
    };
    let mut tracker = DiskTracker::with_sources(
        Box::new(FakeTopology {
            interfaces,
            dos: Arc::new(Mutex::new(vec![])),
            scans: Arc::new(AtomicUsize::new(0)),
            factory: Box::new(move |target| {
                made_factory.fetch_add(1, Ordering::SeqCst);
                let index = match target {
                    worker::DiskTarget::Interface { key, .. } => {
                        key.trim_start_matches('i').parse::<u32>().unwrap_or(0)
                    }
                    worker::DiskTarget::Legacy { index, .. } => *index,
                };
                let (tx, rx) = mpsc::channel::<Option<u32>>();
                senders_factory.lock().unwrap().push(tx);
                let mut ops = MockOps::simple((*disk(index).info).clone());
                ops.init_gate = Some(rx);
                Box::new(ops)
            }),
        }),
        empty_volumes(timings),
        timings,
    );
    assert_eq!(made.load(Ordering::SeqCst), 2);
    assert_eq!(tracker.slots.len(), 2);
    let live = tracker.live_workers.clone();
    assert_eq!(live.load(Ordering::Acquire), 2);
    let started = Instant::now();
    let snap = tracker.sample();
    assert!(snap.is_empty());
    assert!(started.elapsed() < Duration::from_millis(300));
    assert_eq!(made.load(Ordering::SeqCst), 2);
    assert_eq!(live.load(Ordering::Acquire), 2);

    let started = Instant::now();
    drop(tracker);
    assert!(
        started.elapsed() < Duration::from_millis(100),
        "dropping the tracker waited for stuck workers"
    );
    // Unblock the stuck init calls; each worker exits and releases its slot.
    for tx in senders.lock().unwrap().drain(..) {
        let _ = tx.send(Some(ERROR_SEM_TIMEOUT));
    }
    let deadline = Instant::now() + Duration::from_secs(2);
    while live.load(Ordering::Acquire) > 0 {
        assert!(
            Instant::now() < deadline,
            "workers did not exit after release"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn disappearing_device_stops_its_worker_thread() {
    let interfaces = Arc::new(Mutex::new(single_interface_entries(5)));
    let exits: Arc<Mutex<Vec<mpsc::Receiver<()>>>> = Arc::new(Mutex::new(Vec::new()));
    let exits_factory = exits.clone();
    let timings = Timings {
        topology_reconcile_every: Duration::ZERO,
        ..fast_timings()
    };
    let info = (*disk(5).info).clone();
    let mut tracker = DiskTracker::with_sources(
        Box::new(FakeTopology {
            interfaces: interfaces.clone(),
            dos: Arc::new(Mutex::new(vec![])),
            scans: Arc::new(AtomicUsize::new(0)),
            factory: Box::new(move |_| {
                let (tx, rx) = mpsc::channel::<()>();
                exits_factory.lock().unwrap().push(rx);
                let mut ops = MockOps::simple(info.clone());
                ops.exit = Some(tx);
                Box::new(ops)
            }),
        }),
        empty_volumes(timings),
        timings,
    );
    let initial = tracker.sample();
    assert_eq!(initial.len(), 1);
    assert_eq!(tracker.live_workers.load(Ordering::Acquire), 1);
    let exit = exits.lock().unwrap().remove(0);

    interfaces.lock().unwrap().clear();
    let next = tracker.sample();
    assert!(next.is_empty());
    assert!(tracker.slots.is_empty());
    exit.recv_timeout(Duration::from_secs(2))
        .expect("worker thread did not stop after its device disappeared");
    let deadline = Instant::now() + Duration::from_secs(2);
    while tracker.live_workers.load(Ordering::Acquire) != 0 {
        assert!(Instant::now() < deadline, "worker permit was not released");
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn stalled_volume_letter_does_not_block_healthy_volumes_or_disks() {
    let (release_d, d_gate) = mpsc::channel::<()>();
    let d_gate = Arc::new(Mutex::new(Some(d_gate)));
    let prober: volume_probe::LetterProber = Arc::new(move |letter| match letter {
        "C:" => volume_probe::LetterOutcome::Disks(vec![0]),
        "D:" => {
            if let Some(rx) = d_gate.lock().unwrap().take() {
                let _ = rx.recv();
            }
            volume_probe::LetterOutcome::Disks(vec![1])
        }
        _ => volume_probe::LetterOutcome::NotLocal,
    });
    let targets = || {
        let mut arr: [Option<String>; 26] = std::array::from_fn(|_| None);
        arr[2] = Some(r"\Device\HarddiskVolume1".into()); // C:
        arr[3] = Some(r"\Device\HarddiskVolume2".into()); // D:
        arr
    };
    let d0 = (*disk(0).info).clone();
    let d1 = (*disk(1).info).clone();
    let interfaces = Arc::new(Mutex::new(vec![
        discovery::InterfaceEntry {
            key: "d0".into(),
            path: "d0".into(),
        },
        discovery::InterfaceEntry {
            key: "d1".into(),
            path: "d1".into(),
        },
    ]));
    let timings = Timings {
        init_budget: Duration::from_millis(80),
        sample_budget: Duration::from_millis(30),
        ..fast_timings()
    };
    let mut tracker = DiskTracker::with_sources(
        Box::new(FakeTopology {
            interfaces,
            dos: Arc::new(Mutex::new(vec![])),
            scans: Arc::new(AtomicUsize::new(0)),
            factory: Box::new(move |target| {
                let info = match target {
                    worker::DiskTarget::Interface { key, .. } if key == "d0" => d0.clone(),
                    _ => d1.clone(),
                };
                Box::new(MockOps::simple(info))
            }),
        }),
        volume_probe::VolumeMapper::with_backends(timings, Box::new(targets), prober.clone()),
        timings,
    );
    let started = Instant::now();
    let snap = tracker.sample();
    assert!(
        started.elapsed() < Duration::from_millis(400),
        "stalled volume letter blocked sampling: {:?}",
        started.elapsed()
    );
    assert_eq!(snap.len(), 2);
    assert_eq!(snap[0].info.volumes, vec!["C:"]);
    assert!(snap[1].info.volumes.is_empty());

    // Bounded one-shot volume_map also returns C: without hanging on D:.
    let (b_tx, b_rx) = mpsc::channel::<()>();
    let b_rx = Arc::new(Mutex::new(Some(b_rx)));
    let bounded_started = Instant::now();
    let bounded = volume_probe::volume_map_bounded_with(
        Duration::from_millis(60),
        (1 << 2) | (1 << 3),
        Arc::new(move |letter| match letter {
            "C:" => volume_probe::LetterOutcome::Disks(vec![0]),
            "D:" => {
                if let Some(rx) = b_rx.lock().unwrap().take() {
                    let _ = rx.recv();
                }
                volume_probe::LetterOutcome::Disks(vec![1])
            }
            _ => volume_probe::LetterOutcome::NotLocal,
        }),
        None,
    );
    assert!(bounded_started.elapsed() < Duration::from_millis(400));
    assert_eq!(
        bounded.get(&0).map(Vec::as_slice),
        Some(["C:".into()].as_slice())
    );
    assert!(!bounded.contains_key(&1));
    let _ = b_tx.send(());

    // Once D: unblocks, it attaches asynchronously to disk 1.
    release_d.send(()).unwrap();
    let deadline = Instant::now() + Duration::from_secs(2);
    loop {
        let snap = tracker.sample();
        if snap[1].info.volumes == vec!["D:"] {
            break;
        }
        assert!(Instant::now() < deadline, "D: never attached after release");
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn volume_mapper_keeps_one_probe_per_letter_and_ignores_stale_replies() {
    let current_target: Arc<Mutex<Option<String>>> =
        Arc::new(Mutex::new(Some(r"\Device\HarddiskVolume1".into())));
    let current_target_scan = current_target.clone();
    let probe_calls = Arc::new(AtomicUsize::new(0));
    let probe_calls_cb = probe_calls.clone();
    let (gate_tx, gate_rx) = mpsc::channel::<()>();
    let gate_rx = Arc::new(Mutex::new(gate_rx));
    let timings = fast_timings();
    let mut mapper = volume_probe::VolumeMapper::with_backends(
        timings,
        Box::new(move || {
            let mut arr: [Option<String>; 26] = std::array::from_fn(|_| None);
            arr[4] = current_target_scan.lock().unwrap().clone(); // E:
            arr
        }),
        Arc::new(move |_| {
            probe_calls_cb.fetch_add(1, Ordering::SeqCst);
            let _ = gate_rx.lock().unwrap().recv();
            volume_probe::LetterOutcome::Disks(vec![9])
        }),
    );
    let (tx, rx) = mpsc::channel::<volume_probe::VolumeReply>();
    let t0 = Instant::now();
    // Target v1 spawns probe #1 (blocked).
    assert_eq!(mapper.sync(t0, false, &tx, |reply| reply), 1);
    // Target v2 must wait for the in-flight probe of the same letter.
    *current_target.lock().unwrap() = Some(r"\Device\HarddiskVolume2".into());
    assert_eq!(mapper.sync(t0, false, &tx, |reply| reply), 0);
    let deadline = Instant::now() + Duration::from_secs(2);
    while probe_calls.load(Ordering::SeqCst) < 1 {
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(5));
    }
    gate_tx.send(()).unwrap();
    let stale = rx.recv_timeout(Duration::from_secs(2)).unwrap();
    // The reply belongs to the older generation v1 and must be ignored.
    assert!(!mapper.apply(stale));
    assert!(mapper.volumes().is_empty());

    // Now v2 dispatches and populates disk 9.
    assert_eq!(mapper.sync(t0, false, &tx, |reply| reply), 1);
    gate_tx.send(()).unwrap();
    let fresh = rx.recv_timeout(Duration::from_secs(2)).unwrap();
    assert!(mapper.apply(fresh));
    assert_eq!(
        mapper.volumes().get(&9).map(Vec::as_slice),
        Some(["E:".into()].as_slice())
    );
    assert_eq!(probe_calls.load(Ordering::SeqCst), 2);
}

#[test]
fn on_demand_volume_probe_cap_skips_letters_already_in_flight() {
    static LIMITER: [std::sync::atomic::AtomicU8; 26] =
        [const { std::sync::atomic::AtomicU8::new(0) }; 26];
    let (gate_tx, gate_rx) = mpsc::channel::<()>();
    let gate_rx = Arc::new(Mutex::new(Some(gate_rx)));
    let calls = Arc::new(AtomicUsize::new(0));
    let calls_cb = calls.clone();
    let probe: volume_probe::LetterProber = Arc::new(move |_| {
        calls_cb.fetch_add(1, Ordering::SeqCst);
        if let Some(rx) = gate_rx.lock().unwrap().take() {
            let _ = rx.recv();
        }
        volume_probe::LetterOutcome::Disks(vec![3])
    });
    let started = Instant::now();
    let first = volume_probe::volume_map_bounded_with(
        Duration::from_millis(40),
        1 << 4,
        probe.clone(),
        Some(&LIMITER),
    );
    assert!(started.elapsed() < Duration::from_millis(300));
    assert!(first.is_empty());
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    // The letter's probe is still blocked, so a second on-demand call skips it.
    let second = volume_probe::volume_map_bounded_with(
        Duration::from_millis(40),
        1 << 4,
        probe,
        Some(&LIMITER),
    );
    assert!(second.is_empty());
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    gate_tx.send(()).unwrap();
    let deadline = Instant::now() + Duration::from_secs(2);
    while LIMITER[4].load(Ordering::Acquire) != 0 {
        assert!(Instant::now() < deadline, "on-demand probe guard leaked");
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn backoff_escalates_on_timeout_and_resets_on_spinup_or_recovery() {
    let timings = Timings::default();
    let mut backoff = Backoff::default();
    let t0 = Instant::now();
    // 3s successful HDD spin-up must not lock out the drive.
    assert_eq!(
        backoff.observe(t0, Duration::from_secs(3), None, &timings),
        None
    );
    assert!(!backoff.active(t0));

    // Timeout (code 121) escalates 30s -> 60s -> 120s -> 120s.
    assert_eq!(
        backoff.observe(
            t0,
            Duration::from_millis(50),
            Some(ERROR_SEM_TIMEOUT),
            &timings
        ),
        Some(Duration::from_secs(30))
    );
    assert!(backoff.active(t0 + Duration::from_secs(29)));
    assert!(!backoff.active(t0 + Duration::from_secs(30)));
    assert_eq!(
        backoff.observe(t0, Duration::from_secs(3), Some(433), &timings),
        Some(Duration::from_secs(60))
    );
    assert_eq!(
        backoff.observe(t0, STALE_AFTER, None, &timings),
        Some(Duration::from_secs(120))
    );
    assert_eq!(
        backoff.observe(
            t0,
            Duration::from_secs(1),
            Some(ERROR_SEM_TIMEOUT),
            &timings
        ),
        Some(Duration::from_secs(120))
    );

    // Fast non-timeout failure does not arm stall backoff.
    let mut fast = Backoff::default();
    assert_eq!(
        fast.observe(t0, Duration::from_millis(5), Some(21), &timings),
        None
    );
    assert!(!fast.active(t0));

    // Normal success clears backoff.
    assert_eq!(
        backoff.observe(t0, Duration::from_millis(2), None, &timings),
        None
    );
    assert!(!backoff.active(t0));
}

#[test]
fn iscsi_and_the_remaining_storage_bus_types_are_named() {
    for (code, name) in [
        (2, "atapi"),
        (4, "1394"),
        (5, "ssa"),
        (6, "fibre"),
        (9, "iscsi"),
        (18, "scm"),
        (19, "ufs"),
    ] {
        assert_eq!(bus_name(code), name, "bus type {code}");
    }
}

#[test]
fn temperature_is_queried_only_on_buses_the_inbox_miniports_serve() {
    for (code, allowed) in [
        (0, false),
        (1, false), // SCSI
        (2, false), // ATAPI
        (3, true),  // ATA
        (4, false), // IEEE 1394
        (5, false), // SSA
        (6, false), // Fibre Channel
        (7, false), // USB
        (8, false), // RAID: Intel RST and VMD, vendor RAID
        (9, false), // iSCSI
        (10, false),
        (11, true), // SATA
        (12, false),
        (13, false),
        (14, false),
        (15, false),
        (16, false),
        (17, true), // NVMe
        (18, false),
        (19, false),
        (99, false),
    ] {
        assert_eq!(
            temperature_query_allowed(bus_name(code)),
            allowed,
            "bus type {code}"
        );
    }
}

#[test]
fn a_disk_behind_a_raid_controller_is_never_asked_for_its_temperature() {
    use windows::Win32::Devices::DeviceAndDriverInstallation::{
        CM_NOTIFY_ACTION_DEVICEQUERYREMOVE, CM_NOTIFY_ACTION_DEVICEQUERYREMOVEFAILED,
    };
    let file = FileFixture::new();
    let mut info = (*disk(0).info).clone();
    info.bus = "raid";
    let mut d = Disk::new(Some(DeviceHandle::fixture(&file.path)), info, false);
    let never =
        |_: HANDLE, _: &mut Thermometer| -> Reading { panic!("temperature query on a RAID bus") };
    assert!(
        d.sample_with_queries(|_| Ok(counters(1, 100)), never)
            .is_some()
    );
    // Neither the periodic re-arm nor a reopened device handle starts asking.
    d.arm_temperature();
    d.temperature_at = None;
    assert!(
        d.sample_with_queries(|_| Ok(counters(2, 300)), never)
            .is_some()
    );
    {
        let handle = d.handle.as_ref().unwrap();
        handle.notify(CM_NOTIFY_ACTION_DEVICEQUERYREMOVE);
        handle.notify(CM_NOTIFY_ACTION_DEVICEQUERYREMOVEFAILED);
    }
    assert!(
        d.sample_with_queries(|_| Ok(counters(3, 500)), never)
            .is_some()
    );
    assert!(d.temperature.is_none() && !d.temperature_supported);
}

#[test]
fn a_declining_nvme_disk_is_asked_again_only_after_a_rescan_or_reopen() {
    use windows::Win32::Devices::DeviceAndDriverInstallation::{
        CM_NOTIFY_ACTION_DEVICEQUERYREMOVE, CM_NOTIFY_ACTION_DEVICEQUERYREMOVEFAILED,
    };
    let file = FileFixture::new();
    let mut d = Disk::new(
        Some(DeviceHandle::fixture(&file.path)),
        (*disk(0).info).clone(),
        false,
    );
    let mut asked = 0;
    d.sample_with_queries(
        |_| Ok(counters(1, 100)),
        |_, _| {
            asked += 1;
            Err(None)
        },
    );
    d.temperature_at = None;
    d.sample_with_queries(
        |_| Ok(counters(2, 300)),
        |_, _| {
            asked += 1;
            Err(None)
        },
    );
    assert_eq!(asked, 1);
    d.arm_temperature();
    d.temperature_at = None;
    d.sample_with_queries(
        |_| Ok(counters(3, 500)),
        |_, _| {
            asked += 1;
            Ok((41., Some(70.)))
        },
    );
    assert_eq!(asked, 2);
    assert_eq!(d.temperature, Some((41., Some(70.))));
    {
        let handle = d.handle.as_ref().unwrap();
        handle.notify(CM_NOTIFY_ACTION_DEVICEQUERYREMOVE);
        handle.notify(CM_NOTIFY_ACTION_DEVICEQUERYREMOVEFAILED);
    }
    d.sample_with_queries(
        |_| Ok(counters(4, 700)),
        |_, _| {
            asked += 1;
            Ok((42., None))
        },
    );
    assert_eq!(asked, 3);
    assert_eq!(d.temperature, Some((42., None)));
}

/// A test thermometer: the property answers `property` and the health log
/// `log`; `asked` notes each query, `P` for the property and `L` for the log.
fn replies(
    asked: &RefCell<String>,
    property: Reading,
    log: Reading,
) -> impl FnMut(HANDLE, &mut Thermometer) -> Reading + '_ {
    move |_, source| match source {
        Thermometer::Property => {
            asked.borrow_mut().push('P');
            property
        }
        Thermometer::HealthLog(health_log) => {
            asked.borrow_mut().push('L');
            if log.is_ok() {
                health_log.answer();
            }
            log
        }
    }
}

#[test]
fn an_nvme_disk_that_declines_the_property_is_read_from_its_health_log() {
    use windows::Win32::Devices::DeviceAndDriverInstallation::{
        CM_NOTIFY_ACTION_DEVICEQUERYREMOVE, CM_NOTIFY_ACTION_DEVICEQUERYREMOVEFAILED,
    };
    let file = FileFixture::new();
    let mut d = Disk::new(
        Some(DeviceHandle::fixture(&file.path)),
        (*disk(0).info).clone(),
        true,
    );
    let asked = RefCell::new(String::new());
    // What a Kingston KC3000 answers: ERROR_IO_DEVICE for the property, its
    // composite temperature and WCTEMP in the log.
    let kc3000 = || replies(&asked, Err(Some(1117)), Ok((46., Some(84.))));
    d.sample_with_queries(|_| Ok(counters(1, 100)), kc3000());
    assert_eq!(*asked.borrow(), "PL");
    assert_eq!(d.temperature, Some((46., Some(84.))));
    assert!(d.temperature_supported);
    // Each later reading is one log read: no more declined property queries
    // for the drive's error log.
    for second in 2..=10 {
        d.temperature_at = None;
        d.sample_with_queries(|_| Ok(counters(second, second * 100)), kc3000());
    }
    assert_eq!(*asked.borrow(), format!("P{}", "L".repeat(10)));
    // The periodic re-arm keeps to the log.
    d.arm_temperature();
    d.temperature_at = None;
    d.sample_with_queries(|_| Ok(counters(11, 1100)), kc3000());
    assert!(asked.borrow().ends_with("LL") && asked.borrow().matches('P').count() == 1);
    // A log that has answered stays the source when it declines.
    d.temperature_at = None;
    d.sample_with_queries(
        |_| Ok(counters(12, 1200)),
        replies(&asked, Ok((99., None)), Err(Some(1117))),
    );
    assert_eq!(d.temperature, None);
    d.arm_temperature();
    d.temperature_at = None;
    d.sample_with_queries(|_| Ok(counters(13, 1300)), kc3000());
    assert_eq!(asked.borrow().matches('P').count(), 1);
    assert_eq!(d.temperature, Some((46., Some(84.))));
    // A reopened handle asks the property once more.
    {
        let handle = d.handle.as_ref().unwrap();
        handle.notify(CM_NOTIFY_ACTION_DEVICEQUERYREMOVE);
        handle.notify(CM_NOTIFY_ACTION_DEVICEQUERYREMOVEFAILED);
    }
    asked.borrow_mut().clear();
    d.sample_with_queries(|_| Ok(counters(14, 1400)), kc3000());
    assert_eq!(*asked.borrow(), "PL");
    assert_eq!(d.temperature, Some((46., Some(84.))));
}

#[test]
fn only_an_nvme_disk_on_microsofts_nvme_driver_falls_back_to_its_health_log() {
    for (bus, controller, health_log) in [
        ("nvme", "stornvme", true),
        ("nvme", "StorNVMe", true),
        ("sata", "storahci", false),
        ("ata", "atapi", false),
        // Not asked at all; listed so a change to either list shows here.
        ("nvme", "iaStorVD", false),
        ("nvme", "secnvme", false),
        ("usb", "UASPStor", false),
    ] {
        assert_eq!(
            health_log_allowed(bus, Some(controller)),
            health_log,
            "{bus} behind {controller}"
        );
    }
    assert!(!health_log_allowed("nvme", None));
    // A SATA disk that declines is asked for the property alone.
    let file = FileFixture::new();
    let mut d = Disk::new(
        Some(DeviceHandle::fixture(&file.path)),
        DiskInfo {
            index: 0,
            model: "SATA disk".into(),
            size: 1024,
            bus: "sata",
            ssd: Some(true),
            removable: false,
            volumes: vec![],
        },
        false,
    );
    let asked = RefCell::new(String::new());
    for second in 1..=3 {
        d.arm_temperature();
        d.temperature_at = None;
        d.sample_with_queries(
            |_| Ok(counters(second, second * 100)),
            replies(&asked, Err(Some(1117)), Ok((46., None))),
        );
    }
    assert_eq!(*asked.borrow(), "PPP");
    assert_eq!(d.temperature, None);
}

#[test]
fn a_disk_declining_both_sources_counts_once_and_reopens_with_the_property() {
    let file = FileFixture::new();
    let mut d = Disk::new(
        Some(DeviceHandle::fixture(&file.path)),
        (*disk(0).info).clone(),
        true,
    );
    let asked = RefCell::new(String::new());
    let declined = || replies(&asked, Err(Some(1117)), Err(Some(1117)));
    d.sample_with_queries(|_| Ok(counters(1, 100)), declined());
    assert_eq!(*asked.borrow(), "PL");
    assert_eq!(d.temperature, None);
    assert!(!d.temperature_supported);
    // Not asked again until the periodic re-arm.
    d.temperature_at = None;
    d.sample_with_queries(
        |_| Ok(counters(2, 200)),
        replies(&asked, Ok((40., None)), Err(None)),
    );
    assert_eq!(*asked.borrow(), "PL");
    d.arm_temperature();
    d.temperature_at = None;
    d.sample_with_queries(
        |_| Ok(counters(3, 300)),
        replies(&asked, Ok((40., Some(70.))), Err(None)),
    );
    assert_eq!(*asked.borrow(), "PLP");
    assert_eq!(d.temperature, Some((40., Some(70.))));
}

#[test]
fn readings_out_of_range_count_as_declined() {
    assert_eq!(plausible(46, Some(84)), Ok((46., Some(84.))));
    assert_eq!(plausible(46, Some(0)), Ok((46., None)));
    assert_eq!(plausible(46, Some(-273)), Ok((46., None)));
    assert_eq!(plausible(119, None), Ok((119., None)));
    for celsius in [0, -273, 120, 65_262] {
        assert_eq!(plausible(celsius, Some(84)), Err(None), "{celsius}");
    }
}

#[test]
fn empty_media_is_distinct_from_an_unavailable_internal_drive() {
    let mut info = (*disk(0).info).clone();
    info.size = 0;
    assert!(!no_media(&info, Some(21)));
    assert!(!no_media(&info, Some(50)));
    info.removable = true;
    assert!(no_media(&info, Some(21)));
    assert!(no_media(&info, Some(1112)));
    info.volumes.push("E:".into());
    assert!(!no_media(&info, Some(21)));
}

#[test]
#[ignore = "read-only device inventory using current rights; never elevates or enables diskperf settings"]
fn live_inventory() {
    crate::diagnostics::capture_helper_failures();
    let at = Instant::now();
    let mut tracker = DiskTracker::new();
    println!("disk inventory initialization: {:?}", at.elapsed());
    for round in 0..3 {
        if round == 2 {
            let at = Instant::now();
            tracker.reconcile_interfaces(Instant::now());
            println!("disk reconcile: {:?}", at.elapsed());
        }
        let at = Instant::now();
        let sample = tracker.sample();
        println!(
            "disk sample: {:?}; {}",
            at.elapsed(),
            serde_json::to_string(&sample).unwrap()
        );
        std::thread::sleep(Duration::from_millis(600));
    }
    for entry in crate::diagnostics::take_helper_failures() {
        println!("{entry}");
    }
}

#[test]
#[ignore = "read-only comparison of physical and volume performance interfaces"]
fn live_performance_paths() {
    for (index, volumes) in volume_map_bounded(Duration::from_secs(2)) {
        for path in std::iter::once(format!(r"\\.\PhysicalDrive{index}"))
            .chain(volumes.into_iter().map(|letter| format!(r"\\.\{letter}")))
        {
            let result =
                DeviceHandle::open(&path).and_then(|handle| handle.read(|raw, _| performance(raw)));
            match result {
                Ok(value) => println!(
                    "{path}: manager={:?}; number={}; read={}; write={}; idle={}; time={}",
                    String::from_utf16_lossy(&value.StorageManagerName),
                    value.StorageDeviceNumber,
                    value.BytesRead,
                    value.BytesWritten,
                    value.IdleTime,
                    value.QueryTime
                ),
                Err(code) => println!("{path}: error={code}"),
            }
        }
    }
    let query = crate::pdh::Query::open().unwrap();
    let counters = [
        r"\PhysicalDisk(*)\Disk Read Bytes/sec",
        r"\PhysicalDisk(*)\% Idle Time",
        r"\LogicalDisk(*)\Disk Read Bytes/sec",
    ]
    .map(|path| (path, query.add(PCWSTR(wide(path).as_ptr()))));
    query.collect();
    std::thread::sleep(Duration::from_millis(600));
    query.collect();
    let mut buffer = AlignedBuf::with_capacity(16384);
    for (path, counter) in counters {
        println!(
            "{path}: {:?}",
            counter.map(|c| crate::pdh::array(c, &mut buffer))
        );
    }
}

fn live_sync_disks() -> SyncDisks {
    let volumes = volume_map_bounded(Duration::from_secs(2));
    let mut disks = Vec::new();
    for entry in discovery::enumerate_interfaces().unwrap_or_default() {
        let interface = match DeviceHandle::open(&entry.path) {
            Ok(handle) => handle,
            Err(_) => continue,
        };
        let index = match interface.read(|raw, _| discovery::device_number(raw)) {
            Ok(index) => index,
            Err(_) => continue,
        };
        let handle = DeviceHandle::open(&format!(r"\\.\PhysicalDrive{index}")).unwrap_or(interface);
        let vols = volumes.get(&index).cloned().unwrap_or_default();
        let (info, _) = handle
            .read(|raw, _| Ok(describe(raw, index, vols.clone())))
            .unwrap_or_else(|_| (unknown_disk(index, vols), None));
        disks.push(Disk::new(Some(handle), info, false));
    }
    disks.sort_by_key(|d| d.info.index);
    SyncDisks { disks }
}

#[test]
#[ignore = "read-only volume compatibility probe with simulated physical counter rejection"]
fn live_volume_fallback() {
    let mut tracker = live_sync_disks();
    let before = tracker.collect_with_fallback(|_| Err(1), volumes::read);
    std::thread::sleep(Duration::from_millis(600));
    let start = Instant::now();
    let after = tracker.collect_with_fallback(|_| Err(1), volumes::read);
    println!(
        "compatibility sample: {:?}; {}",
        start.elapsed(),
        serde_json::to_string(&after).unwrap()
    );
    assert_eq!(before.len(), after.len());
    assert!(
        after
            .iter()
            .any(|disk| disk.read.is_some() && disk.performance_volumes.is_some())
    );
    for disk in &tracker.disks {
        for volume in &disk.info.volumes {
            disk.handle
                .as_ref()
                .unwrap()
                .read(|_, _| {
                    assert!(volumes::read(disk.info.index + 100, volume).is_err());
                    Ok(())
                })
                .unwrap();
        }
    }
}

#[test]
#[ignore = "read-only device queries and simulated notifications; never requests device ejection"]
fn live_removal_cancellation() {
    use windows::Win32::Devices::DeviceAndDriverInstallation::{
        CM_NOTIFY_ACTION_DEVICEQUERYREMOVE, CM_NOTIFY_ACTION_DEVICEQUERYREMOVEFAILED,
    };
    let mut tracker = live_sync_disks();
    let registered: Vec<_> = tracker
        .disks
        .iter()
        .filter(|d| d.handle.as_ref().is_some_and(DeviceHandle::registered))
        .map(|d| d.info.index)
        .collect();
    assert!(!registered.is_empty());
    tracker.collect_with_fallback(performance, volumes::read);
    for disk in &tracker.disks {
        if registered.contains(&disk.info.index) {
            disk.handle
                .as_ref()
                .unwrap()
                .notify(CM_NOTIFY_ACTION_DEVICEQUERYREMOVE);
        }
    }
    let paused = tracker.collect_with_fallback(performance, volumes::read);
    assert!(
        paused
            .iter()
            .filter(|d| registered.contains(&d.info.index))
            .all(|d| d.read.is_none() && d.temperature.is_none())
    );
    for disk in &tracker.disks {
        if registered.contains(&disk.info.index) {
            disk.handle
                .as_ref()
                .unwrap()
                .notify(CM_NOTIFY_ACTION_DEVICEQUERYREMOVEFAILED);
        }
    }
    let resumed = tracker.collect_with_fallback(performance, volumes::read);
    assert!(
        resumed
            .iter()
            .filter(|d| registered.contains(&d.info.index))
            .all(|d| d.read.is_none())
    );
    std::thread::sleep(Duration::from_millis(100));
    let next = tracker.collect_with_fallback(performance, volumes::read);
    assert_eq!(next.len(), paused.len());
    println!(
        "registered disks: {}; resumed counter streams: {}",
        registered.len(),
        next.iter().filter(|d| d.read.is_some()).count()
    );
}
