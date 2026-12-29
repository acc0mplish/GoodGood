//! Windows event logs, read only.
//!
//! An event is identified by its channel, provider and ID together: different
//! providers reuse the same ID for unrelated events.

pub mod channels;
pub mod codes;
pub mod csv;
pub mod detail;
pub mod filter;
pub mod known;
pub mod list;
pub mod live;
pub mod messages;
pub mod reader;
pub mod related;
pub mod xml;

use std::path::PathBuf;
use std::sync::Arc;

/// The severity Windows records in an event's `Level`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Level {
    Critical,
    Error,
    Warning,
    /// `Level` 4, and 0 ("always logged"), which Event Viewer shows the same.
    Information,
    Verbose,
}

/// The outcome of an audit in the Security log, held in the event's keywords.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Audit {
    Success,
    Failure,
}

/// What a list of events is narrowed to. An empty part does not narrow it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Filter {
    pub levels: Vec<Level>,
    pub audits: Vec<Audit>,
    /// Inclusive ranges; a single ID is a range of one.
    pub ids: Vec<(u16, u16)>,
    pub without_ids: Vec<u16>,
    pub providers: Vec<String>,
    pub without_providers: Vec<String>,
    /// Unix milliseconds, inclusive.
    pub from: Option<i64>,
    pub to: Option<i64>,
}

/// Where events are read from.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Source {
    /// A log of this computer.
    Channel(String),
    /// A saved `.evtx` file, possibly of another computer.
    File(PathBuf),
}

/// Why a log could not be read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Failure {
    /// Administrator rights are needed.
    Denied,
    /// There is no such log or file.
    Missing,
    /// Windows does not accept the query.
    Query,
    Other(u32),
}

/// One event as the list keeps it; its message is made only when shown.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Event {
    /// The number of the event within its log.
    pub record: u64,
    /// Unix milliseconds.
    pub time: i64,
    pub id: u16,
    pub level: Level,
    pub audit: Option<Audit>,
    pub channel: Arc<str>,
    pub provider: Arc<str>,
    /// The event's values, one per line, cut short when long.
    pub data: Box<str>,
    /// The saved file this event was read from; `None` for this computer's
    /// live logs. A list may merge several files, so each event keeps its own.
    pub file: Option<Arc<PathBuf>>,
}
