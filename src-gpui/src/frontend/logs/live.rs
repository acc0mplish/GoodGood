//! Live subscriptions: when they may run, their threads, and batch merging.
use super::model;
use goodgood_core::event_log::live as event_live;
use goodgood_core::event_log::{Event, Failure};
use std::collections::HashSet;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

/// Batches are applied to the screen at most this often.
pub(super) const THROTTLE: Duration = Duration::from_millis(500);

/// Why live updates cannot be turned on now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::frontend) enum Blocked {
    File,
    Custom,
    Zoom,
    Older,
}

pub(in crate::frontend) fn blocked(
    file: bool,
    custom: bool,
    zoom: bool,
    older: bool,
) -> Option<Blocked> {
    if file {
        Some(Blocked::File)
    } else if custom {
        Some(Blocked::Custom)
    } else if zoom {
        Some(Blocked::Zoom)
    } else if older {
        Some(Blocked::Older)
    } else {
        None
    }
}

/// Why live updates are unavailable for the page's chosen file and view.
pub(in crate::frontend) fn reason(
    file: Option<&Path>,
    period: model::Period,
    zoom: Option<(i64, i64)>,
    older: bool,
) -> Option<Blocked> {
    blocked(
        file.is_some(),
        matches!(period, model::Period::Custom(..)),
        zoom.is_some(),
        older,
    )
}

/// Whether a batch tagged with `message` belongs to the open session.
pub(super) fn accepted(current: u64, on: bool, message: u64) -> bool {
    on && current == message
}

#[derive(Default)]
pub(in crate::frontend) struct LiveState {
    pub on: bool,
    pub session: u64,
    pub new_events: usize,
    pub at_top: bool,
    pub failure: Option<(String, Failure)>,
    cancel: Option<Arc<AtomicBool>>,
    top: Option<(Arc<str>, u64)>,
    anchor: Option<(Arc<str>, u64)>,
}

impl LiveState {
    pub(super) fn start(&mut self, cancel: Arc<AtomicBool>) -> u64 {
        self.stop();
        self.on = true;
        self.new_events = 0;
        self.failure = None;
        self.at_top = true;
        self.cancel = Some(cancel);
        self.session
    }

    pub(in crate::frontend) fn stop(&mut self) {
        if let Some(cancel) = self.cancel.take() {
            cancel.store(true, Ordering::Relaxed);
        }
        self.on = false;
        self.session = self.session.wrapping_add(1);
        self.new_events = 0;
        self.top = None;
        self.anchor = None;
    }

    pub(super) fn see_top(&mut self, key: Option<(Arc<str>, u64)>) {
        self.top = key;
    }

    pub(super) fn keep_position(&mut self) {
        if self.top.is_some() {
            self.anchor = self.top.clone();
        }
    }

    pub(super) fn take_anchor(&mut self) -> Option<(Arc<str>, u64)> {
        self.anchor.take()
    }
}

pub(super) enum LiveMessage {
    Batch(u64, Vec<Event>),
    Failed(u64, String, Failure),
}

/// Starts one follow thread per channel, sending batches to `sender`.
pub(super) fn subscribe(
    channels: Vec<String>,
    session: u64,
    cancel: Arc<AtomicBool>,
    sender: smol::channel::Sender<LiveMessage>,
) {
    for channel in channels {
        let sender = sender.clone();
        let cancel = cancel.clone();
        std::thread::spawn(move || {
            let batches = sender.clone();
            let result = event_live::follow(&channel, "*", &cancel, |events| {
                if !events.is_empty() {
                    let _ = batches.try_send(LiveMessage::Batch(session, events));
                }
            });
            if let Err(failure) = result {
                let _ = sender.try_send(LiveMessage::Failed(session, channel, failure));
            }
        });
    }
}

/// Merges received events ahead of the held list, keeping each channel record once.
/// Returns the merged list, the count of new records and the newest received time.
pub(super) fn merge_live(
    old: Arc<Vec<Event>>,
    new: Vec<Event>,
    limit: usize,
) -> (Vec<Event>, usize, Option<i64>) {
    let newest = new.iter().map(|event| event.time).max();
    let mut seen: HashSet<(Arc<str>, u64)> = old
        .iter()
        .map(|event| (event.channel.clone(), event.record))
        .collect();
    let mut fresh = Vec::new();
    for event in new {
        if seen.insert((event.channel.clone(), event.record)) {
            fresh.push(event);
        }
    }
    let added = fresh.len();
    fresh.sort_by_key(|event| std::cmp::Reverse(event.time));
    let (merged, _) = model::merge(vec![fresh, (*old).clone()], limit);
    (merged, added, newest)
}

