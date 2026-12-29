//! A read-only view of the containers of a local Docker engine, for the
//! containers page.
//!
//! The engine is spoken to over a Windows named pipe (`http`), with `GET`
//! requests only: nothing here starts, stops or removes anything, and
//! `docker.exe` is never run. Nothing is read until the interface asks for
//! it, which it does only while the window is shown on the containers page;
//! no connection is kept in between. An engine that lives inside a WSL
//! distribution has no pipe on Windows and is not looked for (starting
//! `wsl.exe` can wake a stopped WSL VM), so it reads as not found.
//!
//! One round is one `/version` (until a session is known), one container
//! list, and the statistics of up to `Limits::stats_per_round` running
//! containers, a few at a time, within a time budget. With more containers
//! than that the rest are read in the following rounds. Container names and
//! images reach the screen only: the diagnostic log gets the status, the kind
//! of endpoint and an error code.

mod http;
pub mod model;
#[cfg(test)]
mod testing;

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::Serialize;

use http::{
    Client, Error as HttpError, MAX_DETAIL_BYTES, MAX_LIST_BYTES, MAX_STATS_BYTES,
    MAX_VERSION_BYTES,
};
use model::{EngineVersion, HistoryPoint, ListEntry, StatsSample, Unsupported};

pub use http::{PIPE_PREFIX, valid_pipe_name};

/// Where an engine is looked for, in order, when `DOCKER_HOST` does not
/// name one.
const DEFAULT_PIPES: [(&str, Endpoint); 3] = [
    (r"\\.\pipe\docker_engine", Endpoint::Default),
    (r"\\.\pipe\dockerDesktopLinuxEngine", Endpoint::DesktopLinux),
    (
        r"\\.\pipe\dockerDesktopWindowsEngine",
        Endpoint::DesktopWindows,
    ),
];

/// Which of the places an engine was found in; only this goes to the log.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Endpoint {
    Default,
    DesktopLinux,
    /// Docker Desktop in its Windows containers mode.
    DesktopWindows,
    /// Named by `DOCKER_HOST`, or given by the caller.
    Custom,
}

impl Endpoint {
    fn key(self) -> &'static str {
        match self {
            Self::Default => "default",
            Self::DesktopLinux => "desktopLinux",
            Self::DesktopWindows => "desktopWindows",
            Self::Custom => "custom",
        }
    }
}

/// What the engine is doing, as the page words it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Status {
    Ready,
    /// No engine answers on a Windows pipe.
    NotFound,
    /// The pipe is there and refuses this account.
    AccessDenied,
    Timeout,
    /// `DOCKER_HOST` names a connection this program does not make (tcp,
    /// ssh, unix socket, another machine's pipe).
    UnsupportedEndpoint,
    /// The engine's API and this program's share no version.
    UnsupportedVersion,
    Error,
}

/// A candidate pipe.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Candidate {
    pub pipe: String,
    pub kind: Endpoint,
}

/// The pipes to try. `DOCKER_HOST` names the one to use when it is set; a
/// name that is not a local pipe is refused rather than ignored, so a user who
/// pointed Docker at another machine does not see this machine's engine
/// instead.
pub fn candidates(docker_host: Option<&str>) -> Result<Vec<Candidate>, Status> {
    match docker_host.map(str::trim).filter(|host| !host.is_empty()) {
        None => Ok(DEFAULT_PIPES
            .iter()
            .map(|(pipe, kind)| Candidate {
                pipe: (*pipe).into(),
                kind: *kind,
            })
            .collect()),
        Some(host) => {
            let pipe = pipe_of_host(host).ok_or(Status::UnsupportedEndpoint)?;
            Ok(vec![Candidate {
                pipe,
                kind: Endpoint::Custom,
            }])
        }
    }
}

/// The local pipe a `npipe://` address names (`npipe:////./pipe/name` is the
/// Docker command's own spelling).
fn pipe_of_host(host: &str) -> Option<String> {
    let rest = host.strip_prefix("npipe://")?;
    let normal = rest.replace('/', "\\");
    let trimmed = normal.trim_start_matches('\\');
    // The machine is `.`; anything else is a pipe on another computer.
    let name = trimmed.strip_prefix(".\\pipe\\")?;
    let pipe = format!("{PIPE_PREFIX}{name}");
    valid_pipe_name(&pipe).then_some(pipe)
}

/// How much one round may ask of the engine.
#[derive(Debug, Clone)]
pub struct Limits {
    pub version_timeout: Duration,
    pub list_timeout: Duration,
    pub stats_timeout: Duration,
    /// All the statistics of a round must start within this.
    pub stats_budget: Duration,
    pub stats_per_round: usize,
    /// Statistics requests in flight at once.
    pub workers: usize,
    /// Rows kept of a longer list.
    pub max_rows: usize,
    /// A reading older than this is not used as the first of a pair.
    pub forget_after: Duration,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            version_timeout: Duration::from_millis(1000),
            list_timeout: Duration::from_millis(1500),
            stats_timeout: Duration::from_millis(750),
            stats_budget: Duration::from_secs(2),
            stats_per_round: 16,
            workers: 4,
            max_rows: 2000,
            forget_after: Duration::from_secs(30),
        }
    }
}

/// The engine as the page shows it.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EngineView {
    pub status: Status,
    pub endpoint: Option<Endpoint>,
    /// `linux` or `windows`.
    pub os_type: Option<String>,
    pub version: Option<String>,
    pub api_version: Option<String>,
    /// The process that answers on the pipe, so the page can say who it is.
    pub server_pid: Option<u32>,
    /// A Win32 code or an HTTP status, for the log and nothing else.
    pub error_code: Option<u32>,
}

/// The most recent CPU and memory readings kept for a container's mini curve.
const HISTORY_POINTS: usize = 24;

