//! The events rules leave behind: what a rule did to a process, and when a
//! rule's power plan or keep-awake request started, stopped or was overridden.
//!
//! An event names the rule (the executable name the settings file already
//! holds), the process number, the time and how it ended. It never holds a
//! path, a command line, a user name or an operating system error text. The
//! newest events stay in memory; while recording is on they are also appended
//! to a local file that keeps seven days and one MiB.

use std::collections::{HashMap, VecDeque};
use std::fs;
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::os::windows::fs::OpenOptionsExt as _;
use std::os::windows::io::AsRawHandle as _;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use windows::Win32::Foundation::HANDLE;
use windows::Win32::Security::Cryptography::{BCRYPT_USE_SYSTEM_PREFERRED_RNG, BCryptGenRandom};
use windows::Win32::Storage::FileSystem::{
    BY_HANDLE_FILE_INFORMATION, FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_REPARSE_POINT,
    FILE_FLAG_OPEN_REPARSE_POINT, GetFileInformationByHandle,
};

use super::{Attempted, OutcomeKind, RuleOutcome};
use crate::power::PowerState;

/// Events kept in memory, newest last.
pub const RING_CAPACITY: usize = 2000;
/// Events of one rule and outcome a single round lists one by one; the rest of
/// the round is one event that counts them.
pub const ROUND_LIMIT: usize = 20;
/// How long an event stays in the file.
pub const RETENTION_MS: i64 = 7 * 24 * 60 * 60 * 1000;
/// The file is rewritten smaller once it passes either limit.
pub const MAX_BYTES: u64 = 1 << 20;
pub const MAX_LINES: usize = 5000;
/// File name under the application's local data folder.
pub const FILE_NAME: &str = "rule-events.jsonl";

/// Rewriting leaves room so the next appends do not rewrite again.
const TARGET_BYTES: u64 = MAX_BYTES / 10 * 8;
const TARGET_LINES: usize = MAX_LINES / 10 * 8;
/// Expired events leave a file that never reaches a size limit as well.
const COMPACT_INTERVAL_MS: i64 = 6 * 60 * 60 * 1000;
/// Only this much of a file's end is read, so an oversized or replaced file
/// cannot take the memory of a read.
const READ_LIMIT: u64 = MAX_BYTES * 2;
/// The format number each line carries.
const FORMAT: u8 = 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum EventKind {
    /// The rule changed the process.
    Applied,
    /// It could not, without administrator rights.
    Denied,
    /// The processor set, or the process's own, is not one this machine can use.
    Unsupported,
    /// A transport or unexpected error.
    Failed,
    /// A running program holds the rule's power plan or keep-awake request.
    PowerApplied,
    /// The program ended and the request was released.
    PowerReleased,
    /// The user chose another plan while the rule held one; GoodGood let go.
    PowerUserChanged,
    PowerFailed,
    /// Another running rule's plan is the one in effect.
    PowerSuperseded,
}

/// Where the work of a rule ran.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Route {
    /// GoodGood itself.
    Local,
    /// The privileged service.
    Service,
    /// GoodGood itself, because the installed service speaks another protocol.
    LocalFallback,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RuleEvent {
    /// Increases with every event of this run. The file does not keep it.
    #[serde(default)]
    pub seq: u64,
    /// Unix ms.
    pub at: i64,
    pub kind: EventKind,
    pub rule_id: String,
    /// The executable name the rule names.
    pub rule_name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pid: Option<u32>,
    /// What the rule tried to change.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attempted: Option<Attempted>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub route: Option<Route>,
    /// This many more processes of the same round ended the same way and are
    /// not listed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub count: Option<u32>,
}

/// A line of the file: the event and the format that wrote it.
#[derive(Serialize, Deserialize)]
struct Line {
    v: u8,
    #[serde(flatten)]
    event: RuleEvent,
}

fn kind_of(kind: OutcomeKind) -> EventKind {
    match kind {
        OutcomeKind::Applied => EventKind::Applied,
        OutcomeKind::Denied => EventKind::Denied,
        OutcomeKind::Unsupported => EventKind::Unsupported,
        OutcomeKind::Failed => EventKind::Failed,
    }
}

