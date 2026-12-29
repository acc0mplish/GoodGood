//! Whole-body search: targets, batching around a separate Messages worker.
use super::model::{self, Conditions};
use super::{io, is_security};
use goodgood_core::event_log::Event;
use goodgood_core::event_log::detail::Key;
use goodgood_core::event_log::list;
use goodgood_core::event_log::messages::{Answer, Messages};
use goodgood_core::query;
use std::collections::HashSet;
use std::path::Path;

/// Events asked about at once.
pub(super) const BATCH: usize = 40;
/// Newest matching events whose bodies are checked.
pub(in crate::frontend) const MOST: usize = 5_000;

/// How a finished body search is described.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::frontend) enum Finished {
    Empty,
    Found(usize),
}

/// Chooses the finished message from how many events were found.
pub(super) fn finished(found: usize) -> Finished {
    match found {
        0 => Finished::Empty,
        count => Finished::Found(count),
    }
}

/// The plain words of a query, without field qualifiers; `None` when none remain.
pub(in crate::frontend) fn words(raw: &str) -> Option<String> {
    let parsed = query::parse(raw, &list::KEYS);
    (!parsed.text.trim().is_empty()).then_some(parsed.text)
}

pub(super) struct Targets {
    pub keys: Vec<Key>,
    pub security: bool,
    pub capped: bool,
}

/// Passing events in newest order, excluding Security, up to the cap.
pub(super) fn targets(
    events: &[Event],
    conditions: &Conditions,
    range: (Option<i64>, i64),
    file: Option<&Path>,
    names: impl Fn(&str) -> String,
) -> Targets {
    let to = range.1;
    let from = range
        .0
        .unwrap_or_else(|| events.iter().map(|e| e.time).min().unwrap_or(to));
    let window = conditions.zoom.unwrap_or((from, to));
    let full = query::parse(&conditions.query, &list::KEYS);
    let mut parsed = full.clone();
    parsed.text.clear();
    let mut security = false;
    let mut candidates: Vec<(i64, Key)> = Vec::new();
    for event in events {
        let passes = conditions.narrow.admits(event)
            && conditions
                .related
                .as_ref()
                .is_none_or(|(_, related)| related.admits(event))
            && model::kind_on(conditions, event)
            && model::in_view(event.time, from, to, window)
            && list::found(&parsed, event, &names)
            && (full.text.is_empty() || !list::found(&full, event, &names));
        if !passes {
            continue;
        }
        if is_security(&event.channel) {
            security = true;
            continue;
        }
        candidates.push((event.time, io::key(file, event)));
    }
    candidates.sort_by_key(|item| std::cmp::Reverse(item.0));
    let capped = candidates.len() > MOST;
    let keys = candidates
        .into_iter()
        .take(MOST)
        .map(|(_, key)| key)
        .collect();
    Targets {
        keys,
        security,
        capped,
    }
}

pub(super) enum Step {
    Wait,
    Ask(Vec<Key>),
    Done,
}

#[derive(Default)]
pub(in crate::frontend) struct SearchState {
    pub found: HashSet<Key>,
    pub running: bool,
    pub done: usize,
    pub total: usize,
    pub security: bool,
    pub capped: bool,
    pub query_text: String,
    pub(super) session: u64,
    pub(super) messages: Option<Messages>,
    conditions: Option<Conditions>,
    targets: Vec<Key>,
    pending: HashSet<Key>,
    next: usize,
    changed: bool,
}

impl SearchState {
    /// The finished result, or `None` while running, cancelled or untouched.
    pub(in crate::frontend) fn outcome(&self) -> Option<Finished> {
        (!self.running && self.conditions.is_some()).then(|| finished(self.found.len()))
    }

    pub(super) fn next_session(&mut self) -> u64 {
        self.session = self.session.wrapping_add(1);
        self.session
    }

    /// Drops the found set and the running job; returns whether shown rows changed.
    pub(super) fn clear(&mut self) -> bool {
        let had = !self.found.is_empty();
        let session = self.session.wrapping_add(1);
        *self = Self {
            session,
            ..Self::default()
        };
        had
    }

