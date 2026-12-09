//! Host-side workers. Sampling only hands off small process identities and
//! reads completed network frames; it never waits for a service round trip.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{Arc, Condvar, Mutex, mpsc};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use goodgood_core::Snapshot;
use goodgood_core::actions::{ActionError, AffinityMask};
use goodgood_core::power::{self, PowerArbiter, PowerBackend, PowerState, Wanted};
use goodgood_core::process::ProcessRow;
use goodgood_core::rules::{self, ProcessRule, RuleEngine, RuleStats};

use crate::{NetworkFrame, Operation, Reply};

const TIMEOUT: Duration = Duration::from_secs(2);

trait Executor: Send + 'static {
    fn refresh(&mut self) -> u64;
    fn apply(
        &mut self,
        rule: &ProcessRule,
        affinity: Option<AffinityMask>,
        pid: u32,
        created: i64,
    ) -> Result<(), ActionError>;
}

struct ServiceExecutor {
    elevated: bool,
    pipe: &'static str,
    route: Result<Option<u32>, String>,
    /// A service process that speaks another protocol. It refuses rules
    /// without running them, so they run here while it keeps running.
    outdated: Option<u32>,
}

impl Executor for ServiceExecutor {
    fn refresh(&mut self) -> u64 {
        self.route = if self.elevated {
            Ok(None)
        } else {
            crate::install::running_pid().map_err(crate::util::message)
        };
        if matches!(self.route, Ok(Some(pid)) if self.outdated == Some(pid)) {
            self.route = Ok(None);
        }
        match self.route {
            Ok(None) => 0,
            Err(_) => 1,
            Ok(Some(pid)) => u64::from(pid) + 2,
        }
    }

    fn apply(
        &mut self,
        rule: &ProcessRule,
        affinity: Option<AffinityMask>,
        pid: u32,
        created: i64,
    ) -> Result<(), ActionError> {
        let server = self
            .route
            .as_ref()
            .map_err(|e| ActionError::Os(e.clone()))?;
        let Some(server) = *server else {
            return rules::apply_rule(rule, affinity, pid, created);
        };
        let reply = match crate::pipe::request_with_timeout(
            self.pipe,
            server,
            Operation::ApplyRule {
                pid,
                create_time: created,
                priority: rule.priority,
                efficiency: rule.efficiency,
                affinity,
            },
            TIMEOUT,
        ) {
            Ok(reply) => reply,
            // Nothing ran. The next refresh reports a local executor, so the
            // engine checks every process again.
            Err(crate::util::INCOMPATIBLE) => {
                self.outdated = Some(server);
                self.route = Ok(None);
                return rules::apply_rule(rule, affinity, pid, created);
            }
            Err(e) => {
                let message = crate::util::message(e);
                self.route = Err(message.clone());
                return Err(ActionError::Os(message));
            }
        };
        match reply {
            Reply::Done => Ok(()),
            Reply::Error(e) => Err(e),
            _ => Err(ActionError::Os(crate::util::message(
                crate::util::INCOMPATIBLE,
            ))),
        }
    }
}

#[derive(Clone)]
struct Target {
    pid: u32,
    created: i64,
    name: Arc<str>,
}

/// One sample as handed to the worker. `names` is present only while a power
/// arbiter is attached and a power rule exists; it holds every process name,
/// including instances whose identity is not known yet.
struct Round {
    targets: Vec<Target>,
    names: Option<Vec<Arc<str>>>,
}

#[derive(Default)]
struct RuleControl {
    rules: Arc<Vec<ProcessRule>>,
    version: u64,
    pending: Option<Round>,
    stats: HashMap<String, RuleStats>,
    /// State of each rule whose program is running and that has a power request.
    power_states: HashMap<String, PowerState>,
    power: Option<Arc<PowerShared>>,
    stop: bool,
}

/// The power arbiter and the backend it drives. The rules worker and the
/// shutdown path share it; neither holds this lock across a service call.
pub struct PowerShared {
    arbiter: Mutex<PowerArbiter>,
    backend: Box<dyn PowerBackend + Send + Sync>,
}

type RuleShared = Arc<(Mutex<RuleControl>, Condvar)>;

pub struct RuleRunner {
    shared: RuleShared,
    thread: Option<JoinHandle<()>>,
}

impl RuleRunner {
    pub fn spawn(elevated: bool) -> Self {
        Self::with_executor(ServiceExecutor {
            elevated,
            pipe: crate::PIPE_NAME,
            route: Ok(None),
            outdated: None,
        })
    }

