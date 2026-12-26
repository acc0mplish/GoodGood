//! Summaries of the Windows event logs that belong to one audit item.

use std::sync::atomic::AtomicBool;

use crate::audit::{Report, Status, catalog, report};
use crate::event_log::csv;
use crate::event_log::filter;
use crate::event_log::list;
use crate::event_log::reader::{self, MOST};
use crate::event_log::related;
use crate::event_log::{Event, Failure, Filter, Source};

/// Days of events a saved summary covers.
pub const DAYS: i64 = 30;
const CANCELLED: u32 = windows::Win32::Foundation::ERROR_CANCELLED.0;

/// A summary of the logs that belong to one item, as CSV.
pub struct Table {
    pub(super) item: &'static str,
    pub(super) contents: Result<String, Failure>,
    pub(super) events: usize,
    pub(super) more: bool,
}

impl Table {
    /// Reads what `related::audit(item)` asks for since `from`. None for an item that has no logs.
    pub fn read(item: &str, from: i64, to: i64, cancel: &AtomicBool) -> Option<Table> {
        let item = catalog::find(item)?.id;
        let related = related::audit(item)?;
        Some(read_with(item, &related, from, to, |source, query| {
            let mut events = Vec::new();
            let outcome = reader::read(source, query, MOST, cancel, |batch| {
                events.extend(batch.into_iter().filter(|event| related.admits(event)));
            })?;
            Ok((outcome, events))
        }))
    }
}

/// Reads the logs of every applicable item in `report` over the last `DAYS` days.
pub fn all(report: &Report, to: i64, cancel: &AtomicBool) -> Vec<Table> {
    let from = to - DAYS * 24 * 60 * 60 * 1000;
    report
        .findings
        .iter()
        .filter(|finding| finding.status != Status::NotApplicable)
        .filter_map(|finding| Table::read(finding.id, from, to, cancel))
        .collect()
}

pub(super) fn read_with(
    item: &'static str,
    related: &related::Related,
    from: i64,
    to: i64,
    mut read: impl FnMut(&Source, &str) -> Result<(reader::Outcome, Vec<Event>), Failure>,
) -> Table {
    let mut events = Vec::new();
    let mut more = false;
    for channel in &related.channels {
        let filter = Filter {
            ids: related
                .ids
                .iter()
                .filter_map(|&(a, b)| Some((u16::try_from(a).ok()?, u16::try_from(b).ok()?)))
                .collect(),
            providers: related
                .providers
                .iter()
                .map(|name| (*name).to_owned())
                .collect(),
            from: Some(from),
            to: Some(to),
            ..Filter::default()
        };
        let query = match filter::xpath(&filter) {
            Ok(query) => query,
            Err(_) => return failed(item, Failure::Query),
        };
        let source = Source::Channel((*channel).to_owned());
        let (outcome, found) = match read(&source, &query) {
            Ok(found) => found,
            Err(failure) => return failed(item, failure),
        };
        if let Some(code) = outcome.stopped {
            return failed(item, Failure::Other(code));
        }
        if outcome.cancelled {
            return failed(item, Failure::Other(CANCELLED));
        }
        events.extend(found);
        more |= outcome.more;
    }
    let count = events.len();
    let shown: Vec<usize> = (0..count).collect();
    let groups = list::groups(&events, &shown, from, to);
    let time = |at: i64| report::utc(at);
    let contents = csv::groups(&events, &groups, &crate::i18n::text, &time);
    Table {
        item,
        contents: Ok(contents),
        events: count,
        more,
    }
}

fn failed(item: &'static str, failure: Failure) -> Table {
    Table {
        item,
        contents: Err(failure),
        events: 0,
        more: false,
    }
}