/// The events of one round of the engine. `routes` says where each executed
/// process was handled. A rule that acts on many programs at once (right after
/// it is edited, every running instance is checked) lists the first
/// `ROUND_LIMIT` of an outcome and counts the rest in one event.
pub fn events_from_outcomes(
    outcomes: &[RuleOutcome],
    routes: &HashMap<(u32, i64), Route>,
    at: i64,
) -> Vec<RuleEvent> {
    let mut listed: HashMap<(&str, EventKind), usize> = HashMap::new();
    let mut rest: Vec<RuleEvent> = Vec::new();
    let mut events = Vec::new();
    for outcome in outcomes {
        let kind = kind_of(outcome.kind);
        let route = outcome
            .executed
            .then(|| routes.get(&(outcome.pid, outcome.created)).copied())
            .flatten();
        let seen = listed.entry((outcome.rule_id.as_str(), kind)).or_insert(0);
        *seen += 1;
        if *seen <= ROUND_LIMIT {
            events.push(RuleEvent {
                seq: 0,
                at,
                kind,
                rule_id: outcome.rule_id.clone(),
                rule_name: outcome.rule_name.clone(),
                pid: Some(outcome.pid),
                attempted: Some(outcome.attempted),
                route,
                count: None,
            });
        } else if let Some(more) = rest
            .iter_mut()
            .find(|e| e.rule_id == outcome.rule_id && e.kind == kind)
        {
            more.count = Some(more.count.unwrap_or(0).saturating_add(1));
        } else {
            rest.push(RuleEvent {
                seq: 0,
                at,
                kind,
                rule_id: outcome.rule_id.clone(),
                rule_name: outcome.rule_name.clone(),
                pid: None,
                attempted: Some(outcome.attempted),
                route,
                count: Some(1),
            });
        }
    }
    events.extend(rest);
    events
}

fn power_kind(state: PowerState) -> EventKind {
    match state {
        PowerState::Applied | PowerState::KeepAwakeOnly => EventKind::PowerApplied,
        PowerState::Failed => EventKind::PowerFailed,
        PowerState::UserChanged => EventKind::PowerUserChanged,
        PowerState::Superseded => EventKind::PowerSuperseded,
    }
}

/// What changed between two rounds in the state of the rules' power requests:
/// a request that started or changed state, and one that stopped while it was
/// in effect. `name_of` gives the executable name of a rule id, and a rule it
/// does not know leaves no event.
pub fn power_transitions(
    previous: &HashMap<String, PowerState>,
    next: &HashMap<String, PowerState>,
    name_of: impl Fn(&str) -> Option<String>,
    at: i64,
) -> Vec<RuleEvent> {
    let mut ids: Vec<&String> = previous.keys().chain(next.keys()).collect();
    ids.sort();
    ids.dedup();
    ids.into_iter()
        .filter_map(|id| {
            let kind = match (previous.get(id), next.get(id)) {
                (before, Some(&now)) if before != Some(&now) => power_kind(now),
                (Some(PowerState::Applied | PowerState::KeepAwakeOnly), None) => {
                    EventKind::PowerReleased
                }
                _ => return None,
            };
            Some(RuleEvent {
                seq: 0,
                at,
                kind,
                rule_id: id.clone(),
                rule_name: name_of(id)?,
                pid: None,
                attempted: None,
                route: None,
                count: None,
            })
        })
        .collect()
}

/// What the interface reads: the events after the last one it has.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EventsView {
    pub events: Vec<RuleEvent>,
    pub latest_seq: u64,
}

/// The newest events, in memory.
#[derive(Debug, Default)]
pub struct EventRing {
    events: VecDeque<RuleEvent>,
    next_seq: u64,
}

impl EventRing {
    /// Starts the ring with events an earlier run left, oldest first.
    pub fn load(&mut self, events: Vec<RuleEvent>) {
        self.events.clear();
        self.push(events);
    }

    /// Numbers and keeps the events, dropping the oldest ones past the
    /// capacity. Returns them as kept.
    pub fn push(&mut self, events: Vec<RuleEvent>) -> Vec<RuleEvent> {
        let numbered: Vec<RuleEvent> = events
            .into_iter()
            .map(|mut event| {
                self.next_seq += 1;
                event.seq = self.next_seq;
                event
            })
            .collect();
        self.events.extend(numbered.iter().cloned());
        while self.events.len() > RING_CAPACITY {
            self.events.pop_front();
        }
        numbered
    }

    pub fn since(&self, seq: u64) -> EventsView {
        EventsView {
            events: self
                .events
                .iter()
                .filter(|e| e.seq > seq)
                .cloned()
                .collect(),
            latest_seq: self.next_seq,
        }
    }

    /// Forgets every event. Numbers keep increasing so that a reader that
    /// asks for what is new never mistakes new events for old ones.
    pub fn clear(&mut self) {
        self.events.clear();
    }
}

/// The file the events are appended to while recording is on. One thread at a
/// time uses it (callers share it behind a lock of its own that is never held
/// together with another).
#[derive(Debug)]
pub struct EventStore {
    path: PathBuf,
    persist: bool,
    bytes: u64,
    lines: usize,
    last_compact_ms: i64,
    /// A write failed part-way, so the file may end in half a line.
    damaged: bool,
}

/// A file read back: the lines that parsed, and whether anything else was
/// found (damaged lines, a missing final newline).
struct Loaded {
    lines: Vec<(RuleEvent, String)>,
    damaged: bool,
}

fn encode(event: &RuleEvent) -> Option<String> {
    serde_json::to_string(&Line {
        v: FORMAT,
        event: event.clone(),
    })
    .ok()
}