    fn with_executor(mut executor: impl Executor) -> Self {
        let shared: RuleShared = Arc::default();
        let state = shared.clone();
        let thread = std::thread::Builder::new()
            .name("goodgood-rules".into())
            .spawn(move || {
                let mut engine = RuleEngine::default();
                let mut targets = Vec::new();
                let mut names = None;
                let mut version = u64::MAX;
                let mut previous_executor = None;
                let mut power_states = HashMap::new();
                loop {
                    let (rules, current, power, fresh) = {
                        let mut control = state.0.lock().unwrap();
                        while !control.stop
                            && control.pending.is_none()
                            && control.version == version
                        {
                            control = state.1.wait(control).unwrap();
                        }
                        if control.stop {
                            return;
                        }
                        let fresh = control.pending.is_some();
                        if let Some(round) = control.pending.take() {
                            targets = round.targets;
                            names = round.names;
                        }
                        (
                            control.rules.clone(),
                            control.version,
                            control.power.clone(),
                            fresh,
                        )
                    };
                    if current != version {
                        engine.set_rules((*rules).clone());
                        engine.reset_executor();
                        version = current;
                        if let Some(power) = &power {
                            let enabled = power_rule_ids(&rules);
                            let mut arbiter =
                                power.arbiter.lock().unwrap_or_else(|e| e.into_inner());
                            arbiter.retire(power.backend.as_ref(), &enabled, Instant::now());
                        }
                    }
                    if rules.iter().any(|r| r.enabled && r.has_instance_action()) {
                        let identity = executor.refresh();
                        if previous_executor != Some(identity) {
                            engine.reset_executor();
                            previous_executor = Some(identity);
                        }
                    }
                    engine.apply_with(
                        targets.iter().map(|p| (p.pid, p.created, p.name.as_ref())),
                        |rule, affinity, pid, created| {
                            let stale = {
                                let control = state.0.lock().unwrap();
                                control.stop || control.version != current
                            };
                            if stale {
                                return Err(ActionError::NotFound);
                            }
                            executor.apply(rule, affinity, pid, created)
                        },
                    );
                    // Power follows the sample that just arrived; the arbiter lock
                    // is taken after the service calls above, never during them.
                    if let (Some(power), true, Some(names)) = (&power, fresh, &names) {
                        let wanted = power_wanted(&rules, names);
                        let mut arbiter = power.arbiter.lock().unwrap_or_else(|e| e.into_inner());
                        arbiter.observe(power.backend.as_ref(), Instant::now(), &wanted);
                        power_states = rules
                            .iter()
                            .filter(|r| r.has_power_action())
                            .filter_map(|r| arbiter.state_of(&r.id).map(|s| (r.id.clone(), s)))
                            .collect();
                    }
                    let mut control = state.0.lock().unwrap();
                    if control.version == current {
                        control.stats = engine.stats();
                        control.power_states = power_states.clone();
                    }
                }
            })
            .expect("spawn rule worker");
        Self {
            shared,
            thread: Some(thread),
        }
    }

    pub fn set_rules(&self, rules: Vec<ProcessRule>) {
        let mut control = self.shared.0.lock().unwrap();
        control.rules = Arc::new(rules);
        control.version += 1;
        control.stats.clear();
        control.power_states.clear();
        self.shared.1.notify_one();
    }

    pub fn stats(&self) -> HashMap<String, RuleStats> {
        let control = self.shared.0.lock().unwrap();
        let mut stats = control.stats.clone();
        for (id, state) in &control.power_states {
            let entry = stats.entry(id.clone()).or_default();
            entry.power_active = true;
            entry.power_state = Some(*state);
        }
        stats
    }

    /// Attaches the power arbiter for the machine's active plan. Recovers a
    /// switch left behind by an earlier run first. Call once at startup,
    /// outside test runs.
    pub fn enable_power(&self, marker: PathBuf) {
        self.attach_power(marker, Box::new(power::Windows));
    }

    fn attach_power(&self, marker: PathBuf, backend: Box<dyn PowerBackend + Send + Sync>) {
        let recovery = power::recover(&marker, backend.as_ref());
        let mut arbiter = PowerArbiter::new(marker);
        arbiter.resume(recovery);
        let shared = Arc::new(PowerShared {
            arbiter: Mutex::new(arbiter),
            backend,
        });
        self.shared.0.lock().unwrap().power = Some(shared);
    }

    /// Restores the plan GoodGood switched and stops managing. Safe to call
    /// more than once. Does not wait for the rules worker, which may be inside
    /// a service call, so it returns as soon as the arbiter is free.
    pub fn release_power(&self) {
        let power = self.shared.0.lock().unwrap().power.clone();
        if let Some(power) = power {
            let mut arbiter = power.arbiter.lock().unwrap_or_else(|e| e.into_inner());
            arbiter.release(power.backend.as_ref());
        }
    }