/// One container row. Rates are bytes per second.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ContainerRow {
    #[serde(flatten)]
    pub entry: ListEntry,
    /// Percent of one CPU.
    pub cpu: Option<f64>,
    pub mem_usage: Option<u64>,
    pub mem_limit: Option<u64>,
    pub net_rx: Option<u64>,
    pub net_tx: Option<u64>,
    pub blk_read: Option<u64>,
    pub blk_write: Option<u64>,
    pub pids: Option<u64>,
    /// Recent readings, oldest first, for the details panel.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub history: Vec<HistoryPoint>,
}

/// The read-only details of one container fetched on demand.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ContainerDetails {
    pub restart_policy: Option<String>,
}

/// What a round returns: the engine and its containers.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ContainerView {
    pub engine: EngineView,
    pub containers: Vec<ContainerRow>,
    /// The rows are the last good read, not this round's.
    pub stale: bool,
    /// When the rows were read, Unix milliseconds; empty if never.
    pub read_at: Option<i64>,
    /// Some usage figures are from an earlier round (more running containers
    /// than one round reads, or a request failed).
    pub stats_partial: bool,
    /// The engine listed more containers than are shown.
    pub truncated: bool,
    /// How many containers the engine listed.
    pub total: usize,
}

/// Why a round could not get a list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Failure {
    NotFound,
    AccessDenied,
    Timeout,
    UnsupportedEndpoint,
    UnsupportedVersion,
    /// A Win32 failure on the pipe.
    Io(u32),
    /// An answer that is not the engine's, or cut short, or too large.
    Protocol,
    Http(u16),
}

impl Failure {
    fn status(self) -> Status {
        match self {
            Self::NotFound => Status::NotFound,
            Self::AccessDenied => Status::AccessDenied,
            Self::Timeout => Status::Timeout,
            Self::UnsupportedEndpoint => Status::UnsupportedEndpoint,
            Self::UnsupportedVersion => Status::UnsupportedVersion,
            Self::Io(_) | Self::Protocol | Self::Http(_) => Status::Error,
        }
    }

    fn code(self) -> Option<u32> {
        match self {
            Self::Io(code) => Some(code),
            Self::Http(status) => Some(status.into()),
            _ => None,
        }
    }

    fn of(error: HttpError) -> Self {
        match error {
            HttpError::NotFound => Self::NotFound,
            HttpError::AccessDenied => Self::AccessDenied,
            HttpError::Timeout => Self::Timeout,
            HttpError::Io(code) => Self::Io(code),
            // An answer that was not the engine's.
            _ => Self::Protocol,
        }
    }

    /// Which of two failures to report: a refusal or a broken answer says
    /// more than "not found".
    fn worse(self, other: Self) -> Self {
        if self == Self::NotFound { other } else { self }
    }
}

/// An engine that answered: the pipe, the version to speak, and what it said
/// about itself.
struct Session {
    client: Client,
    kind: Endpoint,
    api: String,
    engine: EngineVersion,
    server_pid: Option<u32>,
}

impl Session {
    fn windows(&self) -> bool {
        self.engine.os == "windows"
    }
}

/// Counters of one container from its latest reading, and the figures worked
/// out from the last two.
struct Tracked {
    at: Instant,
    sample: StatsSample,
    figures: Figures,
    history: VecDeque<HistoryPoint>,
}

#[derive(Clone, Default)]
struct Figures {
    cpu: Option<f64>,
    mem_usage: Option<u64>,
    mem_limit: Option<u64>,
    net_rx: Option<u64>,
    net_tx: Option<u64>,
    blk_read: Option<u64>,
    blk_write: Option<u64>,
    pids: Option<u64>,
}

/// Reads the engine round by round and keeps what the next round needs: the
/// session, the last counters of each container, and the last good rows.
pub struct DockerMonitor {
    candidates: Result<Vec<Candidate>, Status>,
    limits: Limits,
    session: Option<Session>,
    tracked: HashMap<String, Tracked>,
    cursor: usize,
    last_read: Option<Instant>,
    last_rows: Vec<ContainerRow>,
    last_total: usize,
    last_truncated: bool,
    last_ok: Option<i64>,
    last_engine: Option<EngineView>,
    /// The status last logged, so a lasting failure is logged once.
    logged: Option<Status>,
}

impl Default for DockerMonitor {
    fn default() -> Self {
        Self::new()
    }
}

impl DockerMonitor {
    /// A monitor that looks where Docker puts its pipe, or where
    /// `DOCKER_HOST` says.
    pub fn new() -> Self {
        Self::with_candidates(candidates(std::env::var("DOCKER_HOST").ok().as_deref()))
    }

    /// A monitor for one pipe (the example's `--pipe`, the tests).
    pub fn with_pipe(pipe: &str) -> Self {
        let result = if valid_pipe_name(pipe) {
            Ok(vec![Candidate {
                pipe: pipe.into(),
                kind: Endpoint::Custom,
            }])
        } else {
            Err(Status::UnsupportedEndpoint)
        };
        Self::with_candidates(result)
    }

    fn with_candidates(candidates: Result<Vec<Candidate>, Status>) -> Self {
        Self {
            candidates,
            limits: Limits::default(),
            session: None,
            tracked: HashMap::new(),
            cursor: 0,
            last_read: None,
            last_rows: Vec::new(),
            last_total: 0,
            last_truncated: false,
            last_ok: None,
            last_engine: None,
            logged: None,
        }
    }

    pub fn limits_mut(&mut self) -> &mut Limits {
        &mut self.limits
    }

    /// One round.
    pub fn read(&mut self) -> ContainerView {
        self.read_at(Instant::now())
    }