/// Reads the end of the file, skipping what does not parse. Never fails: a
/// missing or unreadable file is an empty one.
fn read_lines(path: &Path) -> Loaded {
    let mut empty = Loaded {
        lines: Vec::new(),
        damaged: false,
    };
    let Ok(mut file) = open_plain_read(path) else {
        return empty;
    };
    let length = file.metadata().map(|m| m.len()).unwrap_or(0);
    let cut = length > READ_LIMIT;
    if cut && file.seek(SeekFrom::Start(length - READ_LIMIT)).is_err() {
        return empty;
    }
    let mut bytes = Vec::new();
    if file.take(READ_LIMIT).read_to_end(&mut bytes).is_err() && bytes.is_empty() {
        return empty;
    }
    let mut body = bytes.as_slice();
    if cut {
        // The first line of the tail is most likely half a line.
        body = body
            .iter()
            .position(|&b| b == b'\n')
            .map_or(&[][..], |i| &body[i + 1..]);
        empty.damaged = true;
    }
    if !body.is_empty() && body.last() != Some(&b'\n') {
        empty.damaged = true;
    }
    for raw in body.split(|&b| b == b'\n') {
        if raw.iter().all(u8::is_ascii_whitespace) {
            continue;
        }
        match serde_json::from_slice::<Line>(raw) {
            Ok(line) if line.v == FORMAT => match encode(&line.event) {
                Some(text) => empty.lines.push((line.event, text)),
                None => empty.damaged = true,
            },
            _ => empty.damaged = true,
        }
    }
    empty
}

/// The lines to keep: nothing older than the retention, and the newest ones
/// that fit the targets.
fn retain_recent(
    mut lines: Vec<(RuleEvent, String)>,
    now_ms: i64,
    max_bytes: u64,
    max_lines: usize,
) -> Vec<(RuleEvent, String)> {
    lines.retain(|(event, _)| event.at >= now_ms.saturating_sub(RETENTION_MS));
    if lines.len() > max_lines {
        lines.drain(..lines.len() - max_lines);
    }
    let mut bytes: u64 = lines.iter().map(|(_, text)| text.len() as u64 + 1).sum();
    let mut drop = 0;
    while bytes > max_bytes && drop < lines.len() {
        bytes -= lines[drop].1.len() as u64 + 1;
        drop += 1;
    }
    lines.drain(..drop);
    lines
}

fn linked_file_error() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        "event file is a link or reparse point",
    )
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

/// Opens a file without following a link at its final component and refuses
/// anything that is not a single plain file: a directory, a reparse point or
/// one of several hard links.
fn ensure_plain_file(file: &fs::File) -> io::Result<()> {
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    unsafe { GetFileInformationByHandle(HANDLE(file.as_raw_handle()), &mut info) }
        .map_err(windows_error)?;
    if info.dwFileAttributes & (FILE_ATTRIBUTE_REPARSE_POINT.0 | FILE_ATTRIBUTE_DIRECTORY.0) != 0
        || info.nNumberOfLinks != 1
    {
        return Err(linked_file_error());
    }
    Ok(())
}

fn open_plain_read(path: &Path) -> io::Result<fs::File> {
    let file = fs::OpenOptions::new()
        .read(true)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0)
        .open(path)?;
    ensure_plain_file(&file)?;
    Ok(file)
}

fn open_plain_append(path: &Path) -> io::Result<fs::File> {
    let file = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0)
        .open(path)?;
    ensure_plain_file(&file)?;
    Ok(file)
}

fn verify_replace_target(path: &Path) -> io::Result<()> {
    match fs::OpenOptions::new()
        .read(true)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0)
        .open(path)
    {
        Ok(file) => ensure_plain_file(&file),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
}

fn temporary_path(path: &Path) -> io::Result<PathBuf> {
    let mut random = [0u8; 16];
    let status = unsafe { BCryptGenRandom(None, &mut random, BCRYPT_USE_SYSTEM_PREFERRED_RNG) };
    if status.is_err() {
        return Err(io::Error::other("random event file name unavailable"));
    }
    let token: String = random.iter().map(|byte| format!("{byte:02x}")).collect();
    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| FILE_NAME.into());
    Ok(parent.join(format!(".{name}.{}.{token}.tmp", std::process::id())))
}

fn create_temporary(path: &Path) -> io::Result<(PathBuf, fs::File)> {
    for _ in 0..8 {
        let temporary = temporary_path(path)?;
        match fs::OpenOptions::new()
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
        "temporary event file name is in use",
    ))
}

/// Replaces the file with these lines: written to a new temporary file beside
/// it, flushed to disk and renamed over it, so a crash leaves the old file or
/// the new one. A linked target is refused rather than followed.
fn write_atomic(path: &Path, lines: &[(RuleEvent, String)]) -> io::Result<()> {
    let mut body = String::with_capacity(lines.iter().map(|(_, t)| t.len() + 1).sum());
    for (_, text) in lines {
        body.push_str(text);
        body.push('\n');
    }
    let (temporary, mut file) = create_temporary(path)?;
    let written = (|| {
        ensure_plain_file(&file)?;
        file.write_all(body.as_bytes())?;
        file.sync_all()
    })();
    drop(file);
    let result = written.and_then(|()| {
        verify_replace_target(path)?;
        fs::rename(&temporary, path)
    });
    if result.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    result
}