/// A finished merge, or its batch when the read generation moved on.
pub(super) type LiveMerge = (Vec<Event>, usize, Option<i64>);

/// Keeps a merge made for the current read, or hands its batch back to merge
/// into the list a newer read holds.
pub(super) fn land(
    started: u64,
    current: u64,
    merged: LiveMerge,
    moved: Vec<Event>,
) -> Result<LiveMerge, Vec<Event>> {
    if started == current {
        Ok(merged)
    } else {
        Err(moved)
    }
}

#[cfg(test)]
mod tests {
    use super::{Blocked, accepted, blocked, land, merge_live, reason};
    use goodgood_core::event_log::{Event, Level};
    use std::path::Path;
    use std::sync::Arc;

    fn event(channel: &str, record: u64, time: i64) -> Event {
        Event {
            record,
            time,
            id: 1,
            level: Level::Error,
            audit: None,
            channel: channel.into(),
            provider: "Disk".into(),
            data: "".into(),
            file: None,
        }
    }

    #[test]
    fn live_is_refused_for_file_custom_zoom_and_older_views() {
        assert_eq!(blocked(false, false, false, false), None);
        assert_eq!(blocked(true, false, false, false), Some(Blocked::File));
        assert_eq!(blocked(false, true, false, false), Some(Blocked::Custom));
        assert_eq!(blocked(false, false, true, false), Some(Blocked::Zoom));
        assert_eq!(blocked(false, false, false, true), Some(Blocked::Older));
    }

    #[test]
    fn a_saved_file_blocks_live() {
        let period = super::model::Period::Week;
        let file = Path::new("saved.evtx");
        assert_eq!(reason(Some(file), period, None, false), Some(Blocked::File));
        assert_eq!(reason(None, period, None, false), None);
    }

    #[test]
    fn a_batch_from_another_session_is_discarded() {
        assert!(accepted(4, true, 4));
        assert!(!accepted(4, true, 3));
        assert!(!accepted(4, false, 4));
    }

    #[test]
    fn merge_live_orders_drops_duplicates_and_keeps_the_limit() {
        let old = Arc::new(vec![
            event("System", 2, 20),
            event("Application", 2, 20),
            event("System", 1, 10),
        ]);
        let new = vec![
            event("System", 2, 20),
            event("System", 3, 30),
            event("System", 4, 25),
            event("System", 3, 30),
        ];
        let (merged, added, newest) = merge_live(old, new, 3);
        assert_eq!(added, 2);
        assert_eq!(newest, Some(30));
        let keys: Vec<_> = merged
            .iter()
            .map(|e| (&*e.channel, e.record, e.time))
            .collect();
        assert_eq!(
            keys,
            [("System", 3, 30), ("System", 4, 25), ("System", 2, 20)]
        );
        let (limited, added, _) = merge_live(
            Arc::new(vec![event("System", 1, 10)]),
            vec![event("System", 2, 20)],
            1,
        );
        assert_eq!(added, 1);
        assert_eq!(limited[0].record, 2);
    }

    #[test]
    fn stale_live_results_merge_into_the_new_read_without_loss_or_duplicates() {
        let (limit, e) = (10, event);
        let (held, ..) = merge_live(
            Arc::new(Vec::new()),
            vec![e("System", 1, 10), e("System", 2, 20)],
            limit,
        );
        let fresh = Arc::new(vec![
            e("System", 3, 30),
            e("System", 2, 20),
            e("System", 1, 10),
        ]);
        let moved = vec![e("System", 2, 20), e("System", 4, 40)];
        let stale = merge_live(Arc::new(held), moved.clone(), limit);
        let retry = land(1, 2, stale, moved.clone()).expect_err("stale");
        assert_eq!(retry, moved);
        let (landed, added, newest) = merge_live(fresh, retry, limit);
        assert_eq!((added, newest), (1, Some(40)));
        let records: Vec<_> = landed.iter().map(|e| e.record).collect();
        assert_eq!(records, [4, 3, 2, 1]);
        let (again, added, _) = merge_live(Arc::new(landed), moved, limit);
        assert_eq!((added, again.len()), (0, 4));
        let (events, added, newest) =
            land(2, 2, (vec![e("System", 1, 10)], 0, Some(10)), vec![]).expect("fresh");
        assert_eq!((events.len(), added, newest), (1, 0, Some(10)));
    }
}