    /// One round, with `now` as the time of its start (the gap since the
    /// previous round decides whether the counters it kept are still usable).
    pub fn read_at(&mut self, now: Instant) -> ContainerView {
        if self
            .last_read
            .is_some_and(|last| now.saturating_duration_since(last) > self.limits.forget_after)
        {
            // Back after a while (another page, a hidden window): readings
            // from before would give rates over the whole absence.
            self.tracked.clear();
            self.cursor = 0;
        }
        self.last_read = Some(now);
        let session = match self.session.take() {
            Some(session) => session,
            None => match self.establish() {
                Ok(session) => session,
                Err(failure) => return self.unavailable(failure, None),
            },
        };
        let list = match session.client.get(
            &format!("/v{}/containers/json?all=1", session.api),
            MAX_LIST_BYTES,
            self.limits.list_timeout,
        ) {
            Ok(reply) if reply.status == 200 => {
                match model::parse_list(&reply.body, self.limits.max_rows) {
                    Some(list) => list,
                    None => return self.unavailable(Failure::Http(reply.status), Some(session)),
                }
            }
            Ok(reply) => return self.unavailable(Failure::Http(reply.status), Some(session)),
            Err(error) => return self.unavailable(Failure::of(error), Some(session)),
        };
        let (entries, total) = list;
        let partial = self.read_statistics(&session, &entries);
        let rows: Vec<ContainerRow> = entries
            .into_iter()
            .map(|entry| {
                let entry_full_id = entry.full_id.clone();
                let figures = self
                    .tracked
                    .get(&entry.full_id)
                    .map(|tracked| tracked.figures.clone())
                    .unwrap_or_default();
                ContainerRow {
                    entry,
                    cpu: figures.cpu,
                    mem_usage: figures.mem_usage,
                    mem_limit: figures.mem_limit,
                    net_rx: figures.net_rx,
                    net_tx: figures.net_tx,
                    blk_read: figures.blk_read,
                    blk_write: figures.blk_write,
                    pids: figures.pids,
                    history: self
                        .tracked
                        .get(&entry_full_id)
                        .map(|tracked| tracked.history.iter().cloned().collect())
                        .unwrap_or_default(),
                }
            })
            .collect();
        let engine = EngineView {
            status: Status::Ready,
            endpoint: Some(session.kind),
            os_type: Some(session.engine.os.clone()).filter(|os| !os.is_empty()),
            version: Some(session.engine.version.clone()).filter(|v| !v.is_empty()),
            api_version: Some(session.api.clone()),
            server_pid: session.server_pid,
            error_code: None,
        };
        self.logged = None;
        self.last_rows = rows.clone();
        self.last_total = total;
        self.last_truncated = total > rows.len();
        self.last_ok = Some(unix_millis());
        self.last_engine = Some(engine.clone());
        self.session = Some(session);
        ContainerView {
            engine,
            containers: rows,
            stale: false,
            read_at: self.last_ok,
            stats_partial: partial,
            truncated: self.last_truncated,
            total,
        }
    }

    /// Finds an engine: the first candidate that answers `/version` with a
    /// version this program can speak. Of the failures the most telling one
    /// is reported (a refusal over "not found").
    fn establish(&mut self) -> Result<Session, Failure> {
        let Ok(candidates) = self.candidates.clone() else {
            return Err(Failure::UnsupportedEndpoint);
        };
        let mut failure = Failure::NotFound;
        for candidate in candidates {
            let client = Client::new(&candidate.pipe);
            let reply = match client.get("/version", MAX_VERSION_BYTES, self.limits.version_timeout)
            {
                Ok(reply) => reply,
                Err(error) => {
                    failure = failure.worse(Failure::of(error));
                    continue;
                }
            };
            if reply.status != 200 {
                failure = failure.worse(Failure::Http(reply.status));
                continue;
            }
            let Some(engine) = model::parse_version(&reply.body) else {
                failure = failure.worse(Failure::Http(reply.status));
                continue;
            };
            match model::negotiate(&engine) {
                Ok(api) => {
                    return Ok(Session {
                        client,
                        kind: candidate.kind,
                        api: api.to_string(),
                        engine,
                        server_pid: reply.server_pid,
                    });
                }
                Err(Unsupported::EngineTooNew | Unsupported::EngineTooOld) => {
                    failure = failure.worse(Failure::UnsupportedVersion);
                }
            }
        }
        Err(failure)
    }

    /// The view for a round that got no list: the last good rows, marked as
    /// not current. A session that answered the version but failed the list
    /// is dropped, so the next round starts again from the pipe.
    fn unavailable(&mut self, failure: Failure, session: Option<Session>) -> ContainerView {
        let kind = session
            .as_ref()
            .map(|s| s.kind)
            .or(self.last_engine.as_ref().and_then(|e| e.endpoint));
        let status = failure.status();
        // Not finding an engine is ordinary on a machine without one: only a
        // failure of an engine that is there is worth a line.
        if status != Status::NotFound && self.logged != Some(status) {
            crate::diagnostics::warn(
                "docker engine unavailable",
                format!(
                    "status={status:?}; endpoint={}; code={}",
                    kind.map_or("none", Endpoint::key),
                    failure.code().unwrap_or(0)
                ),
            );
        }
        self.logged = Some(status);
        let (os_type, version, api_version) = match &self.last_engine {
            Some(engine) => (
                engine.os_type.clone(),
                engine.version.clone(),
                engine.api_version.clone(),
            ),
            None => (None, None, None),
        };
        ContainerView {
            engine: EngineView {
                status,
                endpoint: kind,
                os_type,
                version,
                api_version,
                server_pid: None,
                error_code: failure.code(),
            },
            containers: self.last_rows.clone(),
            stale: true,
            read_at: self.last_ok,
            stats_partial: false,
            truncated: self.last_truncated,
            total: self.last_total,
        }
    }

