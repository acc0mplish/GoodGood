//! Key events: card values, retention and the conditions a card opens.
use super::model::Conditions;
use goodgood_core::event_log::filter::xpath;
use goodgood_core::event_log::known::{self, Topic};
use goodgood_core::event_log::reader::{self, Outcome};
use goodgood_core::event_log::{Audit, Event, Failure, Level, Source};
use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, Ordering};

type Text = &'static [&'static str];
type Ids = &'static [u16];
struct Spec {
    channels: Text,
    ids: Ids,
    providers: Text,
}
fn spec_of(channels: Text, ids: Ids, providers: Text) -> Spec {
    Spec {
        channels,
        ids,
        providers,
    }
}
fn spec(topic: Topic) -> Spec {
    const AUD: &str = "Microsoft-Windows-Security-Auditing";
    const SCM: &str = "Service Control Manager";
    const EVL: &str = "Microsoft-Windows-Eventlog";
    match topic {
        Topic::LogonFailed => spec_of(&["Security"], &[4625, 4771, 4776], &[AUD]),
        Topic::LockedOut => spec_of(&["Security"], &[4740], &[AUD]),
        Topic::LogCleared => spec_of(&["Security", "System"], &[1102, 104], &[EVL]),
        Topic::ServiceStopped => spec_of(&["System"], &[7031, 7034], &[SCM]),
        Topic::ServiceInstalled => spec_of(&["System"], &[7045], &[SCM]),
        Topic::AppFailed => spec_of(
            &["Application"],
            &[1000, 1002],
            &["Application Error", "Application Hang"],
        ),
        Topic::Restarted => spec_of(
            &["System"],
            &[41, 6008],
            &["Microsoft-Windows-Kernel-Power", "EventLog"],
        ),
    }
}

/// The channels and conditions that show one topic's events in the table.
pub(in crate::frontend) fn topic_conditions(topic: Topic) -> (Vec<String>, Conditions) {
    let spec = spec(topic);
    let mut conditions = Conditions::default();
    conditions.levels.push(Level::Information);
    conditions.audits.push(Audit::Success);
    conditions.narrow.ids = spec.ids.iter().map(|&id| (id, id)).collect();
    conditions.narrow.providers = spec.providers.iter().map(|&p| p.to_owned()).collect();
    let mut channels = Vec::new();
    for &name in spec.channels {
        channels.push(name.to_owned());
    }
    (channels, conditions)
}

pub(in crate::frontend) fn is_partial(outcome: &Outcome) -> bool {
    outcome.more || outcome.cancelled || outcome.stopped.is_some()
}

