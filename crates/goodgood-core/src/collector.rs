//! Combines system and process sampling into one snapshot.

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::app_windows;
use crate::diagnostics::{sample_phase, startup_phase};
use crate::gpu_process::{GpuEngineUsage, GpuProcessTracker};
use crate::hardware::{Hardware, HardwareTracker};
use crate::meta::MetaStore;
use crate::net_process::{LocalTrace, NetworkFailure, NetworkRetry, NetworkTracker, StartError};
use crate::process::{ProcessRow, ProcessTracker};
use crate::sessions::{LogonSession, SessionTracker};
use crate::system::{SystemStats, SystemTracker};

/// Local ETW collection state. The privileged service can supply readings
/// independently, so `process_network` says whether readings are shown.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum NetworkState {
    #[default]
    Unknown,
    Starting,
    Running,
    AccessDenied,
    NoSlots,
    EventLoss,
    Other,
}

impl From<NetworkFailure> for NetworkState {
    fn from(reason: NetworkFailure) -> Self {
        match reason {
            NetworkFailure::AccessDenied => Self::AccessDenied,
            NetworkFailure::SystemLoggersFull
            | NetworkFailure::SessionsFull
            | NetworkFailure::ProviderLimit => Self::NoSlots,
            NetworkFailure::Other(_) => Self::Other,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Snapshot {
    pub seq: u64,
    /// Unix ms when the sample was taken.
    pub timestamp: i64,
    pub system: SystemStats,
    pub hardware: Hardware,
    pub processes: Vec<ProcessRow>,
    /// The sessions a user is signed in to: a process belongs to the user of
    /// its session, and to the system where its session is not listed.
    pub sessions: Vec<LogonSession>,
    /// Per-process network traffic is measured, locally or by the service.
    pub process_network: bool,
    /// Local ETW state; the service can supply readings while this is not Running.
    pub local_network: NetworkState,
}

struct LocalNetwork<T = NetworkTracker> {
    tracker: Option<T>,
    state: NetworkState,
    elevated: bool,
    name: String,
    ownership: Option<fn(bool)>,
    retry: NetworkRetry,
    retry_quota: bool,
    restart_at: Option<Instant>,
    started_at: Option<Instant>,
    restarts: u32,
}

impl<T: LocalTrace> LocalNetwork<T> {
    const MAX_RESTARTS: u32 = 5;

    fn new() -> Self {
        Self {
            tracker: None,
            state: NetworkState::Unknown,
            elevated: false,
            name: String::new(),
            ownership: None,
            retry: NetworkRetry::default(),
            retry_quota: false,
            restart_at: None,
            started_at: None,
            restarts: 0,
        }
    }

    fn defer(&mut self, name: &str, elevated: bool, ownership: fn(bool)) {
        if self.state == NetworkState::Unknown {
            self.name = name.to_owned();
            self.elevated = elevated;
            self.ownership = Some(ownership);
            self.state = NetworkState::Starting;
        }
    }

    fn start(
        &mut self,
        now: Instant,
        factory: impl FnOnce(&str) -> Result<T, StartError>,
    ) -> Result<(), NetworkFailure> {
        self.restart_at = None;
        self.retry_quota = false;
        match self.retry.start_local_with(&self.name, now, factory) {
            Ok(tracker) => {
                self.tracker = Some(tracker);
                self.started_at = Some(now);
                self.state = NetworkState::Running;
                if let Some(owned) = self.ownership {
                    owned(true);
                }
                Ok(())
            }
            Err(reason) => {
                self.state = reason.into();
                self.retry_quota = reason.is_quota() && self.restarts < Self::MAX_RESTARTS;
                if !reason.is_quota()
                    && reason != NetworkFailure::AccessDenied
                    && self.restarts < Self::MAX_RESTARTS
                {
                    self.restart_at = Some(now + Duration::from_secs(60));
                }
                Err(reason)
            }
        }
    }

    fn poll(&mut self, now: Instant, factory: impl FnOnce(&str) -> Result<T, StartError>) {
        let initial = self.tracker.is_none() && self.state == NetworkState::Starting;
        let restart = self.restart_at.is_some_and(|due| now >= due);
        let quota = self.retry_quota && self.retry.due(now);
        if !initial && !restart && !quota {
            return;
        }
        // Initial quota retries have no cap. Once a consumer has stopped, a
        // failed restart still counts against the cap if it hits a quota.
        if restart || self.restarts > 0 {
            self.restarts += 1;
        }
        let _ = self.start(now, factory);
    }

    fn sample(&mut self, processes: &mut [ProcessRow], now: Instant) -> bool {
        let alive = self
            .tracker
            .as_mut()
            .map(|tracker| tracker.sample(processes));
        match alive {
            Some(true) => {
                let loss = self.tracker.as_ref().is_some_and(LocalTrace::loss_active);
                self.state = if loss {
                    NetworkState::EventLoss
                } else {
                    NetworkState::Running
                };
                if self.restarts > 0
                    && self
                        .started_at
                        .is_some_and(|at| now.duration_since(at) >= Duration::from_secs(600))
                {
                    self.restarts = 0;
                }
                true
            }
            Some(false) => {
                self.tracker = None;
                self.state = NetworkState::Other;
                if let Some(owned) = self.ownership {
                    owned(false);
                }
                self.started_at = None;
                if self.restarts < Self::MAX_RESTARTS {
                    let seconds = match self.restarts {
                        0 => 10,
                        1 => 30,
                        _ => 60,
                    };
                    self.restart_at = Some(now + Duration::from_secs(seconds));
                }
                false
            }
            None => self.elevated && self.state == NetworkState::Starting,
        }
    }
}

pub struct Collector {
    system: SystemTracker,
    processes: ProcessTracker,
    sessions: SessionTracker,
    hardware: HardwareTracker,
    /// Per-process GPU usage, absent without an adapter the performance page lists.
    gpu_processes: Option<GpuProcessTracker>,
    /// When the GPUs were last enumerated again.
    gpus_enumerated: Option<Instant>,
    network: LocalNetwork,
    /// `GPU 0 - 3D` labels by adapter LUID and engine, shared by every process.
    engine_labels: HashMap<(u64, Arc<str>), Arc<str>>,
    engine_ids: HashMap<(u64, u32, u32), Arc<str>>,
    /// Whether rows carry listening ports; set while the column is shown.
    listening_ports: Arc<AtomicBool>,
    seq: u64,
}

impl Collector {
    /// Start of the latest accepted process query, retained while a query is
    /// pending or fails. Roster-only updates do not advance this observation.
    pub fn process_sample_started(&self) -> Option<Instant> {
        self.processes.sample_started()
    }

    /// Creates a collector and takes a priming sample, so the first real
    /// snapshot already has meaningful rates.
    pub fn new(meta: Arc<MetaStore>) -> Self {
        let system = startup_phase("collector.system", SystemTracker::new);
        let mut processes = startup_phase("collector.processes", || ProcessTracker::new(meta));
        startup_phase("collector.prime-processes", || {
            processes.sample(system.logical_cpus(), system.precise_idle_fraction())
        });
        let sessions = startup_phase("collector.sessions", SessionTracker::new);
        let hardware = startup_phase("collector.hardware", HardwareTracker::new);
        // Processes are measured on the adapters the performance page lists.
        let gpu_processes = startup_phase("collector.gpu-pdh", || {
            GpuProcessTracker::new(hardware.gpu_adapters())
        });
        Self {
            system,
            processes,
            sessions,
            hardware,
            gpu_processes,
            gpus_enumerated: None,
            network: LocalNetwork::new(),
            engine_labels: HashMap::new(),
            engine_ids: HashMap::new(),
            listening_ports: Arc::new(AtomicBool::new(false)),
            seq: 0,
        }
    }

    /// Has the rows tell their files' signatures, as `store` checks them.
    pub fn set_signatures(&mut self, store: std::sync::Arc<crate::signatures::SignatureStore>) {
        self.processes.set_signatures(store);
    }

    /// Has the rows tell whether their files are still on disk.
    pub fn set_image_states(&mut self, store: std::sync::Arc<crate::image_state::ImageStore>) {
        self.processes.set_image_states(store);
    }

    /// Whether each sample maps listening TCP/UDP endpoints onto the rows.
    pub fn set_listening_ports(&mut self, visible: Arc<AtomicBool>) {
        self.listening_ports = visible;
    }

    /// Standalone probes start the reader immediately.
    pub fn enable_process_network(&mut self, session_name: &str) -> bool {
        if self.network.tracker.is_some() {
            return true;
        }
        self.network.name = session_name.to_owned();
        self.network.elevated = crate::privilege::is_elevated();
        self.network
            .start(Instant::now(), NetworkTracker::try_start)
            .is_ok()
    }

    /// Reserve the local decision until the sampler publishes its first snapshot.
    pub fn defer_process_network(&mut self, name: &str, elevated: bool, ownership: fn(bool)) {
        self.network.defer(name, elevated, ownership);
    }

    /// Retry local collection when its schedule is due; independent of service coverage.
    pub fn poll_process_network(&mut self) -> NetworkState {
        if crate::standby::active().is_some() {
            self.network.poll(Instant::now(), NetworkTracker::try_start);
        }
        self.network.state
    }

    /// Discards every rate baseline after sampling has been paused through
    /// Modern Standby. The first sample back then reports no averages over the
    /// sleep interval, and the next sample resumes real rates.
    pub fn reset_baselines(&mut self) {
        self.system.reset_baselines();
        self.processes.reset_baselines();
        self.hardware.reset_baselines();
        if let Some(gpu_processes) = &mut self.gpu_processes {
            gpu_processes.reset_baselines();
        }
        if let Some(network) = &mut self.network.tracker {
            network.reset_baselines();
        }
        self.gpus_enumerated = None;
    }

    pub fn sample(&mut self) -> Snapshot {
        let mut system = sample_phase("system", || self.system.sample());
        let mut processes = sample_phase("processes", || {
            self.processes.sample(
                self.system.logical_cpus(),
                self.system.precise_idle_fraction(),
            )
        });
        let mut hardware = self.hardware.sample();
        sample_phase("gpu-processes", || {
            self.attach_gpu_usage(&mut processes, &mut hardware)
        });
        self.follow_gpu_changes();
        if self.listening_ports.load(Ordering::Relaxed) {
            sample_phase("listening-ports", || {
                let mut by_pid = crate::connections::listening_ports();
                for p in &mut processes {
                    p.listening_ports = by_pid
                        .remove(&p.pid)
                        .filter(|ports| !ports.is_empty())
                        .map(|ports| Arc::from(ports.into_boxed_slice()));
                }
            });
        }
        let (process_network, local_network) = {
            let visible = self.network.sample(&mut processes, Instant::now());
            (visible, self.network.state)
        };

        let sessions = sample_phase("sessions", || self.sessions.sample());

        let apps = sample_phase("app-windows", app_windows::owners);
        for p in &mut processes {
            p.app_window = apps.contains(&p.pid);
        }

        system.process_count = processes.len() as u32;
        if system.thread_count == 0 {
            system.thread_count = processes.iter().map(|p| p.threads).sum();
        }
        if system.handle_count == 0 {
            system.handle_count = processes.iter().map(|p| p.handles).sum();
        }
        for p in &processes {
            system.io_read += p.io_read;
            system.io_write += p.io_write;
            system.io_other += p.io_other;
        }

        self.seq += 1;
        Snapshot {
            seq: self.seq,
            timestamp: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_millis() as i64)
                .unwrap_or_default(),
            system,
            hardware,
            processes,
            sessions,
            process_network,
            local_network,
        }
    }

    /// The counters named an adapter that no enumeration returned: a driver
    /// update restarts an adapter under a new LUID, and an adapter can be
    /// attached later. Enumerating again lets the performance page and the
    /// processes follow from the next sample on; at most every 10 seconds.
    fn follow_gpu_changes(&mut self) {
        if crate::standby::active().is_none() {
            return;
        }
        const INTERVAL: Duration = Duration::from_secs(10);
        let Some(unknown) = self
            .gpu_processes
            .as_ref()
            .map(GpuProcessTracker::unknown_adapters)
            .filter(|unknown| !unknown.is_empty())
            .cloned()
        else {
            return;
        };
        if self
            .gpus_enumerated
            .is_some_and(|at| at.elapsed() < INTERVAL)
        {
            return;
        }
        self.gpus_enumerated = Some(Instant::now());
        sample_phase("gpu-enumerate", || self.hardware.refresh_gpus(&unknown));
        let adapters = self.hardware.gpu_adapters();
        // Labels carry adapter numbers, which follow the new order.
        self.engine_labels.clear();
        self.engine_ids.clear();
        if adapters.listed.is_empty() {
            self.gpu_processes = None;
        } else if let Some(tracker) = &mut self.gpu_processes {
            tracker.set_adapters(adapters);
        }
    }

    fn attach_gpu_usage(&mut self, processes: &mut [ProcessRow], hardware: &mut Hardware) {
        let Some(tracker) = &mut self.gpu_processes else {
            return;
        };
        let mut usage = tracker.sample();
        let available = tracker.memory_available();
        if usage.is_empty() && !available.iter().any(|available| *available) {
            return;
        }
        // Adapters are numbered as on the performance page.
        let index: HashMap<u64, usize> = hardware
            .gpus
            .iter()
            .enumerate()
            .filter_map(|(i, g)| g.info.id.parse().ok().map(|id| (id, i)))
            .collect();
        // Aggregate the same query window by physical node. Taking the maximum
        // of already-reduced process percentages would lose secondary engines.
        let mut totals: HashMap<(u64, u32, u32), f32> = HashMap::new();
        for engine in usage.values().flat_map(|g| &g.engines) {
            let total = totals
                .entry((engine.luid, engine.physical, engine.node))
                .or_default();
            *total = (*total + engine.util).min(100.0);
        }
        for ((luid, physical, node), util) in totals {
            if let Some(&i) = index.get(&luid) {
                let engine = if physical == 0 {
                    self.hardware.gpu_node_engine(luid, node)
                } else {
                    None
                };
                hardware.gpus[i].include_process_engine(engine, util);
            }
        }
        for p in processes {
            p.gpu_dedicated = available[0].then_some(0);
            p.gpu_shared = available[1].then_some(0);
            let Some(g) = usage.remove(&p.pid) else {
                continue;
            };
            p.gpu = g.util;
            p.gpu_dedicated = g.dedicated;
            p.gpu_shared = g.shared;
            p.gpu_engine = g.engine.as_ref().map(|(luid, name)| {
                self.engine_labels
                    .entry((*luid, name.clone()))
                    .or_insert_with(|| match index.get(luid) {
                        Some(i) => format!("GPU {i} - {name}").into(),
                        None => name.clone(),
                    })
                    .clone()
            });
            for engine in g.engines {
                let adapter_index = index.get(&engine.luid).copied();
                let name = self
                    .engine_labels
                    .entry((engine.luid, engine.name.clone()))
                    .or_insert_with(|| match adapter_index {
                        Some(i) => format!("GPU {i} - {}", engine.name).into(),
                        None => engine.name.clone(),
                    })
                    .clone();
                let id = self
                    .engine_ids
                    .entry((engine.luid, engine.physical, engine.node))
                    .or_insert_with(|| {
                        format!("{}:{}:{}", engine.luid, engine.physical, engine.node).into()
                    })
                    .clone();
                p.gpu_engines.push(GpuEngineUsage {
                    id,
                    name,
                    util: engine.util,
                });
            }
        }
    }
}

#[cfg(test)]
mod network_tests {
    use super::*;
    use crate::net_process::Stage;

    struct FakeTrace {
        alive: bool,
        loss: bool,
    }

    impl LocalTrace for FakeTrace {
        fn source_name(&self) -> &'static str {
            "test"
        }

        fn sample(&mut self, _: &mut [ProcessRow]) -> bool {
            self.alive
        }

        fn loss_active(&self) -> bool {
            self.loss
        }
    }

    fn pending(elevated: bool) -> LocalNetwork<FakeTrace> {
        let mut network = LocalNetwork::new();
        network.defer("test", elevated, |_| {});
        network
    }

    fn failure(code: u32) -> StartError {
        StartError {
            system: (Stage::StartSystem, 1450),
            manifest: (Stage::EnableProvider, code),
        }
    }

    fn unexpected(_: &str) -> Result<FakeTrace, StartError> {
        panic!("unexpected local start")
    }

    fn running() -> FakeTrace {
        FakeTrace {
            alive: true,
            loss: false,
        }
    }

    #[test]
    fn first_snapshot_keeps_the_network_column_only_when_elevated() {
        let now = Instant::now();
        for elevated in [false, true] {
            let mut local = pending(elevated);
            assert_eq!(local.state, NetworkState::Starting);
            assert_eq!(local.sample(&mut [], now), elevated);
            assert_eq!(local.state, NetworkState::Starting);
        }
    }

    #[test]
    fn access_denied_hides_the_column_and_ends_local_attempts() {
        let now = Instant::now();
        for elevated in [true, false] {
            let mut local = pending(elevated);
            local.poll(now, |_| Err(failure(5)));
            assert!(!local.sample(&mut [], now));
            assert_eq!(local.state, NetworkState::AccessDenied);
            local.poll(now + Duration::from_secs(3600), unexpected);
        }
    }

    #[test]
    fn quota_failures_back_off_and_resume_when_slots_return() {
        let start = Instant::now();
        let at = |s| start + Duration::from_secs(s);
        for elevated in [false, true] {
            let mut local = pending(elevated);
            for seconds in [0, 30, 90, 210, 510, 1110] {
                if seconds > 0 {
                    local.poll(at(seconds - 1), unexpected);
                }
                let mut attempted = false;
                local.poll(at(seconds), |_| {
                    attempted = true;
                    Err(failure(1450))
                });
                assert!(attempted);
                assert_eq!(local.state, NetworkState::NoSlots);
            }
            local.poll(at(1709), unexpected);
            local.poll(at(1710), |_| Ok(running()));
            assert_eq!(local.state, NetworkState::Running);
            assert!(local.sample(&mut [], at(1710)));
            local.poll(at(3600), unexpected);
        }
    }

    #[test]
    fn stopped_consumers_restart_at_most_five_times() {
        let mut now = Instant::now();
        let mut local = pending(true);
        local.poll(now, |_| {
            Ok(FakeTrace {
                alive: false,
                loss: false,
            })
        });
        for delay in [10, 30, 60, 60, 60] {
            assert!(!local.sample(&mut [], now));
            assert_eq!(local.state, NetworkState::Other);
            now += Duration::from_secs(delay);
            local.poll(now - Duration::from_millis(1), unexpected);
            local.poll(now, |_| {
                Ok(FakeTrace {
                    alive: false,
                    loss: false,
                })
            });
            assert_eq!(local.state, NetworkState::Running);
        }
        assert!(!local.sample(&mut [], now));
        assert_eq!(local.state, NetworkState::Other);
        local.poll(now + Duration::from_secs(3600), unexpected);
    }

    #[test]
    fn initial_non_quota_failure_retries_a_bounded_number_of_times() {
        let start = Instant::now();
        let at = |s| start + Duration::from_secs(s);
        let mut local = pending(true);
        local.poll(start, |_| Err(failure(87)));
        assert_eq!(local.state, NetworkState::Other);
        assert_eq!(local.restarts, 0);
        local.poll(at(59), unexpected);
        for (attempt, seconds) in [60, 120, 180, 240, 300].into_iter().enumerate() {
            local.poll(at(seconds - 1), unexpected);
            let mut attempted = false;
            local.poll(at(seconds), |_| {
                attempted = true;
                Err(failure(87))
            });
            assert!(attempted);
            assert_eq!(local.state, NetworkState::Other);
            assert_eq!(local.restarts as usize, attempt + 1);
        }
        local.poll(at(3600), unexpected);
    }

    #[test]
    fn restart_failures_are_bounded_and_access_denied_ends_restarts() {
        let start = Instant::now();
        let at = |s| start + Duration::from_secs(s);
        for (code, attempts, state) in [
            (5, &[10][..], NetworkState::AccessDenied),
            (87, &[10, 70, 130, 190, 250], NetworkState::Other),
            (1450, &[10, 40, 100, 220, 520], NetworkState::NoSlots),
        ] {
            let mut local = pending(true);
            local.poll(start, |_| {
                Ok(FakeTrace {
                    alive: false,
                    loss: false,
                })
            });
            assert!(!local.sample(&mut [], start));
            for &seconds in attempts {
                local.poll(at(seconds - 1), unexpected);
                local.poll(at(seconds), |_| Err(failure(code)));
                assert_eq!(local.state, state);
            }
            assert_eq!(local.restarts as usize, attempts.len());
            local.poll(at(3600), unexpected);
        }
    }

    #[test]
    fn event_loss_only_shows_while_the_tracker_reports_continuing_loss() {
        let now = Instant::now();
        let mut local = pending(true);
        local.poll(now, |_| {
            Ok(FakeTrace {
                alive: true,
                loss: true,
            })
        });
        assert!(local.sample(&mut [], now));
        assert_eq!(local.state, NetworkState::EventLoss);
        local.tracker.as_mut().unwrap().loss = false;
        assert!(local.sample(&mut [], now));
        assert_eq!(local.state, NetworkState::Running);
    }

    #[test]
    fn healthy_session_restores_the_short_restart_delay() {
        let start = Instant::now();
        let at = |s| start + Duration::from_secs(s);
        let mut local = pending(true);
        local.poll(start, |_| {
            Ok(FakeTrace {
                alive: false,
                loss: false,
            })
        });
        assert!(!local.sample(&mut [], start));
        local.poll(at(10), |_| Ok(running()));
        assert!(local.sample(&mut [], at(610)));
        local.tracker.as_mut().unwrap().alive = false;
        assert!(!local.sample(&mut [], at(611)));
        local.poll(at(620), unexpected);
        local.poll(at(621), |_| Ok(running()));
        assert_eq!(local.state, NetworkState::Running);
    }

    #[test]
    fn collection_state_serializes_by_category() {
        assert_eq!(
            serde_json::to_value(NetworkState::NoSlots).unwrap(),
            serde_json::json!("noSlots")
        );
        assert_eq!(
            serde_json::to_value(NetworkState::EventLoss).unwrap(),
            serde_json::json!("eventLoss")
        );
        assert_eq!(
            serde_json::to_value(NetworkState::default()).unwrap(),
            serde_json::json!("unknown")
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    #[ignore = "samples live GPU counters for three seconds"]
    fn live_gpu_snapshot_keeps_process_and_device_engine_totals_consistent() {
        let mut collector = Collector::new(MetaStore::new());
        for _ in 0..3 {
            std::thread::sleep(std::time::Duration::from_secs(1));
            let snapshot = collector.sample();
            let mut engines: HashMap<&str, f32> = HashMap::new();
            for process in &snapshot.processes {
                let peak = process
                    .gpu_engines
                    .iter()
                    .map(|e| e.util)
                    .fold(0.0, f32::max);
                assert!((peak - process.gpu).abs() < 0.01);
                for engine in &process.gpu_engines {
                    let value = engines.entry(&engine.id).or_default();
                    *value = (*value + engine.util).min(100.0);
                }
            }
            for gpu in &snapshot.hardware.gpus {
                let prefix = format!("{}:", gpu.info.id);
                let peak = engines
                    .iter()
                    .filter(|(id, _)| id.starts_with(&prefix))
                    .map(|(_, v)| *v)
                    .fold(0.0, f32::max);
                assert!(
                    gpu.util + 0.01 >= peak,
                    "device {}% below process engine {}%",
                    gpu.util,
                    peak
                );
                println!(
                    "{}: total={:.2}% process engines={:.2}% source={:?}",
                    gpu.info.name, gpu.util, peak, gpu.util_source
                );
            }
        }
    }

    #[test]
    #[ignore = "enumerates live GPUs and samples their counters"]
    fn a_gpu_missing_from_a_stale_list_returns_after_one_sample() {
        use crate::gpu_process::{GpuAdapters, GpuMemoryLayout};
        let mut collector = Collector::new(MetaStore::new());
        let real = collector.hardware.gpu_adapters();
        if real.listed.is_empty() {
            return;
        }
        // As after a driver update: the list holds a LUID that is gone and
        // lacks the adapter's new one.
        collector.hardware.forget_gpus();
        collector
            .gpu_processes
            .as_mut()
            .unwrap()
            .set_adapters(GpuAdapters {
                listed: HashMap::from([(0xDEAD_BEEF, GpuMemoryLayout::Discrete)]),
                ignored: real.ignored.clone(),
            });
        std::thread::sleep(std::time::Duration::from_secs(1));
        let stale = collector.sample();
        assert!(stale.hardware.gpus.is_empty());
        assert!(stale.processes.iter().all(|p| p.gpu == 0.0));
        assert!(collector.gpus_enumerated.is_some());
        let found = collector.hardware.gpu_adapters();
        assert_eq!(found, real);
        std::thread::sleep(std::time::Duration::from_secs(1));
        let after = collector.sample();
        let ids: std::collections::HashSet<u64> = after
            .hardware
            .gpus
            .iter()
            .map(|g| g.info.id.parse().unwrap())
            .collect();
        assert_eq!(ids, real.listed.keys().copied().collect());
        assert!(
            after
                .processes
                .iter()
                .any(|p| p.gpu_dedicated.is_some_and(|bytes| bytes > 0))
        );
        let labelled = after
            .processes
            .iter()
            .filter_map(|p| p.gpu_engine.as_deref())
            .collect::<Vec<_>>();
        assert!(labelled.iter().all(|label| label.starts_with("GPU ")));
        assert!(
            collector
                .gpu_processes
                .as_ref()
                .unwrap()
                .unknown_adapters()
                .is_empty()
        );
        println!("re-found {ids:x?}; engines {labelled:?}");
    }
}