    /// Reads the statistics of the next running containers in turn and folds
    /// them into the figures. True when some figure in the list is from an
    /// earlier round.
    fn read_statistics(&mut self, session: &Session, entries: &[ListEntry]) -> bool {
        let running: Vec<&ListEntry> = entries.iter().filter(|entry| entry.running()).collect();
        // Containers that are gone, or not running, keep no counters.
        let alive: HashSet<&str> = running.iter().map(|entry| entry.full_id.as_str()).collect();
        self.tracked.retain(|id, _| alive.contains(id.as_str()));
        if running.is_empty() {
            self.cursor = 0;
            return false;
        }
        let take = running.len().min(self.limits.stats_per_round);
        let start = self.cursor % running.len();
        let chosen: Vec<&ListEntry> = (0..take)
            .map(|offset| running[(start + offset) % running.len()])
            .collect();
        self.cursor = (start + take) % running.len();
        let results = self.fetch_statistics(session, &chosen);
        let mut failed = false;
        let windows = session.windows();
        for (entry, result) in chosen.iter().zip(results) {
            let Some((at, sample)) = result else {
                failed = true;
                continue;
            };
            let figures = match self.tracked.get(&entry.full_id) {
                Some(before) => {
                    let wall = at.saturating_duration_since(before.at);
                    figures_between(&before.sample, &sample, windows, wall)
                }
                None => figures_of(&sample),
            };
            let point = HistoryPoint {
                cpu: figures.cpu,
                mem: figures.mem_usage,
            };
            match self.tracked.get_mut(&entry.full_id) {
                Some(tracked) => {
                    tracked.at = at;
                    tracked.sample = sample;
                    tracked.figures = figures;
                    tracked.history.push_back(point);
                    while tracked.history.len() > HISTORY_POINTS {
                        tracked.history.pop_front();
                    }
                }
                None => {
                    let mut history = VecDeque::new();
                    history.push_back(point);
                    self.tracked.insert(
                        entry.full_id.clone(),
                        Tracked {
                            at,
                            sample,
                            figures,
                            history,
                        },
                    );
                }
            }
        }
        // Every running container has a reading from this round, or an older
        // one, or none yet.
        failed
            || running.len() > take
            || running
                .iter()
                .any(|entry| !self.tracked.contains_key(&entry.full_id))
    }

    /// Reads one container's read-only details (`/containers/{id}/json`) for
    /// the details panel. Only `GET` is sent; the identifier is checked before
    /// it enters the path and is never logged.
    fn details(&mut self, id: &str) -> Result<ContainerDetails, &'static str> {
        let valid =
            !id.is_empty() && id.len() <= 128 && id.bytes().all(|b| b.is_ascii_alphanumeric());
        if !valid {
            return Err("notFound");
        }
        let session = match self.session.take() {
            Some(session) => session,
            None => match self.establish() {
                Ok(session) => session,
                Err(_) => return Err("unavailable"),
            },
        };
        let path = format!("/v{}/containers/{}/json", session.api, id);
        let outcome = match session
            .client
            .get(&path, MAX_DETAIL_BYTES, self.limits.list_timeout)
        {
            Ok(reply) if reply.status == 200 => Ok(ContainerDetails {
                restart_policy: model::parse_restart_policy(&reply.body),
            }),
            Ok(reply) if reply.status == 404 => Err("notFound"),
            Ok(_) | Err(HttpError::Malformed | HttpError::Truncated | HttpError::TooLarge) => {
                Err("failed")
            }
            Err(HttpError::NotFound) => Err("notFound"),
            Err(_) => Err("failed"),
        };
        if !matches!(outcome, Err("failed")) {
            self.session = Some(session);
        }
        outcome
    }

    /// The statistics of `chosen`, in order, read by at most `workers`
    /// connections at once; a request that fails, or that the budget did not
    /// leave time for, is empty.
    fn fetch_statistics(
        &self,
        session: &Session,
        chosen: &[&ListEntry],
    ) -> Vec<Option<(Instant, StatsSample)>> {
        let deadline = Instant::now() + self.limits.stats_budget;
        let slots: Vec<Mutex<Option<(Instant, StatsSample)>>> =
            chosen.iter().map(|_| Mutex::new(None)).collect();
        let next = AtomicUsize::new(0);
        let timeout = self.limits.stats_timeout;
        let windows = session.windows();
        let work = || {
            loop {
                let index = next.fetch_add(1, Ordering::AcqRel);
                let Some(entry) = chosen.get(index) else {
                    return;
                };
                let left = deadline.saturating_duration_since(Instant::now());
                // No time for another request: leave the rest for the next
                // round.
                if left < Duration::from_millis(50) {
                    return;
                }
                let path = format!(
                    "/v{}/containers/{}/stats?stream=false&one-shot=true",
                    session.api, entry.full_id
                );
                let reply = session
                    .client
                    .get(&path, MAX_STATS_BYTES, timeout.min(left));
                let sample = match reply {
                    Ok(reply) if reply.status == 200 => model::parse_stats(&reply.body, windows),
                    _ => None,
                };
                if let Some(sample) = sample {
                    *slots[index].lock().unwrap() = Some((Instant::now(), sample));
                }
            }
        };
        let workers = self.limits.workers.clamp(1, http::MAX_CONNECTIONS);
        let work = &work;
        std::thread::scope(|scope| {
            for _ in 1..workers.min(chosen.len()) {
                // A thread that cannot start leaves its share to the others.
                let _ = std::thread::Builder::new()
                    .name("goodgood-docker".into())
                    .spawn_scoped(scope, work);
            }
            work();
        });
        slots
            .into_iter()
            .map(|slot| slot.into_inner().unwrap())
            .collect()
    }
}

/// What one reading shows by itself: no rate or CPU use yet.
fn figures_of(sample: &StatsSample) -> Figures {
    Figures {
        mem_usage: sample.mem_usage,
        mem_limit: sample.mem_limit,
        pids: sample.pids,
        ..Default::default()
    }
}

