//! Summaries of the Windows event logs that belong to one audit item.

use std::sync::atomic::AtomicBool;

use crate::audit::catalog;
use crate::audit::report;
use crate::event_log::csv;
use crate::event_log::filter;
use crate::event_log::list;
use crate::event_log::reader::{self, MOST};
use crate::event_log::related;
use crate::event_log::{Failure, Filter, Source};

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
                Err(_) => return Some(failed(item, Failure::Query)),
            };
            let source = Source::Channel((*channel).to_owned());
            let outcome = match reader::read(&source, &query, MOST, cancel, |batch| {
                events.extend(batch.into_iter().filter(|event| related.admits(event)));
            }) {
                Ok(outcome) => outcome,
                Err(failure) => return Some(failed(item, failure)),
            };
            more |= outcome.more;
        }
        let count = events.len();
        let shown: Vec<usize> = (0..count).collect();
        let groups = list::groups(&events, &shown, from, to);
        let time = |at: i64| report::utc(at);
        let contents = csv::groups(&events, &groups, &crate::i18n::text, &time);
        Some(Table {
            item,
            contents: Ok(contents),
            events: count,
            more,
        })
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