    pub fn observe(&self, processes: &[ProcessRow]) {
        // Names are gathered only when a power rule can use them, so a machine
        // without power rules pays nothing here.
        let wants_names = {
            let control = self.shared.0.lock().unwrap();
            control.power.is_some()
                && control
                    .rules
                    .iter()
                    .any(|r| r.enabled && r.has_power_action())
        };
        let names = wants_names.then(|| processes.iter().map(|p| p.name.clone()).collect());
        let targets = processes
            .iter()
            .filter(|p| p.create_time > 0)
            .map(|p| Target {
                pid: p.pid,
                created: p.create_time,
                name: p.name.clone(),
            })
            .collect();
        self.submit(Round { targets, names });
    }

    fn submit(&self, round: Round) {
        let mut control = self.shared.0.lock().unwrap();
        // A slow service cannot accumulate a queue of obsolete samples.
        control.pending = Some(round);
        self.shared.1.notify_one();
    }

    #[cfg(test)]
    fn submit_targets(&self, targets: Vec<Target>) {
        self.submit(Round {
            targets,
            names: None,
        });
    }
}

/// Ids of the enabled rules that have a power action.
fn power_rule_ids(rules: &[ProcessRule]) -> HashSet<String> {
    rules
        .iter()
        .filter(|r| r.enabled && r.has_power_action())
        .map(|r| r.id.clone())
        .collect()
}

/// The enabled power rules whose program is among `names` this round.
fn power_wanted(rules: &[ProcessRule], names: &[Arc<str>]) -> Vec<Wanted> {
    let candidates: Vec<&ProcessRule> = rules
        .iter()
        .filter(|r| r.enabled && r.has_power_action())
        .collect();
    if candidates.is_empty() {
        return Vec::new();
    }
    let running: HashSet<String> = names.iter().map(|n| n.to_lowercase()).collect();
    candidates
        .into_iter()
        .filter(|r| running.contains(&r.name.trim().to_lowercase()))
        .map(|r| Wanted {
            id: r.id.clone(),
            plan: r.power_plan.as_deref().and_then(power::parse_guid),
            keep: r.keep_awake,
        })
        .collect()
}