/// What two readings show: the first's figures plus the CPU use and the rates
/// over the time between them.
fn figures_between(
    before: &StatsSample,
    after: &StatsSample,
    windows: bool,
    wall: Duration,
) -> Figures {
    let over = model::interval(before, after, wall);
    Figures {
        cpu: model::cpu_percent(before, after, windows, wall),
        net_rx: model::rate(before.net_rx, after.net_rx, over),
        net_tx: model::rate(before.net_tx, after.net_tx, over),
        blk_read: model::rate(before.blk_read, after.blk_read, over),
        blk_write: model::rate(before.blk_write, after.blk_write, over),
        ..figures_of(after)
    }
}

fn unix_millis() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_millis() as i64)
}

/// The monitor behind the interface's command: one at a time, and the
/// interface's own request de-duplication keeps a second round from queuing
/// behind a slow first.
#[derive(Default)]
pub struct Shared(Mutex<DockerMonitor>);

impl Shared {
    pub fn read(&self) -> ContainerView {
        // A round that panicked leaves a monitor that starts over.
        let mut monitor = match self.0.lock() {
            Ok(monitor) => monitor,
            Err(poisoned) => {
                self.0.clear_poison();
                let mut monitor = poisoned.into_inner();
                *monitor = DockerMonitor::new();
                monitor
            }
        };
        monitor.read()
    }

