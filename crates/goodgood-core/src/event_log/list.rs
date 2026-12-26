//! What is worked out from the events kept in memory: which of them match,
//! how many there are of each kind, and groups of the same event.

use super::{Audit, Event, Filter, Level, known};
use crate::query::Query;
use std::collections::HashMap;
use std::sync::Arc;

/// The keys the search box knows.
pub const KEYS: [&str; 4] = ["id", "source", "level", "channel"];

/// The name of a level or audit result, as its text's key and as typed in the
/// search box.
pub fn kind(event: &Event) -> &'static str {
    match (event.audit, event.level) {
        (Some(Audit::Failure), _) => "failure",
        (Some(Audit::Success), _) => "success",
        (None, Level::Critical) => "critical",
        (None, Level::Error) => "error",
        (None, Level::Warning) => "warning",
        (None, Level::Information) => "information",
        (None, Level::Verbose) => "verbose",
    }
}

/// How much an event asks for attention; the most comes first.
pub fn rank(event: &Event) -> u8 {
    match (event.audit, event.level) {
        (_, Level::Critical) => 0,
        (Some(Audit::Failure), _) | (_, Level::Error) => 1,
        (_, Level::Warning) => 2,
        (_, Level::Information) => 3,
        (_, Level::Verbose) => 4,
    }
}

impl Filter {
    /// Whether the event is within everything but the level and audit parts.
    pub fn admits(&self, event: &Event) -> bool {
        (self.ids.is_empty() || self.ids.iter().any(|(a, b)| (*a..=*b).contains(&event.id)))
            && !self.without_ids.contains(&event.id)
            && (self.providers.is_empty() || self.providers.iter().any(|p| **p == *event.provider))
            && !self
                .without_providers
                .iter()
                .any(|p| **p == *event.provider)
            && self.from.is_none_or(|from| event.time >= from)
            && self.to.is_none_or(|to| event.time <= to)
    }

    /// Whether the event has a level or audit result the filter asks for. With
    /// both empty everything passes; otherwise an audit needs its result and
    /// another event needs its level, even when the other list is empty.
    pub fn admits_kind(&self, event: &Event) -> bool {
        if self.levels.is_empty() && self.audits.is_empty() {
            return true;
        }
        match event.audit {
            Some(audit) => self.audits.contains(&audit),
            None => self.levels.contains(&event.level),
        }
    }
}

/// Whether an event is what the search box asks for. `names` gives the shown
/// name of a level, result or channel, lowercase.
pub fn found(query: &Query, event: &Event, names: impl Fn(&str) -> String) -> bool {
    let contains = |text: &str| text.to_lowercase().contains(&query.text);
    let plain = query.text.is_empty()
        || contains(&event.provider)
        || contains(&event.data)
        || event.id.to_string() == query.text;
    plain
        && query.passes(
            |key| match key {
                "source" => vec![event.provider.to_lowercase()],
                "channel" => vec![event.channel.to_lowercase(), names(&event.channel)],
                "level" => vec![kind(event).into(), names(kind(event))],
                _ => Vec::new(),
            },
            |key| match key {
                "id" => vec![event.id.into()],
                _ => Vec::new(),
            },
        )
}

/// How many events there are of each level and audit result.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Tally {
    /// In `Level` order.
    pub levels: [usize; 5],
    pub success: usize,
    pub failure: usize,
}

impl Tally {
    pub fn add(&mut self, event: &Event) {
        match event.audit {
            Some(Audit::Success) => self.success += 1,
            Some(Audit::Failure) => self.failure += 1,
            None => self.levels[event.level as usize] += 1,
        }
    }
}

/// One stretch of time: how many errors, warnings and other events it has.
pub type Bin = [u32; 3];

/// Events counted into `count` equal stretches from `from` to `to`.
pub fn bins<'a>(
    events: impl Iterator<Item = &'a Event>,
    from: i64,
    to: i64,
    count: usize,
) -> Vec<Bin> {
    let mut out = vec![Bin::default(); count];
    for event in events {
        let Some(bin) = place(event.time, from, to, count) else {
            continue;
        };
        out[bin][usize::from(rank(event).clamp(1, 3) - 1)] += 1;
    }
    out
}