impl Drop for RuleRunner {
    fn drop(&mut self) {
        {
            let mut control = self.shared.0.lock().unwrap();
            control.stop = true;
            self.shared.1.notify_one();
        }
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

#[derive(Clone, Default)]
struct CachedNetwork {
    frame: Option<Arc<NetworkFrame>>,
    received: Option<Instant>,
}

#[derive(Default)]
struct Rates {
    previous: Option<Arc<NetworkFrame>>,
    identities: HashMap<u32, i64>,
    values: HashMap<u32, (i64, u64, u64)>,
}

impl Rates {
    fn apply(&mut self, frame: Arc<NetworkFrame>, processes: &mut [ProcessRow]) {
        let same_epoch = self
            .previous
            .as_ref()
            .filter(|p| p.epoch == frame.epoch && p.elapsed_us <= frame.elapsed_us);
        let advance = same_epoch.is_none_or(|p| {
            goodgood_core::net_process::rate_window_ready(Duration::from_micros(
                frame.elapsed_us - p.elapsed_us,
            ))
        });
        if same_epoch.is_none() {
            self.values.clear();
        }
        if let Some(previous) = same_epoch
            && advance
        {
            let old: HashMap<_, _> = previous
                .counters
                .iter()
                .map(|&(pid, generation, _, sent, received)| (pid, (generation, sent, received)))
                .collect();
            let current: HashMap<_, _> = processes.iter().map(|p| (p.pid, p.create_time)).collect();
            let elapsed = frame.elapsed_us - previous.elapsed_us;
            self.values.clear();
            for &(pid, generation, first_us, sent, received) in &frame.counters {
                let Some(&created) = current
                    .get(&pid)
                    .filter(|&&c| self.identities.get(&pid) == Some(&c))
                else {
                    continue;
                };
                let baseline = match old.get(&pid) {
                    Some(&(g, s, r)) if g == generation => Some((s, r)),
                    _ if first_us > previous.elapsed_us => Some((0, 0)),
                    _ => None,
                };
                let Some((s, r)) = baseline else {
                    continue;
                };
                let (Some(sent), Some(received)) = (sent.checked_sub(s), received.checked_sub(r))
                else {
                    continue;
                };
                let rate = |bytes: u64| {
                    ((u128::from(bytes) * 1_000_000) / u128::from(elapsed)).min(u64::MAX as u128)
                        as u64
                };
                self.values
                    .insert(pid, (created, rate(sent), rate(received)));
            }
        }
        for p in processes.iter_mut() {
            p.net_sent = 0;
            p.net_received = 0;
            if let Some(&(created, sent, received)) = self.values.get(&p.pid)
                && created == p.create_time
            {
                p.net_sent = sent;
                p.net_received = received;
            }
        }
        if advance {
            self.identities = processes.iter().map(|p| (p.pid, p.create_time)).collect();
            self.previous = Some(frame);
        }
    }
}

pub struct NetworkClient {
    tx: Option<mpsc::SyncSender<()>>,
    cache: Arc<Mutex<CachedNetwork>>,
    thread: Option<JoinHandle<()>>,
    rates: Rates,
    last_cache: CachedNetwork,
}

impl NetworkClient {
    pub fn spawn() -> Self {
        let mut diagnostics = crate::diagnostics::Probe::default();
        Self::with_reader(move || {
            let pid = crate::util::stage("network service lookup", crate::install::running_pid())
                .ok()??;
            match crate::util::stage(
                "network snapshot request",
                crate::pipe::request_with_timeout(
                    crate::PIPE_NAME,
                    pid,
                    Operation::NetworkSnapshot,
                    TIMEOUT,
                ),
            )
            .ok()?
            {
                Reply::Network(frame) => {
                    if frame.is_none() {
                        diagnostics.collect(pid);
                    }
                    frame
                }
                _ => {
                    goodgood_core::diagnostics::warn(
                        "network snapshot request",
                        "unexpected reply type",
                    );
                    None
                }
            }
        })
    }

    fn with_reader(mut read: impl FnMut() -> Option<NetworkFrame> + Send + 'static) -> Self {
        let (tx, rx) = mpsc::sync_channel(1);
        let cache: Arc<Mutex<CachedNetwork>> = Arc::default();
        let shared = cache.clone();
        let thread = std::thread::Builder::new()
            .name("goodgood-network-client".into())
            .spawn(move || {
                while rx.recv().is_ok() {
                    let frame = read().map(Arc::new);
                    *shared.lock().unwrap() = CachedNetwork {
                        frame,
                        received: Some(Instant::now()),
                    };
                }
            })
            .expect("spawn service network client");
        Self {
            tx: Some(tx),
            cache,
            thread: Some(thread),
            rates: Rates::default(),
            last_cache: CachedNetwork::default(),
        }
    }

    /// Called only by the sampler; this never performs IPC or waits for it.
    pub fn enrich(&mut self, snapshot: &mut Snapshot, interval: Duration) {
        if snapshot.process_network {
            self.rates = Rates::default();
            return;
        }
        if let Some(tx) = &self.tx {
            let _ = tx.try_send(());
        }
        if let Ok(cache) = self.cache.try_lock() {
            self.last_cache = cache.clone();
        }
        let frame = self
            .last_cache
            .received
            .filter(|t| t.elapsed() <= interval * 2 + TIMEOUT)
            .and(self.last_cache.frame.clone());
        if let Some(frame) = frame {
            self.rates.apply(frame, &mut snapshot.processes);
            snapshot.process_network = true;
        } else {
            self.rates = Rates::default();
        }
    }
}

impl Drop for NetworkClient {
    fn drop(&mut self) {
        self.tx = None;
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use goodgood_core::actions::Priority;
    use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

    fn rule(id: &str) -> ProcessRule {
        ProcessRule {
            id: id.into(),
            name: "example.exe".into(),
            enabled: true,
            priority: Some(Priority::Idle),
            efficiency: None,
            ..Default::default()
        }
    }

    fn target(pid: u32) -> Target {
        Target {
            pid,
            created: 10,
            name: "EXAMPLE.EXE".into(),
        }
    }

    fn wait_for(mut condition: impl FnMut() -> bool) {
        let deadline = Instant::now() + Duration::from_secs(5);
        while !condition() {
            assert!(Instant::now() < deadline, "worker did not finish");
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    #[test]
    fn rules_run_here_while_the_service_is_outdated() {
        let name = crate::pipe::tests::name();
        // Answers the rule's request (dropped) and the Ping after it; a third
        // request would find no listener and fail.
        let server = crate::pipe::tests::dropping_server(&name, crate::PROTOCOL - 1, 2);
        let service = std::process::id();
        let mut executor = ServiceExecutor {
            elevated: false,
            pipe: Box::leak(name.into_boxed_str()),
            route: Ok(Some(service)),
            outdated: None,
        };
        // No action: applying it here changes nothing, and succeeds.
        let rule = ProcessRule {
            priority: None,
            ..rule("noop")
        };
        executor.apply(&rule, None, service, 0).unwrap();
        assert_eq!(server.join().unwrap(), ["ApplyRule", "Ping"]);
        assert_eq!(executor.route, Ok(None));
        assert_eq!(executor.outdated, Some(service));
        executor.apply(&rule, None, service, 0).unwrap();
    }

    #[test]
    fn processor_sets_run_here_once_the_service_proves_outdated() {
        let name = crate::pipe::tests::name();
        // Drops the ApplyRule that carries the set, then answers the Ping.
        let server = crate::pipe::tests::dropping_server(&name, crate::PROTOCOL - 1, 2);
        let mut executor = ServiceExecutor {
            elevated: false,
            pipe: Box::leak(name.into_boxed_str()),
            route: Ok(Some(std::process::id())),
            outdated: None,
        };
        let rule = ProcessRule {
            priority: None,
            affinity: Some(goodgood_core::rules::AffinityRule::Processors {
                group: 0,
                processors: vec![0],
            }),
            ..rule("pinned")
        };
        // No such process: the local attempt fails, which shows it ran here.
        let missing = AffinityMask { group: 0, mask: 1 };
        assert!(
            executor
                .apply(&rule, Some(missing), u32::MAX - 1, 0)
                .is_err()
        );
        assert_eq!(server.join().unwrap(), ["ApplyRule", "Ping"]);
        assert_eq!(executor.outdated, Some(std::process::id()));
        assert_eq!(executor.route, Ok(None));
    }

    struct FakeExecutor {
        backend: Arc<AtomicU64>,
        calls: mpsc::Sender<(String, u32)>,
        gate: Option<mpsc::Receiver<()>>,
    }
    impl Executor for FakeExecutor {
        fn refresh(&mut self) -> u64 {
            self.backend.load(Ordering::Relaxed)
        }
        fn apply(
            &mut self,
            rule: &ProcessRule,
            _: Option<AffinityMask>,
            pid: u32,
            _: i64,
        ) -> Result<(), ActionError> {
            self.calls.send((rule.id.clone(), pid)).unwrap();
            if let Some(gate) = self.gate.take() {
                gate.recv_timeout(Duration::from_secs(5)).unwrap();
            }
            if self.backend.load(Ordering::Relaxed) == 0 {
                Err(ActionError::AccessDenied)
            } else {
                Ok(())
            }
        }
    }

    #[test]
    fn slow_rule_never_locks_settings_and_obsolete_samples_are_replaced() {
        let (tx, calls) = mpsc::channel();
        let (release, gate) = mpsc::channel();
        let runner = Arc::new(RuleRunner::with_executor(FakeExecutor {
            backend: Arc::new(AtomicU64::new(1)),
            calls: tx,
            gate: Some(gate),
        }));
        runner.set_rules(vec![rule("old")]);
        runner.submit_targets(vec![target(101), target(102)]);
        assert_eq!(
            calls.recv_timeout(Duration::from_secs(5)).unwrap(),
            ("old".into(), 101)
        );
        let (done, changed) = mpsc::channel();
        let setter = {
            let runner = runner.clone();
            std::thread::spawn(move || {
                runner.submit_targets(vec![target(203)]);
                runner.submit_targets(vec![target(204)]);
                runner.set_rules(vec![rule("new")]);
                assert!(runner.stats().is_empty());
                done.send(()).unwrap();
            })
        };
        let responsive = changed.recv_timeout(Duration::from_secs(2)).is_ok();
        release.send(()).unwrap();
        assert!(responsive, "settings waited for an in-flight service call");
        setter.join().unwrap();
        assert_eq!(
            calls.recv_timeout(Duration::from_secs(5)).unwrap(),
            ("new".into(), 204)
        );
        wait_for(|| runner.stats().get("new").is_some_and(|s| s.applied == 1));
        assert!(calls.try_recv().is_err());
        assert!(!runner.stats().contains_key("old"));
    }

    #[test]
    fn rules_run_once_and_retry_when_the_service_backend_changes() {
        let (tx, calls) = mpsc::channel();
        let backend = Arc::new(AtomicU64::new(0));
        let runner = RuleRunner::with_executor(FakeExecutor {
            backend: backend.clone(),
            calls: tx,
            gate: None,
        });
        runner.set_rules(vec![rule("one")]);
        runner.submit_targets(vec![target(101)]);
        calls.recv_timeout(Duration::from_secs(5)).unwrap();
        wait_for(|| runner.stats().get("one").is_some_and(|s| s.denied == 1));
        runner.submit_targets(vec![target(101)]);
        // A backend change rechecks the same live instance, replacing the old
        // permission-denied count instead of counting it twice.
        backend.store(2, Ordering::Relaxed);
        runner.submit_targets(vec![target(101)]);
        calls.recv_timeout(Duration::from_secs(5)).unwrap();
        wait_for(|| {
            runner
                .stats()
                .get("one")
                .is_some_and(|s| s.applied == 1 && s.denied == 0)
        });
        runner.submit_targets(vec![target(101)]);
        assert!(calls.recv_timeout(Duration::from_millis(50)).is_err());
    }

    pub(super) fn process(pid: u32, created: i64) -> ProcessRow {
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
            create_time: created,
            name: "example.exe".into(),
            path: None,
            description: None,
            company: None,
            version: None,
            facts: Default::default(),
            icon: None,
            web_view: None,
            windows_process: false,
            cpu: 0.0,
            cpu_time: 0,
            private_ws: 0,
            working_set: 0,
            commit: 0,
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
            net_sent: 0,
            net_received: 0,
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

    fn frame(epoch: &str, seconds: u64, bytes: u64) -> Arc<NetworkFrame> {
        Arc::new(NetworkFrame {
            epoch: epoch.into(),
            elapsed_us: seconds * 1_000_000,
            counters: vec![(42, 1, 1, bytes, bytes * 2)],
        })
    }

    #[test]
    fn rates_use_source_time_and_prime_after_restarts_or_pid_reuse() {
        let mut rates = Rates::default();
        let mut processes = vec![process(42, 10)];
        rates.apply(frame("a", 1, 5000), &mut processes);
        assert_eq!(processes[0].net_sent, 0);
        rates.apply(frame("a", 2, 6000), &mut processes);
        assert_eq!(
            (processes[0].net_sent, processes[0].net_received),
            (1000, 2000)
        );
        // A fast UI refresh must neither count the same bytes twice nor flash 0.
        rates.apply(frame("a", 2, 6000), &mut processes);
        assert_eq!(processes[0].net_sent, 1000);
        // Hidden windows sample every five seconds.
        rates.apply(frame("a", 7, 11000), &mut processes);
        assert_eq!(processes[0].net_sent, 1000);
        processes[0].create_time = 20;
        rates.apply(frame("a", 7, 11000), &mut processes);
        assert_eq!(processes[0].net_sent, 0);
        rates.apply(frame("a", 8, 90000), &mut processes);
        assert_eq!(processes[0].net_sent, 0);
        rates.apply(frame("a", 9, 91000), &mut processes);
        assert_eq!(processes[0].net_sent, 1000);
        rates.apply(frame("b", 1, 900000), &mut processes);
        assert_eq!(processes[0].net_sent, 0);
        rates.apply(frame("b", 2, 901000), &mut processes);
        assert_eq!(processes[0].net_sent, 1000);
    }

    #[test]
    fn half_second_samples_compute_distinct_rates_and_clear_when_idle() {
        let mut rates = Rates::default();
        let mut processes = vec![process(42, 10)];
        for tick in 0..10 {
            rates.apply(
                Arc::new(NetworkFrame {
                    epoch: "half-second".into(),
                    elapsed_us: 1_000_000 + tick * 500_000,
                    counters: vec![(42, 1, 1, tick * tick * 250, tick * tick * 500)],
                }),
                &mut processes,
            );
            if tick >= 1 {
                assert_eq!(
                    (processes[0].net_sent, processes[0].net_received),
                    ((2 * tick - 1) * 500, (2 * tick - 1) * 1000),
                    "tick {tick}"
                );
            }
        }
        for tick in 10..14 {
            rates.apply(
                Arc::new(NetworkFrame {
                    epoch: "half-second".into(),
                    elapsed_us: 1_000_000 + tick * 500_000,
                    counters: vec![(42, 1, 1, 20250, 40500)],
                }),
                &mut processes,
            );
            assert_eq!((processes[0].net_sent, processes[0].net_received), (0, 0));
        }
    }

    #[test]
    fn fast_network_frames_tolerate_clock_jitter_and_clear_on_new_epoch() {
        let mut rates = Rates::default();
        let mut processes = vec![process(42, 10)];
        let sample = |epoch: &str, us, bytes| {
            Arc::new(NetworkFrame {
                epoch: epoch.into(),
                elapsed_us: us,
                counters: vec![(42, 1, 0, bytes, bytes * 2)],
            })
        };
        rates.apply(sample("a", 1_000_000, 0), &mut processes);
        rates.apply(sample("a", 1_500_000, 500_000), &mut processes);
        rates.apply(sample("a", 1_999_000, 999_000), &mut processes);
        assert_eq!(processes[0].net_sent, 1_000_000);
        rates.apply(sample("a", 1_999_000, 999_000), &mut processes);
        assert_eq!(processes[0].net_sent, 1_000_000);
        rates.apply(sample("a", 2_200_000, 999_000), &mut processes);
        assert_eq!(processes[0].net_sent, 1_000_000);
        rates.apply(sample("a", 2_500_000, 999_000), &mut processes);
        assert_eq!(processes[0].net_sent, 0);
        rates.apply(sample("b", 10, 0), &mut processes);
        assert_eq!(processes[0].net_sent, 0);
    }

    #[test]
    fn newly_active_process_counters_start_from_zero() {
        let mut rates = Rates::default();
        let mut processes = vec![process(42, 10)];
        rates.apply(
            Arc::new(NetworkFrame {
                epoch: "a".into(),
                elapsed_us: 1_000_000,
                counters: vec![],
            }),
            &mut processes,
        );
        rates.apply(
            Arc::new(NetworkFrame {
                epoch: "a".into(),
                elapsed_us: 2_000_000,
                counters: vec![(42, 1, 2_000_000, 1000, 2000)],
            }),
            &mut processes,
        );
        assert_eq!(
            (processes[0].net_sent, processes[0].net_received),
            (1000, 2000)
        );
    }

    fn snapshot() -> Snapshot {
        Snapshot {
            seq: 1,
            timestamp: 0,
            system: Default::default(),
            hardware: Default::default(),
            processes: vec![process(42, 10)],
            sessions: Vec::new(),
            process_network: false,
        }
    }

    #[test]
    fn network_reads_do_not_block_sampling_and_stale_frames_are_hidden() {
        let (started, entered) = mpsc::channel();
        let (release, gate) = mpsc::channel();
        let mut gate = Some(gate);
        let available = Arc::new(AtomicBool::new(true));
        let flag = available.clone();
        let mut client = NetworkClient::with_reader(move || {
            if let Some(gate) = gate.take() {
                started.send(()).unwrap();
                gate.recv_timeout(Duration::from_secs(5)).unwrap();
            }
            flag.load(Ordering::Relaxed)
                .then(|| (*frame("a", 1, 5000)).clone())
        });
        client.enrich(&mut snapshot(), Duration::from_secs(1));
        entered.recv_timeout(Duration::from_secs(5)).unwrap();
        let start = Instant::now();
        for _ in 0..100 {
            client.enrich(&mut snapshot(), Duration::from_secs(1));
        }
        release.send(()).unwrap();
        assert!(start.elapsed() < Duration::from_secs(1));
        wait_for(|| client.cache.lock().unwrap().frame.is_some());
        let mut s = snapshot();
        client.enrich(&mut s, Duration::from_secs(1));
        assert!(s.process_network);
        available.store(false, Ordering::Relaxed);
        client.enrich(&mut snapshot(), Duration::from_secs(1));
        wait_for(|| client.cache.lock().unwrap().frame.is_none());
        // A concurrent cache write may make try_lock retain the previous frame
        // for one sample. Wait for the sampler to observe the completed read.
        wait_for(|| {
            let mut s = snapshot();
            client.enrich(&mut s, Duration::from_secs(1));
            !s.process_network
        });
        // A wedged server also expires without waiting for its I/O timeout.
        let stale = CachedNetwork {
            frame: Some(frame("a", 1, 50)),
            received: Some(Instant::now() - Duration::from_secs(20)),
        };
        client.last_cache = stale.clone();
        let cache = client.cache.clone();
        let mut guard = cache.lock().unwrap();
        *guard = stale;
        let mut s = snapshot();
        client.enrich(&mut s, Duration::from_secs(5));
        assert!(!s.process_network);
        drop(guard);
    }
}

#[cfg(test)]
mod power_tests {
    use super::*;
    use goodgood_core::power::PlanId;
    use goodgood_core::rules::ProcessRule;
    use std::sync::Condvar;
    use std::sync::atomic::{AtomicBool, Ordering};

    const PLAN_X: &str = "8c5e7fda-e8bf-4a96-9a85-a6e23a8c635c";

    fn plan(n: u32) -> PlanId {
        PlanId {
            data1: n,
            data2: 0,
            data3: 0,
            data4: [0; 8],
        }
    }

    fn power_rule(id: &str, name: &str) -> ProcessRule {
        ProcessRule {
            id: id.into(),
            name: name.into(),
            enabled: true,
            power_plan: Some(PLAN_X.into()),
            keep_awake: Some(power::KeepAwake::System),
            ..Default::default()
        }
    }

    /// Plan switches go to this fake; the test reads `active` directly.
    struct FakePower {
        active: Arc<Mutex<PlanId>>,
        plans: Vec<PlanId>,
    }

    impl PowerBackend for FakePower {
        fn active(&self) -> Result<PlanId, u32> {
            Ok(*self.active.lock().unwrap())
        }
        fn set_active(&self, plan: PlanId) -> Result<(), u32> {
            *self.active.lock().unwrap() = plan;
            Ok(())
        }
        fn plans(&self) -> Result<Vec<PlanId>, u32> {
            Ok(self.plans.clone())
        }
        fn set_keep_awake(&self, _keep: Option<power::KeepAwake>) -> Result<(), u32> {
            Ok(())
        }
    }

    /// Holds the worker inside a service call until the test opens the gate.
    struct Blocking {
        entered: Arc<AtomicBool>,
        gate: Arc<(Mutex<bool>, Condvar)>,
    }

    impl Executor for Blocking {
        fn refresh(&mut self) -> u64 {
            1
        }
        fn apply(
            &mut self,
            _rule: &ProcessRule,
            _affinity: Option<AffinityMask>,
            _pid: u32,
            _created: i64,
        ) -> Result<(), ActionError> {
            self.entered.store(true, Ordering::SeqCst);
            let (lock, cvar) = &*self.gate;
            let mut open = lock.lock().unwrap();
            while !*open {
                open = cvar.wait(open).unwrap();
            }
            Ok(())
        }
    }

    fn process(name: &str, pid: u32, created: i64) -> ProcessRow {
        let mut row = super::tests::process(pid, created);
        row.name = name.into();
        row
    }

    #[test]
    fn power_rules_match_running_names_case_insensitively() {
        let mut disabled = power_rule("off", "game.exe");
        disabled.enabled = false;
        let mut priority_only = power_rule("prio", "game.exe");
        priority_only.power_plan = None;
        priority_only.keep_awake = None;
        let rules = vec![power_rule("p", "Game.EXE"), disabled, priority_only];
        let names: Vec<Arc<str>> = vec!["GAME.exe".into(), "other.exe".into()];
        let wanted = power_wanted(&rules, &names);
        assert_eq!(wanted.len(), 1);
        assert_eq!(wanted[0].id, "p");
        assert_eq!(wanted[0].plan, power::parse_guid(PLAN_X));
        assert_eq!(wanted[0].keep, Some(power::KeepAwake::System));
    }

    #[test]
    fn release_power_returns_while_the_worker_waits_on_a_service_call() {
        let active = Arc::new(Mutex::new(plan(1)));
        let entered = Arc::new(AtomicBool::new(false));
        let gate = Arc::new((Mutex::new(false), Condvar::new()));
        let dir =
            std::env::temp_dir().join(format!("goodgood-service-power-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let marker = dir.join(power::MARKER_FILE);

        let runner = RuleRunner::with_executor(Blocking {
            entered: entered.clone(),
            gate: gate.clone(),
        });
        runner.attach_power(
            marker.clone(),
            Box::new(FakePower {
                active: active.clone(),
                plans: vec![plan(1), power::parse_guid(PLAN_X).unwrap()],
            }),
        );

        // Round 1: the power rule alone switches the plan.
        runner.set_rules(vec![power_rule("p", "game.exe")]);
        runner.observe(&[process("game.exe", 2, 6)]);
        let end = Instant::now() + Duration::from_secs(5);
        while *active.lock().unwrap() != power::parse_guid(PLAN_X).unwrap() && Instant::now() < end
        {
            runner.observe(&[process("game.exe", 2, 6)]);
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(*active.lock().unwrap(), power::parse_guid(PLAN_X).unwrap());

        // Round 2: a priority rule sends the worker into a call that never returns yet.
        let priority = ProcessRule {
            id: "prio".into(),
            name: "blocker.exe".into(),
            enabled: true,
            priority: Some(goodgood_core::actions::Priority::Idle),
            ..Default::default()
        };
        runner.set_rules(vec![power_rule("p", "game.exe"), priority]);
        runner.observe(&[process("blocker.exe", 1, 5), process("game.exe", 2, 6)]);
        let end = Instant::now() + Duration::from_secs(5);
        while !entered.load(Ordering::SeqCst) && Instant::now() < end {
            std::thread::sleep(Duration::from_millis(2));
        }
        assert!(
            entered.load(Ordering::SeqCst),
            "worker should be inside the service call"
        );

        let started = Instant::now();
        runner.release_power();
        let took = started.elapsed();
        assert!(took < Duration::from_secs(1), "release took {took:?}");
        assert_eq!(*active.lock().unwrap(), plan(1), "baseline is back");
        assert!(!marker.exists());

        {
            let (lock, cvar) = &*gate;
            *lock.lock().unwrap() = true;
            cvar.notify_all();
        }
        drop(runner);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
