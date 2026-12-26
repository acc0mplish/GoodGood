//! Windows event logs, read only.
//!
//! An event is identified by its channel, provider and ID together: different
//! providers reuse the same ID for unrelated events.

pub mod codes;
pub mod filter;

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