/// The content of a recent key event: security logs hide account subjects.
pub(in crate::frontend) fn recent_text(channel: &str, name: &str, subject: Option<&str>) -> String {
    if super::is_security(channel) {
        return name.to_owned();
    }
    match subject {
        Some(subject) => format!("{name} · {subject}"),
        None => name.to_owned(),
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::frontend) struct ChannelRead {
    pub(in crate::frontend) channel: String,
    pub(in crate::frontend) events: Vec<Event>,
    pub(in crate::frontend) outcome: Result<Outcome, Failure>,
    pub(in crate::frontend) oldest: Result<Option<i64>, Failure>,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::frontend) struct Counts {
    pub(in crate::frontend) count: usize,
    pub(in crate::frontend) subjects: usize,
    pub(in crate::frontend) last: Option<i64>,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::frontend) struct Card {
    pub(in crate::frontend) topic: Topic,
    pub(in crate::frontend) value: Result<Counts, Failure>,
    pub(in crate::frontend) unread: Vec<String>,
    pub(in crate::frontend) partial: bool,
    pub(in crate::frontend) clipped: bool,
    pub(in crate::frontend) range: Option<(i64, i64)>,
}
impl Card {
    pub(in crate::frontend) fn incomplete(&self) -> bool {
        !self.unread.is_empty() || self.partial || self.clipped
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::frontend) struct Retention {
    pub(in crate::frontend) channels: Vec<(String, Result<Option<i64>, Failure>, bool)>,
    pub(in crate::frontend) short: bool,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::frontend) struct Summary {
    pub(in crate::frontend) cards: Vec<Card>,
    pub(in crate::frontend) retention: Retention,
    pub(in crate::frontend) recent: Vec<Event>,
    pub(in crate::frontend) security_denied: bool,
}

pub(in crate::frontend) fn summarize(reads: &[ChannelRead], range: (Option<i64>, i64)) -> Summary {
    let mut cards = Vec::new();
    for &topic in &known::TOPICS {
        cards.push(card(topic, reads, range));
    }
    let mut channels = Vec::new();
    let mut recent = Vec::new();
    let mut security_denied = false;
    let mut short = false;
    for read in reads {
        let channel_short = match (range.0, read.oldest) {
            (Some(from), Ok(Some(oldest))) => oldest > from,
            _ => false,
        };
        short |= channel_short;
        channels.push((read.channel.clone(), read.oldest, channel_short));
        if read.channel.eq_ignore_ascii_case("Security") && read.outcome == Err(Failure::Denied) {
            security_denied = true;
        }
        if read.outcome.is_ok() {
            for event in &read.events {
                if in_range(event, range) && known::topic(event).is_some() {
                    recent.push(event.clone());
                }
            }
        }
    }
    recent.sort_by_key(|event| std::cmp::Reverse(event.time));
    recent.truncate(10);
    let retention = Retention { channels, short };
    Summary {
        cards,
        retention,
        recent,
        security_denied,
    }
}

fn in_range(event: &Event, range: (Option<i64>, i64)) -> bool {
    range.0.is_none_or(|from| event.time >= from) && event.time <= range.1
}

fn card(topic: Topic, reads: &[ChannelRead], range: (Option<i64>, i64)) -> Card {
    let mut unread = Vec::new();
    let mut failures = Vec::new();
    let mut readable = Vec::new();
    for &name in spec(topic).channels {
        let found = reads.iter().find(|r| r.channel == name);
        if let Some(read) = found {
            if let Err(failure) = read.outcome {
                unread.push(name.to_owned());
                failures.push(failure);
            } else {
                readable.push(read);
            }
        } else {
            unread.push(name.to_owned());
            failures.push(Failure::Other(0));
        }
    }
    if readable.is_empty() {
        let mut failure = failures.first().copied().unwrap_or(Failure::Other(0));
        if failures.contains(&Failure::Denied) {
            failure = Failure::Denied;
        }
        return Card {
            topic,
            value: Err(failure),
            unread,
            partial: false,
            clipped: false,
            range: None,
        };
    }
    let mut subjects = HashSet::new();
    let mut last: Option<i64> = None;
    let mut count = 0;
    for read in &readable {
        for event in &read.events {
            if !in_range(event, range) || known::topic(event) != Some(topic) {
                continue;
            }
            count += 1;
            if let Some(subject) = known::subject(event) {
                subjects.insert(subject);
            }
            last = Some(last.map_or(event.time, |t| t.max(event.time)));
        }
    }
    let mut partial = false;
    let mut clipped = false;
    let mut start = range.0;
    for read in &readable {
        if let Ok(Some(oldest)) = read.oldest {
            start = Some(start.map_or(oldest, |from| from.max(oldest)));
            if range.0.is_some_and(|from| oldest > from) {
                clipped = true;
            }
        }
        if matches!(read.outcome, Ok(o) if is_partial(&o)) {
            partial = true;
            if let Some(earliest) = read.events.iter().map(|e| e.time).min() {
                start = Some(start.map_or(earliest, |from| from.max(earliest)));
            }
        }
    }
    let range = start.map(|from| (from.min(range.1), range.1));
    let counts = Counts {
        count,
        subjects: subjects.len(),
        last,
    };
    Card {
        topic,
        value: Ok(counts),
        unread,
        partial,
        clipped,
        range,
    }
}

/// Why a readable audit card can still show no events; the policy is not read.
pub(in crate::frontend) fn zero_hint(
    topic: Topic,
    value: &Result<Counts, Failure>,
) -> Option<&'static str> {
    match value {
        Ok(counts) if counts.count == 0 => match topic {
            Topic::LogonFailed => Some("logs.key.auditOff"),
            Topic::LockedOut => Some("logs.key.auditSuccess"),
            _ => None,
        },
        _ => None,
    }
}

pub(in crate::frontend) type OldestList = Vec<(String, Result<Option<i64>, Failure>)>;

/// The oldest event left in each of up to three sources, in order.
pub(in crate::frontend) fn oldest_times(
    sources: &[(String, Source)],
    cancel: &AtomicBool,
) -> OldestList {
    let mut out = Vec::new();
    for (name, source) in sources.iter().take(3) {
        if cancel.load(Ordering::Relaxed) {
            break;
        }
        out.push((name.clone(), reader::oldest(source)));
    }
    out
}

pub(in crate::frontend) fn read_all(from: Option<i64>, to: i64, cancel: &AtomicBool) -> Summary {
    let queries = known::queries(from, Some(to));
    let sources: Vec<(String, Source)> = queries
        .iter()
        .map(|(channel, _)| {
            (
                (*channel).to_owned(),
                Source::Channel((*channel).to_owned()),
            )
        })
        .collect();
    let mut oldest = oldest_times(&sources, cancel);
    let mut reads = Vec::new();
    for (channel, filter) in queries {
        let source = Source::Channel(channel.to_owned());
        let mut events = Vec::new();
        let outcome = match xpath(&filter) {
            Ok(query) => reader::read(&source, &query, reader::MOST, cancel, |batch| {
                events.extend(batch);
            }),
            Err(_) => Err(Failure::Query),
        };
        let oldest = oldest
            .iter()
            .position(|(name, _)| name == channel)
            .map_or_else(|| reader::oldest(&source), |at| oldest.remove(at).1);
        reads.push(ChannelRead {
            channel: channel.to_owned(),
            events,
            outcome,
            oldest,
        });
    }
    summarize(&reads, (from, to))
}

#[cfg(test)]
mod tests {
    use super::super::model;
    use super::{
        Card, ChannelRead, Counts, Summary, is_partial, recent_text, summarize, topic_conditions,
        zero_hint,
    };
    use goodgood_core::event_log::known::{self, Topic};
    use goodgood_core::event_log::reader::Outcome;
    use goodgood_core::event_log::{Audit, Event, Failure, Level};

    type Opt = Option<Audit>;
    type Ev = (Level, Opt, i64, &'static str);
    const A: &str = "Microsoft-Windows-Security-Auditing";
    const E: &str = "Microsoft-Windows-Eventlog";
    const S: &str = "Service Control Manager";

    fn event(c: &str, p: &str, id: u16, lv: Level, au: Opt, t: i64, d: &str) -> Event {
        Event {
            record: 1,
            time: t,
            id,
            level: lv,
            audit: au,
            channel: c.into(),
            provider: p.into(),
            data: d.into(),
            file: None,
        }
    }
    fn read(ch: &str, events: Vec<Event>, o: Outcome, oldest: Option<i64>) -> ChannelRead {
        ChannelRead {
            channel: ch.into(),
            events,
            outcome: Ok(o),
            oldest: Ok(oldest),
        }
    }
    fn out(count: usize) -> Outcome {
        Outcome {
            count,
            ..Outcome::default()
        }
    }
    fn denied(ch: &str) -> ChannelRead {
        ChannelRead {
            channel: ch.into(),
            events: vec![],
            outcome: Err(Failure::Denied),
            oldest: Err(Failure::Denied),
        }
    }
    fn card_for(s: &Summary, t: Topic) -> &Card {
        s.cards.iter().find(|c| c.topic == t).expect("topic card")
    }
    fn counts(c: &Card) -> (usize, usize, Option<i64>) {
        match &c.value {
            Ok(v) => (v.count, v.subjects, v.last),
            Err(_) => (usize::MAX, usize::MAX, None),
        }
    }

    #[test]
    fn card_values_keep_unread_and_cut_reads_visible() {
        let empty = |ch| read(ch, vec![], out(0), Some(0));
        let reads = vec![empty("Security"), empty("System"), empty("Application")];
        let summary = summarize(&reads, (Some(100), 1000));
        assert!(summary.cards.iter().all(|c| counts(c) == (0, 0, None)));
        assert!(summary.cards.iter().all(|c| !c.incomplete()));
        assert!(summary.recent.is_empty());
        let reads = vec![denied("Security"), denied("System"), denied("Application")];
        let summary = summarize(&reads, (Some(0), 1000));
        assert!(summary.security_denied);
        assert!(
            summary
                .cards
                .iter()
                .all(|c| c.value == Err(Failure::Denied))
        );
        assert_eq!(card_for(&summary, Topic::LogCleared).unread.len(), 2);
        let cleared = event("System", E, 104, Level::Information, None, 500, "");
        let reads = vec![
            denied("Security"),
            read("System", vec![cleared], out(1), Some(400)),
            empty("Application"),
        ];
        let summary = summarize(&reads, (Some(100), 1000));
        let card = card_for(&summary, Topic::LogCleared);
        assert_eq!(counts(card), (1, 0, Some(500)));
        assert_eq!(card.unread, vec!["Security".to_string()]);
        assert!(card.clipped);
        assert_eq!(card.range, Some((400, 1000)));
        let cases = [
            (true, false, None),
            (false, true, None),
            (false, false, Some(5)),
        ];
        for (more, cancelled, stopped) in cases {
            let code = Outcome {
                more,
                cancelled,
                stopped,
                count: 0,
            };
            let stopped = event("System", S, 7031, Level::Error, None, 600, "Spooler");
            let reads = vec![
                empty("Security"),
                read("System", vec![stopped], code, Some(0)),
                empty("Application"),
            ];
            let summary = summarize(&reads, (Some(100), 1000));
            let card = card_for(&summary, Topic::ServiceStopped);
            assert!(is_partial(&code) && card.partial && card.incomplete());
            assert_eq!(card.range, Some((600, 1000)));
        }
        let events = vec![
            event("System", S, 7031, Level::Error, None, 200, "Spooler"),
            event("System", S, 7031, Level::Error, None, 300, "Spooler"),
            event("System", S, 7034, Level::Warning, None, 250, "W32Time"),
            event("System", S, 7031, Level::Error, None, 100, ""),
        ];
        let reads = vec![
            empty("Security"),
            read("System", events, out(4), Some(0)),
            empty("Application"),
        ];
        let summary = summarize(&reads, (Some(0), 1000));
        let card = card_for(&summary, Topic::ServiceStopped);
        assert_eq!(counts(card), (4, 2, Some(300)));
        let reads = vec![
            read("Security", vec![], out(0), Some(500)),
            empty("System"),
            empty("Application"),
        ];
        let summary = summarize(&reads, (Some(100), 1000));
        assert!(summary.retention.short);
        assert!(card_for(&summary, Topic::LogonFailed).clipped);
        assert_eq!(
            card_for(&summary, Topic::LogonFailed).range,
            Some((500, 1000))
        );
        assert!(!summarize(&reads, (None, 1000)).retention.short);
    }

    #[test]
    fn security_events_show_only_their_name_and_other_events_add_the_subject() {
        assert_eq!(recent_text("Security", "name", Some("account")), "name");
        assert_eq!(recent_text("security", "name", Some("account")), "name");
        assert_eq!(
            recent_text("System", "name", Some("Spooler")),
            "name · Spooler"
        );
        assert_eq!(recent_text("System", "name", None), "name");
    }

    #[test]
    fn retention_marks_only_channels_shorter_than_the_chosen_period() {
        let reads = vec![
            read("Security", vec![], out(0), Some(500)),
            read("System", vec![], out(0), Some(50)),
            read("Application", vec![], out(0), Some(100)),
        ];
        let summary = summarize(&reads, (Some(100), 1000));
        assert!(summary.retention.short);
        let rows = summary.retention.channels.as_slice();
        assert!(matches!(rows, [(_, _, true), (_, _, false), (_, _, false)]));
        let all = summarize(&reads, (None, 1000));
        assert!(!all.retention.short);
        assert!(all.retention.channels.iter().all(|(_, _, short)| !*short));
    }

    #[test]
    fn zero_audit_cards_offer_a_policy_hint_only_for_logon_failures_and_lockouts() {
        let none = Ok(Counts {
            count: 0,
            subjects: 0,
            last: None,
        });
        let some = Ok(Counts {
            count: 1,
            subjects: 1,
            last: Some(5),
        });
        let hint = |topic, value: &Result<Counts, Failure>| zero_hint(topic, value);
        assert!(hint(Topic::LogonFailed, &none).is_some());
        assert!(hint(Topic::LockedOut, &none).is_some());
        assert_ne!(
            hint(Topic::LogonFailed, &none),
            hint(Topic::LockedOut, &none)
        );
        assert_eq!(hint(Topic::LogCleared, &none), None);
        assert_eq!(hint(Topic::LogonFailed, &some), None);
        assert_eq!(hint(Topic::LockedOut, &Err(Failure::Denied)), None);
    }

    #[test]
    fn card_conditions_admit_every_event_of_their_topic() {
        let entries: [(&str, &str, u16, Ev); 13] = [
            (
                "Security",
                A,
                4625,
                (Level::Information, Some(Audit::Failure), 100, ""),
            ),
            (
                "Security",
                A,
                4771,
                (Level::Information, Some(Audit::Failure), 100, ""),
            ),
            (
                "Security",
                A,
                4776,
                (Level::Information, Some(Audit::Failure), 100, ""),
            ),
            (
                "Security",
                A,
                4740,
                (Level::Information, Some(Audit::Success), 100, ""),
            ),
            (
                "Security",
                E,
                1102,
                (Level::Information, Some(Audit::Success), 100, ""),
            ),
            ("System", E, 104, (Level::Information, None, 100, "")),
            ("System", S, 7031, (Level::Error, None, 100, "Spooler")),
            ("System", S, 7034, (Level::Error, None, 100, "Spooler")),
            (
                "System",
                S,
                7045,
                (Level::Information, None, 100, "NewService"),
            ),
            (
                "Application",
                "Application Error",
                1000,
                (Level::Error, None, 100, "a"),
            ),
            (
                "Application",
                "Application Hang",
                1002,
                (Level::Warning, None, 100, "a"),
            ),
            (
                "System",
                "Microsoft-Windows-Kernel-Power",
                41,
                (Level::Critical, None, 100, ""),
            ),
            ("System", "EventLog", 6008, (Level::Error, None, 100, "")),
        ];
        let mut events = Vec::new();
        for (c, p, id, (lv, au, t, d)) in entries {
            events.push(event(c, p, id, lv, au, t, d));
        }
        for topic in known::TOPICS {
            let (channels, conditions) = topic_conditions(topic);
            let mut topic_events = Vec::new();
            for e in &events {
                if known::topic(e) == Some(topic) {
                    topic_events.push(e.clone());
                }
            }
            assert!(!topic_events.is_empty(), "{topic:?}");
            assert!(
                topic_events
                    .iter()
                    .all(|e| { channels.iter().any(|c| c.as_str() == e.channel.as_ref()) })
            );
            let shown = model::shown(
                &topic_events,
                &conditions,
                (Some(0), 1000),
                None,
                |n| n.to_lowercase(),
                &std::collections::HashSet::new(),
                model::Sort::for_all(),
            );
            assert_eq!(shown.rows.len(), topic_events.len(), "{topic:?}");
        }
    }
}