    /// Clears the search when conditions are no longer those it started with.
    pub(super) fn clear_if_changed(&mut self, conditions: &Conditions) -> bool {
        if self
            .conditions
            .as_ref()
            .is_some_and(|saved| saved != conditions)
        {
            self.clear()
        } else {
            false
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn begin(
        &mut self,
        session: u64,
        conditions: Conditions,
        query_text: String,
        targets: Targets,
        messages: Messages,
    ) -> Option<Vec<Key>> {
        let total = targets.keys.len();
        *self = Self {
            session,
            conditions: Some(conditions),
            query_text,
            total,
            security: targets.security,
            capped: targets.capped,
            targets: targets.keys,
            running: total > 0,
            messages: (total > 0).then_some(messages),
            ..Self::default()
        };
        if self.running {
            Some(self.take_batch())
        } else {
            None
        }
    }

    fn take_batch(&mut self) -> Vec<Key> {
        let start = self.next.min(self.targets.len());
        let end = start.saturating_add(BATCH).min(self.targets.len());
        let batch = self
            .targets
            .get(start..end)
            .map(<[Key]>::to_vec)
            .unwrap_or_default();
        self.pending = batch.iter().cloned().collect();
        self.next = end;
        batch
    }

    pub(super) fn take_changed(&mut self) -> bool {
        std::mem::take(&mut self.changed)
    }

    pub(super) fn accept(&mut self, key: &Key, answer: &Answer) -> Step {
        if !self.pending.remove(key) {
            return Step::Wait;
        }
        self.done = self.done.saturating_add(1).min(self.total);
        if let Answer::Text(Some(body)) = answer
            && !self.query_text.is_empty()
            && body.to_lowercase().contains(&self.query_text)
            && self.found.insert(key.clone())
        {
            self.changed = true;
        }
        if !self.pending.is_empty() {
            return Step::Wait;
        }
        if self.next >= self.targets.len() {
            self.running = false;
            Step::Done
        } else {
            Step::Ask(self.take_batch())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Conditions, Finished, MOST, SearchState, finished, targets, words};
    use goodgood_core::event_log::{Event, Level, Source};
    use std::collections::HashSet;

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
    fn body_words_drop_field_qualifiers_and_empty_text_hides_the_button() {
        assert_eq!(
            words("id:7 source:Disk DISK error").as_deref(),
            Some("disk error")
        );
        assert_eq!(words("id:7 channel:System"), None);
        assert_eq!(words("   "), None);
    }

    #[test]
    fn targets_skip_security_and_stop_at_the_newest_cap() {
        let mut events = vec![event("System", 1, 1)];
        events.push(event("Security", 2, 2));
        for record in 0..=(MOST as u64) {
            events.push(event("Application", record + 10, record as i64 + 3));
        }
        let out = targets(
            &events,
            &Conditions::default(),
            (Some(0), i64::MAX),
            None,
            |_| String::new(),
        );
        assert!(out.security);
        assert!(out.capped);
        assert_eq!(out.keys.len(), MOST);
        assert!(out.keys.iter().all(|key| !matches!(
            &key.source,
            Source::Channel(name) if name.eq_ignore_ascii_case("Security")
        )));
        assert_eq!(
            out.keys.first().map(|key| key.record),
            Some(MOST as u64 + 10)
        );
    }

    #[test]
    fn changing_conditions_empties_the_found_set() {
        let conditions = Conditions::default();
        let mut state = SearchState {
            conditions: Some(conditions.clone()),
            found: HashSet::from([super::super::io::key(None, &event("System", 1, 1))]),
            ..SearchState::default()
        };
        assert!(!state.clear_if_changed(&conditions));
        assert_eq!(state.found.len(), 1);
        let mut changed = conditions;
        changed.query = "disk".into();
        assert!(state.clear_if_changed(&changed));
        assert!(state.found.is_empty());
        assert!(state.conditions.is_none());
    }

    #[test]
    fn file_targets_use_file_keys_and_skip_security_bodies() {
        let file = std::path::Path::new("saved.evtx");
        let events = [event("System", 1, 1), event("Security", 2, 2)];
        let out = targets(
            &events,
            &Conditions::default(),
            (Some(0), 10),
            Some(file),
            |_| String::new(),
        );
        assert!(out.security);
        assert_eq!(out.keys, [super::super::io::key(Some(file), &events[0])]);
    }

    #[test]
    fn body_search_skips_events_already_shown_and_counts_the_rest() {
        let mut visible = event("System", 1, 10);
        visible.data = "needle in data".into();
        let events = [visible, event("System", 2, 20)];
        let conditions = Conditions {
            query: "needle".into(),
            ..Conditions::default()
        };
        let out = targets(&events, &conditions, (Some(0), 100), None, |_| {
            String::new()
        });
        let key = super::super::io::key(None, &events[1]);
        assert_eq!(out.keys, vec![key.clone()]);
        let mut state = SearchState::default();
        let messages = goodgood_core::event_log::messages::Messages::new(|_, _| {});
        let batch = state.begin(1, conditions, "needle".into(), out, messages);
        assert_eq!(batch, Some(vec![key.clone()]));
        let answer = goodgood_core::event_log::messages::Answer::Text(Some("needle body".into()));
        assert!(matches!(state.accept(&key, &answer), super::Step::Done));
        assert_eq!(state.outcome(), Some(Finished::Found(1)));
    }

    #[test]
    fn a_finished_search_picks_its_wording() {
        assert_eq!(finished(0), Finished::Empty);
        assert_eq!(finished(3), Finished::Found(3));
    }
}