impl EventStore {
    /// Opens the file at `path` (it need not exist) and returns the store and
    /// the events it holds, oldest first and at most `RING_CAPACITY`. Expired
    /// events leave the file now, whether recording is on or not, and a file
    /// with damaged lines is rewritten without them.
    pub fn open(path: PathBuf, persist: bool, now_ms: i64) -> (Self, Vec<RuleEvent>) {
        let read = read_lines(&path);
        let had = read.lines.len();
        let damaged = read.damaged;
        let kept = retain_recent(read.lines, now_ms, MAX_BYTES, MAX_LINES);
        let mut store = Self {
            path,
            persist,
            bytes: 0,
            lines: kept.len(),
            last_compact_ms: now_ms,
            damaged: false,
        };
        if (damaged || kept.len() != had)
            && store.path.exists()
            && let Err(error) = write_atomic(&store.path, &kept)
        {
            crate::diagnostics::file_failure("rule events repair", &store.path, &error);
            store.damaged = true;
        }
        store.bytes = kept.iter().map(|(_, t)| t.len() as u64 + 1).sum();
        let skip = kept.len().saturating_sub(RING_CAPACITY);
        let events = kept.into_iter().skip(skip).map(|(e, _)| e).collect();
        (store, events)
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn persisting(&self) -> bool {
        self.persist
    }

    /// Turns writing on or off. What is already in the file stays until it
    /// expires or the user clears it.
    pub fn set_persist(&mut self, persist: bool) {
        self.persist = persist;
    }

    /// Appends the events (a no-op while recording is off). One write, no
    /// flush: events are not worth a sync per round.
    pub fn append(&mut self, events: &[RuleEvent], now_ms: i64) -> io::Result<()> {
        if !self.persist || events.is_empty() {
            return Ok(());
        }
        if self.damaged {
            // Do not glue a new line onto half of an old one.
            self.compact(now_ms)?;
        }
        let mut body = String::new();
        let mut count = 0;
        for event in events {
            if let Some(text) = encode(event) {
                body.push_str(&text);
                body.push('\n');
                count += 1;
            }
        }
        if let Some(parent) = self.path.parent() {
            fs::create_dir_all(parent)?;
        }
        let written =
            open_plain_append(&self.path).and_then(|mut file| file.write_all(body.as_bytes()));
        if let Err(error) = written {
            self.damaged = true;
            return Err(error);
        }
        self.bytes += body.len() as u64;
        self.lines += count;
        if self.bytes > MAX_BYTES
            || self.lines > MAX_LINES
            || now_ms.saturating_sub(self.last_compact_ms) >= COMPACT_INTERVAL_MS
        {
            self.compact(now_ms)?;
        }
        Ok(())
    }

    /// Rewrites the file with the events that are not expired and fit.
    fn compact(&mut self, now_ms: i64) -> io::Result<()> {
        let read = read_lines(&self.path);
        let kept = retain_recent(read.lines, now_ms, TARGET_BYTES, TARGET_LINES);
        write_atomic(&self.path, &kept)?;
        self.bytes = kept.iter().map(|(_, t)| t.len() as u64 + 1).sum();
        self.lines = kept.len();
        self.last_compact_ms = now_ms;
        self.damaged = false;
        Ok(())
    }

    /// Deletes the file.
    pub fn clear(&mut self) -> io::Result<()> {
        self.bytes = 0;
        self.lines = 0;
        self.damaged = false;
        match fs::remove_file(&self.path) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
            _ => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::{
        EventKind, EventRing, EventStore, FILE_NAME, MAX_BYTES, MAX_LINES, RETENTION_MS,
        RING_CAPACITY, ROUND_LIMIT, Route, RuleEvent, events_from_outcomes, power_transitions,
    };
    use crate::power::PowerState;
    use crate::rules::{Attempted, OutcomeKind, RuleOutcome};

    const NOW: i64 = 1_800_000_000_000;

    struct Dir(PathBuf);
    impl Dir {
        fn new() -> Self {
            static NEXT: AtomicUsize = AtomicUsize::new(0);
            let dir = std::env::temp_dir().join(format!(
                "goodgood-rule-events-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }
        fn file(&self) -> PathBuf {
            self.0.join(FILE_NAME)
        }
    }
    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn event(at: i64, rule: &str, kind: EventKind) -> RuleEvent {
        RuleEvent {
            seq: 0,
            at,
            kind,
            rule_id: format!("id-{rule}"),
            rule_name: rule.into(),
            pid: Some(7),
            attempted: Some(Attempted {
                priority: true,
                ..Default::default()
            }),
            route: Some(Route::Local),
            count: None,
        }
    }

    fn outcome(rule: &str, pid: u32, kind: OutcomeKind) -> RuleOutcome {
        RuleOutcome {
            rule_id: format!("id-{rule}"),
            rule_name: rule.into(),
            pid,
            created: 1,
            kind,
            attempted: Attempted::default(),
            executed: true,
        }
    }

    #[test]
    fn a_round_lists_twenty_per_rule_and_outcome_and_counts_the_rest() {
        let mut outcomes: Vec<RuleOutcome> = (0..ROUND_LIMIT as u32 + 5)
            .map(|pid| outcome("a.exe", pid, OutcomeKind::Applied))
            .collect();
        outcomes.extend((0..3).map(|pid| outcome("a.exe", 100 + pid, OutcomeKind::Denied)));
        outcomes.extend(
            (0..ROUND_LIMIT as u32 + 1).map(|pid| outcome("b.exe", pid, OutcomeKind::Applied)),
        );
        let routes = HashMap::from([((0, 1), Route::Service)]);
        let events = events_from_outcomes(&outcomes, &routes, NOW);
        let count = |rule: &str, kind: EventKind| {
            events
                .iter()
                .filter(|e| e.rule_name == rule && e.kind == kind)
                .collect::<Vec<_>>()
        };
        // Twenty listed plus one that counts the five more.
        let applied = count("a.exe", EventKind::Applied);
        assert_eq!(applied.len(), ROUND_LIMIT + 1);
        let more: Vec<_> = applied.iter().filter(|e| e.count.is_some()).collect();
        assert_eq!(more.len(), 1);
        assert_eq!((more[0].count, more[0].pid), (Some(5), None));
        // Another outcome of the same rule, and the same outcome of another
        // rule, are not mixed into it.
        assert_eq!(count("a.exe", EventKind::Denied).len(), 3);
        assert_eq!(count("b.exe", EventKind::Applied).len(), ROUND_LIMIT + 1);
        assert!(events.iter().all(|e| e.at == NOW));
        // The route comes from the process that was handled.
        assert_eq!(applied[0].route, Some(Route::Service));
        assert_eq!(applied[1].route, None);
    }

    #[test]
    fn an_unsupported_note_has_no_route() {
        let mut note = outcome("a.exe", 1, OutcomeKind::Unsupported);
        note.executed = false;
        let routes = HashMap::from([((1, 1), Route::Local)]);
        let events = events_from_outcomes(&[note], &routes, NOW);
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].route, None);
    }

    #[test]
    fn the_ring_numbers_events_keeps_the_newest_and_reads_what_is_new() {
        let mut ring = EventRing::default();
        let first = ring.push(vec![event(1, "a.exe", EventKind::Applied)]);
        assert_eq!(first[0].seq, 1);
        let total = RING_CAPACITY + 10;
        ring.push(
            (0..total)
                .map(|i| event(i as i64, "a.exe", EventKind::Applied))
                .collect(),
        );
        let all = ring.since(0);
        assert_eq!(all.events.len(), RING_CAPACITY);
        assert_eq!(all.latest_seq, 1 + total as u64);
        assert_eq!(all.events.last().unwrap().seq, all.latest_seq);
        let new = ring.since(all.latest_seq - 3);
        assert_eq!(new.events.len(), 3);
        assert!(ring.since(all.latest_seq).events.is_empty());
        ring.clear();
        assert!(ring.since(0).events.is_empty());
        // Numbers go on after a clear.
        assert_eq!(
            ring.push(vec![event(1, "a.exe", EventKind::Applied)])[0].seq,
            all.latest_seq + 1
        );
    }

    #[test]
    fn power_requests_leave_an_event_when_they_start_change_or_stop() {
        let name = |id: &str| Some(format!("{id}.exe"));
        let none = HashMap::new();
        let applied = HashMap::from([("p".to_string(), PowerState::Applied)]);
        let started = power_transitions(&none, &applied, name, NOW);
        assert_eq!(started.len(), 1);
        assert_eq!(started[0].kind, EventKind::PowerApplied);
        assert_eq!(started[0].rule_name, "p.exe");
        // No change, no event.
        assert!(power_transitions(&applied, &applied, name, NOW).is_empty());
        let changed = HashMap::from([("p".to_string(), PowerState::UserChanged)]);
        let events = power_transitions(&applied, &changed, name, NOW);
        assert_eq!(events[0].kind, EventKind::PowerUserChanged);
        let released = power_transitions(&applied, &none, name, NOW);
        assert_eq!(released[0].kind, EventKind::PowerReleased);
        // Nothing was in effect when a user-changed or failed request ends.
        assert!(power_transitions(&changed, &none, name, NOW).is_empty());
        let failed = HashMap::from([("p".to_string(), PowerState::Failed)]);
        assert_eq!(
            power_transitions(&none, &failed, name, NOW)[0].kind,
            EventKind::PowerFailed
        );
        let superseded = HashMap::from([("p".to_string(), PowerState::Superseded)]);
        assert_eq!(
            power_transitions(&failed, &superseded, name, NOW)[0].kind,
            EventKind::PowerSuperseded
        );
        // A rule the caller no longer knows leaves nothing to show.
        assert!(power_transitions(&none, &applied, |_| None, NOW).is_empty());
    }

    #[test]
    fn events_round_trip_through_the_file_and_carry_no_paths() {
        let dir = Dir::new();
        let (mut store, loaded) = EventStore::open(dir.file(), true, NOW);
        assert!(loaded.is_empty());
        let events = vec![
            event(NOW - 2000, "a.exe", EventKind::Applied),
            event(NOW - 1000, "b.exe", EventKind::Denied),
        ];
        store.append(&events, NOW).unwrap();
        let text = fs::read_to_string(dir.file()).unwrap();
        assert_eq!(text.lines().count(), 2);
        assert!(text.lines().all(|l| l.starts_with("{\"v\":1,")));
        // Only these fields are written; nothing a path or an error text could use.
        let value: serde_json::Value = serde_json::from_str(text.lines().next().unwrap()).unwrap();
        let mut keys: Vec<_> = value.as_object().unwrap().keys().cloned().collect();
        keys.sort();
        assert_eq!(
            keys,
            [
                "at",
                "attempted",
                "kind",
                "pid",
                "route",
                "ruleId",
                "ruleName",
                "seq",
                "v"
            ]
        );
        let (_, again) = EventStore::open(dir.file(), true, NOW);
        assert_eq!(again, events);
    }

    #[test]
    fn nothing_is_written_while_recording_is_off() {
        let dir = Dir::new();
        let (mut store, _) = EventStore::open(dir.file(), false, NOW);
        store
            .append(&[event(NOW, "a.exe", EventKind::Applied)], NOW)
            .unwrap();
        assert!(!dir.file().exists());
        assert!(!store.persisting());
        store.set_persist(true);
        store
            .append(&[event(NOW, "a.exe", EventKind::Applied)], NOW)
            .unwrap();
        assert!(dir.file().exists());
        store.set_persist(false);
        store
            .append(&[event(NOW, "b.exe", EventKind::Applied)], NOW)
            .unwrap();
        assert_eq!(fs::read_to_string(dir.file()).unwrap().lines().count(), 1);
    }

    #[test]
    fn expired_events_leave_the_file_when_it_opens_even_without_recording() {
        let dir = Dir::new();
        let (mut store, _) = EventStore::open(dir.file(), true, NOW);
        store
            .append(
                &[
                    event(NOW - RETENTION_MS - 1, "old.exe", EventKind::Applied),
                    event(NOW - RETENTION_MS + 60_000, "edge.exe", EventKind::Applied),
                    event(NOW, "new.exe", EventKind::Applied),
                ],
                NOW,
            )
            .unwrap();
        let (_, loaded) = EventStore::open(dir.file(), false, NOW);
        let names: Vec<_> = loaded.iter().map(|e| e.rule_name.as_str()).collect();
        assert_eq!(names, ["edge.exe", "new.exe"]);
        assert_eq!(fs::read_to_string(dir.file()).unwrap().lines().count(), 2);
    }

    #[test]
    fn a_damaged_file_loses_only_its_damaged_lines_and_is_repaired() {
        let dir = Dir::new();
        let good = |rule: &str| super::encode(&event(NOW, rule, EventKind::Applied)).unwrap();
        let mut bytes = Vec::new();
        bytes.extend_from_slice(good("one.exe").as_bytes());
        bytes.extend_from_slice(b"\nnot json at all\n\xff\xfe\x00 binary \n");
        bytes.extend_from_slice(
            b"{\"v\":1,\"at\":5,\"kind\":\"somethingNew\",\"ruleId\":\"x\",\"ruleName\":\"x\"}\n",
        );
        bytes.extend_from_slice(
            b"{\"v\":2,\"at\":5,\"kind\":\"applied\",\"ruleId\":\"x\",\"ruleName\":\"x\"}\n",
        );
        bytes.extend_from_slice(good("two.exe").as_bytes());
        // Cut off in the middle of a line, with no newline.
        bytes.extend_from_slice(b"\n{\"v\":1,\"at\":1,\"kind\":\"app");
        fs::write(dir.file(), &bytes).unwrap();
        let (mut store, loaded) = EventStore::open(dir.file(), true, NOW);
        let names: Vec<_> = loaded.iter().map(|e| e.rule_name.as_str()).collect();
        assert_eq!(names, ["one.exe", "two.exe"]);
        // Repaired: the file is whole lines only, and an append starts a line.
        let repaired = fs::read(dir.file()).unwrap();
        assert!(repaired.ends_with(b"\n"));
        assert_eq!(
            repaired
                .split(|&b| b == b'\n')
                .filter(|l| !l.is_empty())
                .count(),
            2
        );
        store
            .append(&[event(NOW, "three.exe", EventKind::Failed)], NOW)
            .unwrap();
        let (_, again) = EventStore::open(dir.file(), true, NOW);
        assert_eq!(again.len(), 3);
    }

    #[test]
    fn an_append_after_a_failed_write_does_not_glue_onto_half_a_line() {
        let dir = Dir::new();
        let (mut store, _) = EventStore::open(dir.file(), true, NOW);
        store
            .append(&[event(NOW, "a.exe", EventKind::Applied)], NOW)
            .unwrap();
        // A write that died part-way.
        let mut file = fs::OpenOptions::new()
            .append(true)
            .open(dir.file())
            .unwrap();
        std::io::Write::write_all(&mut file, b"{\"v\":1,\"at\":").unwrap();
        drop(file);
        store.damaged = true;
        store
            .append(&[event(NOW, "b.exe", EventKind::Applied)], NOW)
            .unwrap();
        let (_, loaded) = EventStore::open(dir.file(), true, NOW);
        let names: Vec<_> = loaded.iter().map(|e| e.rule_name.as_str()).collect();
        assert_eq!(names, ["a.exe", "b.exe"]);
    }

    #[test]
    fn the_file_is_rotated_when_it_passes_the_line_limit() {
        let dir = Dir::new();
        let (mut store, _) = EventStore::open(dir.file(), true, NOW);
        let batch: Vec<_> = (0..MAX_LINES + 1)
            .map(|i| event(NOW - 10_000 + i as i64, "a.exe", EventKind::Applied))
            .collect();
        store.append(&batch, NOW).unwrap();
        let text = fs::read_to_string(dir.file()).unwrap();
        let lines = text.lines().count();
        assert!(lines <= MAX_LINES / 10 * 8, "{lines}");
        // The newest events are the ones kept.
        let last: super::Line = serde_json::from_str(text.lines().last().unwrap()).unwrap();
        assert_eq!(last.event.at, NOW - 10_000 + MAX_LINES as i64);
        let first: super::Line = serde_json::from_str(text.lines().next().unwrap()).unwrap();
        assert_eq!(
            first.event.at,
            NOW - 10_000 + (MAX_LINES + 1 - lines) as i64
        );
    }

    #[test]
    fn the_file_is_rotated_when_it_passes_the_size_limit() {
        let dir = Dir::new();
        let (mut store, _) = EventStore::open(dir.file(), true, NOW);
        let long = "x".repeat(900);
        let mut at = NOW - 100_000;
        // About 1.1 MiB in batches, under the line limit.
        let mut written = 0u64;
        while written <= MAX_BYTES {
            let mut e = event(at, &long, EventKind::Applied);
            e.rule_id = long.clone();
            at += 1;
            written += super::encode(&e).unwrap().len() as u64 + 1;
            store.append(&[e], NOW).unwrap();
        }
        let size = fs::metadata(dir.file()).unwrap().len();
        assert!(size <= MAX_BYTES / 10 * 8 + 4096, "{size}");
        assert!(size > 0);
        let (_, loaded) = EventStore::open(dir.file(), true, NOW);
        // The newest event survived.
        assert_eq!(loaded.last().unwrap().at, at - 1);
    }

    #[test]
    fn an_old_event_leaves_a_file_that_never_reaches_a_limit() {
        let dir = Dir::new();
        let (mut store, _) = EventStore::open(dir.file(), true, NOW);
        store
            .append(&[event(NOW, "a.exe", EventKind::Applied)], NOW)
            .unwrap();
        let later = NOW + RETENTION_MS + 1;
        store
            .append(&[event(later, "b.exe", EventKind::Applied)], later)
            .unwrap();
        let (_, loaded) = EventStore::open(dir.file(), true, later);
        let names: Vec<_> = loaded.iter().map(|e| e.rule_name.as_str()).collect();
        assert_eq!(names, ["b.exe"]);
    }

    #[test]
    fn only_the_end_of_an_oversized_file_is_read() {
        let dir = Dir::new();
        let good = super::encode(&event(NOW, "tail.exe", EventKind::Applied)).unwrap();
        let mut bytes = vec![b'z'; (super::READ_LIMIT * 2) as usize];
        bytes.push(b'\n');
        bytes.extend_from_slice(good.as_bytes());
        bytes.push(b'\n');
        fs::write(dir.file(), &bytes).unwrap();
        let (_, loaded) = EventStore::open(dir.file(), true, NOW);
        assert_eq!(loaded.len(), 1);
        assert_eq!(loaded[0].rule_name, "tail.exe");
        assert!(fs::metadata(dir.file()).unwrap().len() < MAX_BYTES);
    }

    #[test]
    fn clearing_deletes_the_file_and_is_fine_when_there_is_none() {
        let dir = Dir::new();
        let (mut store, _) = EventStore::open(dir.file(), true, NOW);
        store.clear().unwrap();
        store
            .append(&[event(NOW, "a.exe", EventKind::Applied)], NOW)
            .unwrap();
        assert!(dir.file().exists());
        store.clear().unwrap();
        assert!(!dir.file().exists());
        store
            .append(&[event(NOW, "b.exe", EventKind::Applied)], NOW)
            .unwrap();
        let (_, loaded) = EventStore::open(dir.file(), true, NOW);
        assert_eq!(loaded.len(), 1);
    }

    #[test]
    fn the_ring_starts_with_the_events_of_an_earlier_run() {
        let mut ring = EventRing::default();
        ring.load(vec![
            event(1, "a.exe", EventKind::Applied),
            event(2, "b.exe", EventKind::Applied),
        ]);
        let view = ring.since(0);
        assert_eq!(
            view.events.iter().map(|e| e.seq).collect::<Vec<_>>(),
            [1, 2]
        );
        assert_eq!(view.latest_seq, 2);
    }

    /// Makes `path` a file reparse point: a symbolic link when the account may
    /// create one, otherwise a third-party reparse tag on an empty file.
    fn reparse_file(path: &Path, target: &Path) -> std::io::Result<()> {
        use std::os::windows::fs::OpenOptionsExt as _;
        use std::os::windows::io::AsRawHandle as _;
        use windows::Win32::Foundation::HANDLE;
        use windows::Win32::System::IO::DeviceIoControl;

        if std::os::windows::fs::symlink_file(target, path).is_ok() {
            return Ok(());
        }
        fs::write(path, b"")?;
        let file = fs::OpenOptions::new()
            .access_mode(0x4000_0000)
            .custom_flags(0x0020_0000)
            .open(path)?;
        let mut data = 0x0000_1234u32.to_le_bytes().to_vec();
        data.extend_from_slice(&4u16.to_le_bytes());
        data.extend_from_slice(&0u16.to_le_bytes());
        data.extend_from_slice(&[0x41; 16]);
        data.extend_from_slice(b"test");
        let mut returned = 0;
        let result = unsafe {
            DeviceIoControl(
                HANDLE(file.as_raw_handle()),
                0x0009_00a4,
                Some(data.as_ptr().cast()),
                data.len() as u32,
                None,
                0,
                Some(&mut returned),
                None,
            )
        };
        drop(file);
        if let Err(error) = result {
            fs::remove_file(path)?;
            let code = (error.code().0 as u32) & 0xffff;
            return Err(std::io::Error::from_raw_os_error(code as i32));
        }
        Ok(())
    }

    #[test]
    fn a_linked_event_file_is_neither_read_nor_written() {
        let dir = Dir::new();
        let path = dir.file();
        let victim = dir.0.join("victim");
        let line = super::encode(&event(NOW, "victim.exe", EventKind::Applied)).unwrap();
        let text = format!("{line}\n");
        fs::write(&victim, &text).unwrap();
        fs::hard_link(&victim, &path).unwrap();
        let (mut store, loaded) = EventStore::open(path.clone(), true, NOW);
        assert!(loaded.is_empty());
        let error = store
            .append(&[event(NOW, "new.exe", EventKind::Applied)], NOW)
            .unwrap_err();
        assert_eq!(error.kind(), std::io::ErrorKind::InvalidData);
        assert_eq!(fs::read_to_string(&victim).unwrap(), text);
        assert_eq!(fs::read_to_string(&path).unwrap(), text);
    }

    #[test]
    fn replacing_a_linked_event_file_is_rejected() {
        let dir = Dir::new();
        let path = dir.file();
        let victim = dir.0.join("victim");
        fs::write(&victim, b"victim").unwrap();
        fs::hard_link(&victim, &path).unwrap();
        let line = super::encode(&event(NOW, "a.exe", EventKind::Applied)).unwrap();
        let result = super::write_atomic(&path, &[(event(NOW, "a.exe", EventKind::Applied), line)]);
        assert_eq!(result.unwrap_err().kind(), std::io::ErrorKind::InvalidData);
        assert_eq!(fs::read(&victim).unwrap(), b"victim");
        assert_eq!(fs::read(&path).unwrap(), b"victim");
        let mut names: Vec<_> = fs::read_dir(&dir.0)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        assert_eq!(
            names,
            ["rule-events.jsonl".to_string(), "victim".to_string()]
        );
    }

    #[test]
    fn atomic_rewrite_ignores_a_planted_fixed_temporary_link() {
        let dir = Dir::new();
        let path = dir.file();
        let victim = dir.0.join("victim");
        fs::write(&victim, b"victim").unwrap();
        // The fixed name the earlier implementation wrote through.
        let legacy = path.with_extension("json.tmp");
        fs::hard_link(&victim, &legacy).unwrap();
        let line = super::encode(&event(NOW, "a.exe", EventKind::Applied)).unwrap();
        super::write_atomic(&path, &[(event(NOW, "a.exe", EventKind::Applied), line)]).unwrap();
        assert_eq!(fs::read(&victim).unwrap(), b"victim");
        assert_eq!(fs::read(&legacy).unwrap(), b"victim");
        assert!(fs::read_to_string(&path).unwrap().contains("a.exe"));
    }

    #[test]
    fn a_reparse_point_event_file_is_neither_read_nor_written() {
        let dir = Dir::new();
        let path = dir.file();
        let target = dir.0.join("target");
        let line = super::encode(&event(NOW, "target.exe", EventKind::Applied)).unwrap();
        fs::write(&target, format!("{line}\n")).unwrap();
        reparse_file(&path, &target).unwrap();
        let (mut store, loaded) = EventStore::open(path.clone(), true, NOW);
        assert!(loaded.is_empty());
        assert!(
            store
                .append(&[event(NOW, "new.exe", EventKind::Applied)], NOW)
                .is_err()
        );
        assert_eq!(fs::read_to_string(&target).unwrap(), format!("{line}\n"));
    }
}