    /// Fetches one container's read-only details on behalf of the interface.
    pub fn details(&self, id: &str) -> Result<ContainerDetails, &'static str> {
        let mut monitor = match self.0.lock() {
            Ok(monitor) => monitor,
            Err(poisoned) => {
                self.0.clear_poison();
                let mut monitor = poisoned.into_inner();
                *monitor = DockerMonitor::new();
                monitor
            }
        };
        monitor.details(id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use testing::{Mock, Reply};

    #[test]
    fn docker_host_chooses_the_endpoint() {
        let defaults = candidates(None).unwrap();
        assert_eq!(
            defaults.iter().map(|c| c.kind).collect::<Vec<_>>(),
            [
                Endpoint::Default,
                Endpoint::DesktopLinux,
                Endpoint::DesktopWindows
            ]
        );
        assert_eq!(candidates(Some("  ")).unwrap(), defaults);
        let custom = |host| candidates(Some(host));
        for host in [
            "npipe:////./pipe/docker_engine",
            "npipe://./pipe/docker_engine",
            "npipe://\\\\.\\pipe\\docker_engine",
        ] {
            assert_eq!(
                custom(host).unwrap(),
                vec![Candidate {
                    pipe: r"\\.\pipe\docker_engine".into(),
                    kind: Endpoint::Custom
                }],
                "{host}"
            );
        }
        // Not a connection this program makes, or a pipe of another machine:
        // refused, never replaced by a local default.
        for host in [
            "tcp://127.0.0.1:2375",
            "ssh://user@host",
            "unix:///var/run/docker.sock",
            "npipe://server/pipe/docker_engine",
            "npipe:////./pipe/a/b",
            "npipe:////./pipe/",
            "npipe:",
            "docker_engine",
        ] {
            assert_eq!(custom(host), Err(Status::UnsupportedEndpoint), "{host}");
        }
    }

    #[test]
    fn an_unusable_endpoint_is_a_status_and_opens_nothing() {
        let mut monitor = DockerMonitor::with_candidates(candidates(Some("tcp://127.0.0.1:1")));
        let view = monitor.read();
        assert_eq!(view.engine.status, Status::UnsupportedEndpoint);
        assert!(view.containers.is_empty() && view.stale);
        let mut monitor = DockerMonitor::with_pipe("not a pipe");
        assert_eq!(monitor.read().engine.status, Status::UnsupportedEndpoint);
    }

    #[test]
    fn a_missing_pipe_is_not_found() {
        let mut monitor = DockerMonitor::with_pipe(&testing::unused_pipe_name());
        let view = monitor.read();
        assert_eq!(view.engine.status, Status::NotFound);
        assert!(view.containers.is_empty());
        assert_eq!(view.read_at, None);
        assert_eq!(view.engine.error_code, None);
    }

    /// A made-up list of `count` containers, `running` of them running; the
    /// names are invented.
    fn list(count: usize, running: usize) -> String {
        let items: Vec<String> = (0..count)
            .map(|i| {
                format!(
                    r#"{{"Id":"{i:064x}","Names":["/c{i}"],"Image":"img{i}","State":"{}","Status":"s","Created":{}}}"#,
                    if i < running { "running" } else { "exited" },
                    1_700_000_000 + i
                )
            })
            .collect();
        format!("[{}]", items.join(","))
    }

    fn version(api: &str, min: &str, os: &str) -> String {
        format!(
            r#"{{"Version":"99.1.2","ApiVersion":"{api}","MinAPIVersion":"{min}","Os":"{os}"}}"#
        )
    }

    /// A stats document whose counters grow with `step` (1, 2, ...).
    fn stats(step: u64, os: &str) -> String {
        if os == "windows" {
            return format!(
                r#"{{"read":"2024-05-06T07:08:{:02}Z","num_procs":2,"cpu_stats":{{"cpu_usage":{{"total_usage":{}}}}},"memory_stats":{{"privateworkingset":5000}},"networks":{{"n":{{"rx_bytes":{},"tx_bytes":{}}}}},"storage_stats":{{"read_size_bytes":{},"write_size_bytes":0}}}}"#,
                step * 2,
                step * 4_000_000,
                step * 2000,
                step * 1000,
                step * 600
            );
        }
        format!(
            r#"{{"read":"2024-05-06T07:08:{:02}Z","cpu_stats":{{"cpu_usage":{{"total_usage":{}}},"system_cpu_usage":{},"online_cpus":2}},"memory_stats":{{"usage":3000,"limit":8192,"stats":{{"inactive_file":1000}}}},"networks":{{"n":{{"rx_bytes":{},"tx_bytes":{}}}}},"blkio_stats":{{"io_service_bytes_recursive":[{{"op":"read","value":{}}},{{"op":"write","value":7}}]}},"pids_stats":{{"current":3}}}}"#,
            step * 2,
            step * 100_000_000,
            step * 1_000_000_000,
            step * 2000,
            step * 1000,
            step * 600
        )
    }

    #[test]
    fn readings_keep_a_bounded_history_and_inspect_reads_restart_policy() {
        let rounds = std::sync::Arc::new(AtomicUsize::new(0));
        let server = Mock::start({
            let rounds = rounds.clone();
            move |path: &str| {
                if path == "/version" {
                    Reply::json(&version("1.52", "1.44", "linux"))
                } else if path == "/v1.52/containers/json?all=1" {
                    rounds.fetch_add(1, Ordering::AcqRel);
                    Reply::json(&list(1, 1))
                } else if path.contains("/stats?stream=false&one-shot=true") {
                    Reply::json(&stats(rounds.load(Ordering::Acquire) as u64, "linux"))
                } else if path.ends_with("/json") {
                    if path.contains("/missing/") {
                        Reply::status(404, "{}")
                    } else {
                        Reply::json(r#"{"HostConfig":{"RestartPolicy":{"Name":"always"}}}"#)
                    }
                } else {
                    Reply::status(404, "{}")
                }
            }
        });
        let mut monitor = DockerMonitor::with_pipe(server.pipe());
        let mut view = monitor.read();
        for _ in 0..30 {
            view = monitor.read();
        }
        let row = &view.containers[0];
        assert!(row.history.len() >= 2 && row.history.len() <= super::HISTORY_POINTS);
        let id = row.entry.full_id.clone();
        let details = monitor.details(&id).unwrap();
        assert_eq!(details.restart_policy.as_deref(), Some("always"));
        assert_eq!(monitor.details("missing").err(), Some("notFound"));
        assert_eq!(monitor.details("../bad").err(), Some("notFound"));
        assert!(server.methods().iter().all(|method| method == "GET"));
    }

    #[test]
    fn a_round_reads_the_list_and_the_figures_between_two_rounds() {
        let rounds = std::sync::Arc::new(AtomicUsize::new(0));
        let server = Mock::start({
            let rounds = rounds.clone();
            move |path: &str| {
                if path == "/version" {
                    Reply::json(&version("1.52", "1.44", "linux"))
                } else if path == "/v1.52/containers/json?all=1" {
                    rounds.fetch_add(1, Ordering::AcqRel);
                    Reply::json(&list(3, 2))
                } else if path.contains("/stats?stream=false&one-shot=true") {
                    Reply::json(&stats(rounds.load(Ordering::Acquire) as u64, "linux"))
                } else {
                    Reply::status(404, "{}")
                }
            }
        });
        let mut monitor = DockerMonitor::with_pipe(server.pipe());
        let first = monitor.read();
        assert_eq!(first.engine.status, Status::Ready);
        assert_eq!(first.engine.version.as_deref(), Some("99.1.2"));
        assert_eq!(first.engine.os_type.as_deref(), Some("linux"));
        assert_eq!(first.engine.api_version.as_deref(), Some("1.52"));
        assert_eq!(first.engine.server_pid, Some(std::process::id()));
        assert_eq!((first.containers.len(), first.total), (3, 3));
        assert!(!first.stale && !first.truncated && !first.stats_partial);
        let running: Vec<_> = first
            .containers
            .iter()
            .filter(|c| c.entry.running())
            .collect();
        assert_eq!(running.len(), 2);
        // The first reading has memory and PIDs but no CPU or rates yet.
        for row in &running {
            assert_eq!((row.mem_usage, row.mem_limit), (Some(2000), Some(8192)));
            assert_eq!((row.pids, row.cpu, row.net_rx), (Some(3), None, None));
        }
        let stopped = first
            .containers
            .iter()
            .find(|c| !c.entry.running())
            .unwrap();
        assert_eq!((stopped.mem_usage, stopped.cpu), (None, None));
        // The second reading works the figures out from the first: 1 s of
        // container time over 1 s of host on 2 CPUs is 20 %; the engine's
        // clock moved 2 s.
        let second = monitor.read();
        for row in second.containers.iter().filter(|c| c.entry.running()) {
            let cpu = row.cpu.expect("cpu from two readings");
            assert!((cpu - 20.0).abs() < 1e-9, "{cpu}");
            assert_eq!((row.net_rx, row.net_tx), (Some(1000), Some(500)));
            assert_eq!(row.blk_read, Some(300));
        }
    }

    #[test]
    fn windows_containers_read_their_own_counters() {
        let rounds = std::sync::Arc::new(AtomicUsize::new(0));
        let server = Mock::start({
            let rounds = rounds.clone();
            move |path: &str| {
                if path == "/version" {
                    Reply::json(&version("1.44", "1.24", "windows"))
                } else if path.ends_with("/containers/json?all=1") {
                    rounds.fetch_add(1, Ordering::AcqRel);
                    Reply::json(&list(1, 1))
                } else {
                    Reply::json(&stats(rounds.load(Ordering::Acquire) as u64, "windows"))
                }
            }
        });
        let mut monitor = DockerMonitor::with_pipe(server.pipe());
        monitor.read();
        let view = monitor.read();
        let row = &view.containers[0];
        // 2 s on 2 processors is 4e7 intervals; 4e6 used: 10 %.
        assert!((row.cpu.unwrap() - 10.0).abs() < 1e-9, "{:?}", row.cpu);
        assert_eq!((row.mem_usage, row.mem_limit), (Some(5000), None));
        assert_eq!(view.engine.os_type.as_deref(), Some("windows"));
        assert_eq!(view.engine.api_version.as_deref(), Some("1.44"));
    }

    #[test]
    fn an_engine_newer_than_the_client_is_asked_for_the_clients_newest() {
        let server = Mock::start(|path: &str| {
            if path == "/version" {
                Reply::json(&version("1.99", "1.44", "linux"))
            } else if path == "/v1.52/containers/json?all=1" {
                Reply::json("[]")
            } else {
                Reply::status(400, r#"{"message":"client version too new"}"#)
            }
        });
        let view = DockerMonitor::with_pipe(server.pipe()).read();
        assert_eq!(view.engine.status, Status::Ready);
        assert_eq!(view.engine.api_version.as_deref(), Some("1.52"));
    }

    #[test]
    fn an_engine_with_no_common_version_is_unsupported() {
        for (api, min) in [("2.10", "2.0"), ("1.10", "1.7")] {
            let server = Mock::start(move |_: &str| Reply::json(&version(api, min, "linux")));
            let view = DockerMonitor::with_pipe(server.pipe()).read();
            assert_eq!(view.engine.status, Status::UnsupportedVersion, "{api}");
            assert!(view.containers.is_empty());
        }
    }

    #[test]
    fn the_second_candidate_is_tried_when_the_first_is_missing() {
        let server = Mock::start(|path: &str| {
            if path == "/version" {
                Reply::json(&version("1.47", "1.24", "linux"))
            } else {
                Reply::json("[]")
            }
        });
        let mut monitor = DockerMonitor::with_candidates(Ok(vec![
            Candidate {
                pipe: testing::unused_pipe_name(),
                kind: Endpoint::Default,
            },
            Candidate {
                pipe: server.pipe().into(),
                kind: Endpoint::DesktopLinux,
            },
        ]));
        let view = monitor.read();
        assert_eq!(view.engine.status, Status::Ready);
        assert_eq!(view.engine.endpoint, Some(Endpoint::DesktopLinux));
    }

    #[test]
    fn a_refusal_outranks_a_missing_pipe() {
        let refusing = Mock::refusing();
        let mut monitor = DockerMonitor::with_candidates(Ok(vec![
            Candidate {
                pipe: refusing.pipe().into(),
                kind: Endpoint::Default,
            },
            Candidate {
                pipe: testing::unused_pipe_name(),
                kind: Endpoint::DesktopLinux,
            },
        ]));
        let view = monitor.read();
        assert_eq!(view.engine.status, Status::AccessDenied);
        assert_eq!(view.engine.error_code, None);
    }

    #[test]
    fn a_failure_after_a_good_read_keeps_the_rows_as_stale() {
        let alive = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true));
        let server = Mock::start({
            let alive = alive.clone();
            move |path: &str| {
                if !alive.load(Ordering::Acquire) {
                    return Reply::Close;
                }
                if path == "/version" {
                    Reply::json(&version("1.47", "1.24", "linux"))
                } else if path.contains("/stats") {
                    Reply::json(&stats(1, "linux"))
                } else {
                    Reply::json(&list(2, 0))
                }
            }
        });
        let mut monitor = DockerMonitor::with_pipe(server.pipe());
        let good = monitor.read();
        assert_eq!(good.containers.len(), 2);
        alive.store(false, Ordering::Release);
        let bad = monitor.read();
        // The engine closed without answering.
        assert_eq!(bad.engine.status, Status::Error);
        assert!(bad.stale);
        assert_eq!(bad.containers, good.containers);
        assert_eq!(bad.read_at, good.read_at);
        assert_eq!(bad.engine.version.as_deref(), Some("99.1.2"));
        // It comes back: a fresh session, not stale any more.
        alive.store(true, Ordering::Release);
        let back = monitor.read();
        assert_eq!(back.engine.status, Status::Ready);
        assert!(!back.stale);
    }

    #[test]
    fn an_error_answer_is_an_error_with_its_status() {
        let server = Mock::start(|path: &str| {
            if path == "/version" {
                Reply::json(&version("1.47", "1.24", "linux"))
            } else {
                Reply::status(500, "{}")
            }
        });
        let view = DockerMonitor::with_pipe(server.pipe()).read();
        assert_eq!(view.engine.status, Status::Error);
        assert_eq!(view.engine.error_code, Some(500));
        // Not JSON from something that is not the engine.
        let imposter = Mock::start(|_: &str| Reply::json("<html>hello</html>"));
        let view = DockerMonitor::with_pipe(imposter.pipe()).read();
        assert_eq!(view.engine.status, Status::Error);
    }

    #[test]
    fn a_slow_engine_times_out() {
        let server = Mock::start(|_: &str| Reply::Slow(Duration::from_secs(3)));
        let mut monitor = DockerMonitor::with_pipe(server.pipe());
        monitor.limits_mut().version_timeout = Duration::from_millis(250);
        let started = Instant::now();
        let view = monitor.read();
        assert_eq!(view.engine.status, Status::Timeout);
        assert!(
            started.elapsed() < Duration::from_secs(2),
            "{:?}",
            started.elapsed()
        );
    }

    #[test]
    fn a_large_list_is_read_a_share_at_a_time_with_limited_connections() {
        let concurrent = std::sync::Arc::new(AtomicUsize::new(0));
        let peak = std::sync::Arc::new(AtomicUsize::new(0));
        let asked = std::sync::Arc::new(Mutex::new(Vec::<String>::new()));
        let server = Mock::start({
            let (concurrent, peak, asked) = (concurrent.clone(), peak.clone(), asked.clone());
            move |path: &str| {
                if path == "/version" {
                    Reply::json(&version("1.47", "1.24", "linux"))
                } else if path.contains("/containers/json") {
                    Reply::json(&list(40, 40))
                } else {
                    let now = concurrent.fetch_add(1, Ordering::AcqRel) + 1;
                    peak.fetch_max(now, Ordering::AcqRel);
                    asked.lock().unwrap().push(path.to_owned());
                    std::thread::sleep(Duration::from_millis(40));
                    concurrent.fetch_sub(1, Ordering::AcqRel);
                    Reply::json(&stats(1, "linux"))
                }
            }
        });
        let mut monitor = DockerMonitor::with_pipe(server.pipe());
        let first = monitor.read();
        assert_eq!(first.containers.len(), 40);
        // At most one share of the statistics, never more than the cap in flight.
        assert_eq!(asked.lock().unwrap().len(), 16);
        assert!(
            peak.load(Ordering::Acquire) <= 4,
            "{}",
            peak.load(Ordering::Acquire)
        );
        assert!(peak.load(Ordering::Acquire) >= 2, "no parallelism was used");
        assert!(first.stats_partial);
        // Later rounds take the next ones, so every container is read in turn.
        monitor.read();
        monitor.read();
        let all: std::collections::HashSet<String> =
            asked.lock().unwrap().iter().cloned().collect();
        assert_eq!(all.len(), 40);
        let view = monitor.read();
        assert!(view.containers.iter().all(|row| row.mem_usage.is_some()));
        // Every request was a stats request for a listed container.
        assert!(asked.lock().unwrap().iter().all(|path| {
            path.starts_with("/v1.47/containers/")
                && path.ends_with("/stats?stream=false&one-shot=true")
        }));
    }

    #[test]
    fn a_round_stops_asking_when_its_budget_is_spent() {
        let server = Mock::start(|path: &str| {
            if path == "/version" {
                Reply::json(&version("1.47", "1.24", "linux"))
            } else if path.contains("/containers/json") {
                Reply::json(&list(16, 16))
            } else {
                std::thread::sleep(Duration::from_millis(200));
                Reply::json(&stats(1, "linux"))
            }
        });
        let mut monitor = DockerMonitor::with_pipe(server.pipe());
        monitor.limits_mut().stats_budget = Duration::from_millis(500);
        monitor.limits_mut().workers = 2;
        let started = Instant::now();
        let view = monitor.read();
        // 16 requests of 200 ms on 2 connections would take 1.6 s.
        assert!(
            started.elapsed() < Duration::from_millis(1400),
            "{:?}",
            started.elapsed()
        );
        assert!(view.stats_partial);
        assert_eq!(view.containers.len(), 16);
        assert!(view.containers.iter().any(|row| row.mem_usage.is_some()));
        assert!(view.containers.iter().any(|row| row.mem_usage.is_none()));
    }

    #[test]
    fn one_failed_statistics_request_does_not_fail_the_round() {
        let server = Mock::start(|path: &str| {
            if path == "/version" {
                Reply::json(&version("1.47", "1.24", "linux"))
            } else if path.contains("/containers/json") {
                Reply::json(&list(3, 3))
            } else if path.contains(&format!("{:064x}", 1)) {
                Reply::status(500, "{}")
            } else if path.contains(&format!("{:064x}", 2)) {
                Reply::json("garbage")
            } else {
                Reply::json(&stats(1, "linux"))
            }
        });
        let view = DockerMonitor::with_pipe(server.pipe()).read();
        assert_eq!(view.engine.status, Status::Ready);
        assert!(view.stats_partial);
        let figures: Vec<bool> = view
            .containers
            .iter()
            .map(|row| row.mem_usage.is_some())
            .collect();
        assert_eq!(figures, [true, false, false]);
    }

    #[test]
    fn counters_from_before_an_absence_are_not_used() {
        let rounds = std::sync::Arc::new(AtomicUsize::new(0));
        let server = Mock::start({
            let rounds = rounds.clone();
            move |path: &str| {
                if path == "/version" {
                    Reply::json(&version("1.47", "1.24", "linux"))
                } else if path.contains("/containers/json") {
                    rounds.fetch_add(1, Ordering::AcqRel);
                    Reply::json(&list(1, 1))
                } else {
                    Reply::json(&stats(rounds.load(Ordering::Acquire) as u64, "linux"))
                }
            }
        });
        let mut monitor = DockerMonitor::with_pipe(server.pipe());
        let start = Instant::now();
        monitor.read_at(start);
        assert!(
            monitor.read_at(start + Duration::from_secs(3)).containers[0]
                .cpu
                .is_some()
        );
        // Back after a minute away: the first reading again.
        let later = monitor.read_at(start + Duration::from_secs(70));
        assert_eq!(later.containers[0].cpu, None);
        assert_eq!(later.containers[0].mem_usage, Some(2000));
    }

    #[test]
    fn rows_beyond_the_limit_are_counted_not_kept() {
        let server = Mock::start(|path: &str| {
            if path == "/version" {
                Reply::json(&version("1.47", "1.24", "linux"))
            } else {
                Reply::json(&list(30, 0))
            }
        });
        let mut monitor = DockerMonitor::with_pipe(server.pipe());
        monitor.limits_mut().max_rows = 10;
        let view = monitor.read();
        assert_eq!(
            (view.containers.len(), view.total, view.truncated),
            (10, 30, true)
        );
    }

    #[test]
    fn the_view_serializes_for_the_interface() {
        let server = Mock::start(|path: &str| {
            if path == "/version" {
                Reply::json(&version("1.47", "1.24", "linux"))
            } else {
                Reply::json(&list(1, 0))
            }
        });
        let view = DockerMonitor::with_pipe(server.pipe()).read();
        let json = serde_json::to_value(&view).unwrap();
        assert_eq!(json["engine"]["status"], "ready");
        assert_eq!(json["engine"]["osType"], "linux");
        let row = &json["containers"][0];
        assert_eq!(row["state"], "exited");
        assert_eq!(row["fullId"].as_str().unwrap().len(), 64);
        assert_eq!(row["id"].as_str().unwrap().len(), 12);
        assert!(row["cpu"].is_null());
        assert_eq!(json["statsPartial"], false);
        let down = DockerMonitor::with_pipe(&testing::unused_pipe_name()).read();
        assert_eq!(
            serde_json::to_value(&down).unwrap()["engine"]["status"],
            "notFound"
        );
    }
}