fn place(time: i64, from: i64, to: i64, count: usize) -> Option<usize> {
    if count == 0 || time < from || time > to {
        return None;
    }
    let since = |at: i64| at as i128 - from as i128;
    let place = since(time) * count as i128 / since(to).max(1);
    Some(place.min(count as i128 - 1) as usize)
}

/// How many stretches a group's trend has.
pub const TREND: usize = 18;

/// The same event, written once or many times.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Group {
    pub channel: Arc<str>,
    pub provider: Arc<str>,
    pub id: u16,
    /// The service or program it is about, for the events that name one.
    pub subject: Option<Box<str>>,
    /// The place of its newest event in the list that was grouped.
    pub newest: usize,
    /// The most severe kind among its events (see `rank`).
    pub rank: u8,
    pub count: usize,
    pub first: i64,
    pub last: i64,
    pub trend: [u32; TREND],
}

/// Groups `events` (newest first), the most severe and then the newest first.
/// `shown` are places in `events`.
pub fn groups(events: &[Event], shown: &[usize], from: i64, to: i64) -> Vec<Group> {
    let mut places: HashMap<(&str, &str, u16, Option<&str>), usize> = HashMap::new();
    let mut out: Vec<Group> = Vec::new();
    for &index in shown {
        let Some(event) = events.get(index) else {
            continue;
        };
        let subject = known::subject(event);
        let place_of = *places
            .entry((&event.channel, &event.provider, event.id, subject))
            .or_insert_with(|| {
                out.push(Group {
                    channel: event.channel.clone(),
                    provider: event.provider.clone(),
                    id: event.id,
                    subject: subject.map(Into::into),
                    newest: index,
                    rank: rank(event),
                    count: 0,
                    first: event.time,
                    last: event.time,
                    trend: [0; TREND],
                });
                out.len() - 1
            });
        let group = &mut out[place_of];
        group.count += 1;
        group.rank = group.rank.min(rank(event));
        group.first = group.first.min(event.time);
        group.last = group.last.max(event.time);
        if let Some(bin) = place(event.time, from, to, TREND) {
            group.trend[bin] += 1;
        }
    }
    out.sort_by_key(|group| (group.rank, std::cmp::Reverse(group.last)));
    out
}

#[cfg(test)]
mod tests {
    use super::{KEYS, Tally, bins, found, groups, kind};
    use crate::event_log::known::sample;
    use crate::event_log::{Audit, Event, Filter, Level};
    use crate::query::parse;

    fn event(id: u16, level: Level, time: i64) -> Event {
        Event {
            level,
            time,
            ..sample("System", "Disk", id, "\\Device\\Harddisk0")
        }
    }

    #[test]
    fn the_same_event_becomes_one_group_and_the_severe_come_first() {
        let stopped = |name: &str, time| Event {
            time,
            ..sample("System", "Service Control Manager", 7031, name)
        };
        let events = [
            event(153, Level::Warning, 90),
            stopped("Spooler", 80),
            stopped("Update", 70),
            event(153, Level::Warning, 60),
            stopped("Spooler", 0),
        ];
        let all: Vec<usize> = (0..events.len()).collect();
        let found = groups(&events, &all, 0, 90);
        let summary: Vec<_> = found
            .iter()
            .map(|g| (g.id, g.subject.as_deref(), g.count, g.newest))
            .collect();
        assert_eq!(
            summary,
            [
                (7031, Some("Spooler"), 2, 1),
                (7031, Some("Update"), 1, 2),
                (153, None, 2, 0)
            ]
        );
        assert_eq!((found[0].first, found[0].last), (0, 80));
        assert_eq!(found[0].trend.iter().sum::<u32>(), 2);
        assert_eq!(groups(&events, &[4, 99], 0, 90).len(), 1);
    }

    #[test]
    fn bins_cover_both_ends_and_leave_out_the_rest() {
        let events = [
            event(1, Level::Critical, 0),
            event(1, Level::Warning, 100),
            event(1, Level::Verbose, 50),
            event(1, Level::Error, 101),
        ];
        assert_eq!(bins(events.iter(), 0, 100, 2), [[1, 0, 0], [0, 1, 1]]);
        assert_eq!(bins(events.iter(), 5, 5, 0), Vec::<super::Bin>::new());
        assert_eq!(bins(events.iter(), i64::MIN, i64::MAX, 1), [[2, 1, 1]]);
    }

    #[test]
    fn audits_are_told_by_their_result_not_their_level() {
        let failed = Event {
            audit: Some(Audit::Failure),
            ..event(4625, Level::Information, 1)
        };
        assert_eq!(kind(&failed), "failure");
        let mut tally = Tally::default();
        tally.add(&failed);
        tally.add(&event(1, Level::Error, 1));
        assert_eq!((tally.failure, tally.levels), (1, [0, 1, 0, 0, 0]));
        let errors = Filter {
            levels: vec![Level::Error],
            audits: vec![Audit::Success],
            ..Filter::default()
        };
        assert!(!errors.admits_kind(&failed));
        assert!(errors.admits_kind(&event(1, Level::Error, 1)));
    }

    #[test]
    fn kind_admits_levels_and_audits_by_the_same_rule() {
        let error = event(1, Level::Error, 1);
        let warning = event(1, Level::Warning, 1);
        let failed = Event {
            audit: Some(Audit::Failure),
            ..event(1, Level::Error, 1)
        };
        let success = Event {
            audit: Some(Audit::Success),
            ..event(1, Level::Error, 1)
        };
        let none = Filter::default();
        assert!(none.admits_kind(&error));
        assert!(none.admits_kind(&failed));
        assert!(none.admits_kind(&success));

        let levels_only = Filter {
            levels: vec![Level::Error],
            ..Filter::default()
        };
        assert!(levels_only.admits_kind(&error));
        assert!(!levels_only.admits_kind(&warning));
        assert!(!levels_only.admits_kind(&failed));
        assert!(!levels_only.admits_kind(&success));

        let audits_only = Filter {
            audits: vec![Audit::Failure],
            ..Filter::default()
        };
        assert!(!audits_only.admits_kind(&error));
        assert!(audits_only.admits_kind(&failed));
        assert!(!audits_only.admits_kind(&success));

        let both = Filter {
            levels: vec![Level::Error],
            audits: vec![Audit::Failure],
            ..Filter::default()
        };
        assert!(both.admits_kind(&error));
        assert!(!both.admits_kind(&warning));
        assert!(both.admits_kind(&failed));
        assert!(!both.admits_kind(&success));
    }

    #[test]
    fn filters_narrow_by_id_provider_and_time() {
        let disk = event(153, Level::Warning, 10);
        let admits = |change: fn(&mut Filter)| {
            let mut filter = Filter::default();
            change(&mut filter);
            filter.admits(&disk)
        };
        assert!(admits(|f| f.ids = vec![(150, 160)]));
        assert!(!admits(|f| f.ids = vec![(1, 2)]));
        assert!(!admits(|f| f.without_ids = vec![153]));
        assert!(!admits(|f| f.without_providers = vec!["Disk".into()]));
        assert!(!admits(|f| f.providers = vec!["disk 2".into()]));
        assert!(admits(|f| (f.from, f.to) = (Some(10), Some(10))));
        assert!(!admits(|f| f.from = Some(11)));
    }

    #[test]
    fn the_search_box_knows_its_keys_and_searches_the_rest_as_text() {
        let disk = event(153, Level::Warning, 10);
        let names = |name: &str| {
            if name == "warning" {
                "경고".into()
            } else {
                String::new()
            }
        };
        let hit = |text: &str| found(&parse(text, &KEYS), &disk, names);
        for text in [
            "",
            "harddisk",
            "DISK",
            "153",
            "id:153",
            "id:>=150 source:dis",
            "level:경고",
            "level:warning",
            "channel:sys",
            "-id:7",
        ] {
            assert!(hit(text), "{text}");
        }
        for text in ["15", "id:15", "level:error", "source:usb", "nothing"] {
            assert!(!hit(text), "{text}");
        }
    }
}
