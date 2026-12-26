//! Event and group tables as CSV.

use super::list::{self, Group};
use super::{Audit, Event, detail::visible, known};
use crate::audit::report::push_row;

/// Whose texts the table uses: the shown text for a key such as "logEvents.name.7031".
pub type Text<'a> = &'a dyn Fn(&str) -> String;
/// How a time is written, given Unix milliseconds.
pub type Time<'a> = &'a dyn Fn(i64) -> String;

const EVENT_COLUMNS: [&str; 8] = [
    "time", "level", "channel", "source", "id", "record", "name", "subject",
];
const GROUP_COLUMNS: [&str; 9] = [
    "level", "channel", "source", "id", "name", "subject", "count", "first", "last",
];

/// One row per event at the given places, skipping places out of range.
pub fn events(events: &[Event], rows: &[usize], text: Text, time: Time) -> String {
    let mut out = table(&EVENT_COLUMNS);
    for &index in rows {
        let Some(event) = events.get(index) else {
            continue;
        };
        let subject = subject(event.channel.as_ref(), known::subject(event));
        let name = name(known::key(event), text);
        push_row(
            &mut out,
            &[
                time(event.time),
                text(&format!("logs.level.{}", list::kind(event))),
                visible(&event.channel).into_owned(),
                visible(&event.provider).into_owned(),
                event.id.to_string(),
                event.record.to_string(),
                name,
                subject,
            ],
        );
    }
    out
}

/// One row per group, skipping groups whose newest event is out of range.
pub fn groups(events: &[Event], groups: &[Group], text: Text, time: Time) -> String {
    let mut out = table(&GROUP_COLUMNS);
    for group in groups {
        let Some(newest) = events.get(group.newest) else {
            continue;
        };
        let level = match group.rank {
            0 => "critical",
            1 if newest.audit == Some(Audit::Failure) => "failure",
            1 => "error",
            2 => "warning",
            3 => "information",
            _ => "verbose",
        };
        let subject = subject(group.channel.as_ref(), group.subject.as_deref());
        let name = name(known::key(newest), text);
        push_row(
            &mut out,
            &[
                text(&format!("logs.level.{level}")),
                visible(&group.channel).into_owned(),
                visible(&group.provider).into_owned(),
                group.id.to_string(),
                name,
                subject,
                group.count.to_string(),
                time(group.first),
                time(group.last),
            ],
        );
    }
    out
}

fn subject(channel: &str, subject: Option<&str>) -> String {
    if channel.eq_ignore_ascii_case("Security") {
        return String::new();
    }
    subject
        .map(|text| visible(text).into_owned())
        .unwrap_or_default()
}

fn name(key: Option<&str>, text: Text) -> String {
    key.map(|key| text(&format!("logEvents.name.{key}")))
        .unwrap_or_default()
}

fn table(columns: &[&str]) -> String {
    let mut out = String::from("\u{feff}");
    let headers = columns
        .iter()
        .map(|column| (*column).to_owned())
        .collect::<Vec<_>>();
    push_row(&mut out, &headers);
    out
}
#[cfg(test)]
mod tests {
    use super::{events as csv_events, groups as csv_groups};
    use crate::event_log::known::sample;
    use crate::event_log::list::{Group, TREND};
    use crate::event_log::{Audit, Event, Level};
    const AUDITING: &str = "Microsoft-Windows-Security-Auditing";

    fn text(key: &str) -> String {
        key.to_owned()
    }
    fn time(at: i64) -> String {
        at.to_string()
    }
    fn service(data: &str, at: i64) -> Event {
        Event {
            record: 7,
            time: at,
            ..sample("System", "Service Control Manager", 7031, data)
        }
    }

    fn group(newest: usize, rank: u8, subject: Option<&str>) -> Group {
        Group {
            channel: "System".into(),
            provider: "Service Control Manager".into(),
            id: 7031,
            subject: subject.map(Into::into),
            newest,
            rank,
            count: 2,
            first: 1,
            last: 20,
            trend: [0; TREND],
        }
    }

    #[test]
    fn the_table_has_english_headers_and_one_row_per_event() {
        let events = [service("Spooler", 10), service("Update", 20)];
        let out = csv_events(&events, &[0, 1], &text, &time);
        let lines: Vec<_> = out.split("\r\n").collect();
        assert_eq!(lines.len(), 4);
        assert_eq!(
            lines[0],
            "\u{feff}\"time\",\"level\",\"channel\",\"source\",\"id\",\"record\",\"name\",\"subject\""
        );
        assert_eq!(
            lines[1],
            "\"10\",\"logs.level.error\",\"System\",\"Service Control Manager\",\"7031\",\"7\",\"logEvents.name.7031\",\"Spooler\""
        );
        assert!(lines[2].contains("\"Update\""));
    }
    #[test]
    fn a_formula_in_a_name_is_kept_as_text() {
        let crash = Event {
            time: 5,
            ..sample("Application", "Application Error", 1000, "=1+1")
        };
        let out = csv_events(&[crash], &[0], &text, &time);
        assert!(out.contains("\"'=1+1\""));
    }
    #[test]
    fn only_the_subject_of_the_data_is_kept() {
        let events = [service("Spooler\nCORP\\alice\n192.168.0.5\ncmd.exe /c", 1)];
        let out = csv_events(&events, &[0], &text, &time);
        assert!(out.contains("\"Spooler\""));
        for hidden in ["alice", "CORP", "192.168", "cmd.exe"] {
            assert!(!out.contains(hidden), "{hidden}");
        }
    }
    #[test]
    fn a_security_event_never_shows_a_subject() {
        let event = Event {
            time: 1,
            level: Level::Information,
            audit: Some(Audit::Failure),
            ..sample("Security", AUDITING, 4625, "alice")
        };
        let out = csv_events(&[event], &[0], &text, &time);
        assert!(out.ends_with(",\"logEvents.name.4625\",\"\"\r\n"));
        assert!(!out.contains("alice"));
        let mut secured = group(0, 0, Some("alice"));
        secured.channel = "Security".into();
        let groups = csv_groups(&[service("x", 1)], &[secured], &text, &time);
        assert!(groups.ends_with(",\"\",\"2\",\"1\",\"20\"\r\n"));
        assert!(!groups.contains("alice"));
    }
    #[test]
    fn a_lowercase_security_channel_never_shows_a_subject() {
        let event = Event {
            time: 1,
            level: Level::Information,
            audit: Some(Audit::Failure),
            ..sample("security", AUDITING, 4625, "alice")
        };
        let out = csv_events(&[event], &[0], &text, &time);
        assert!(out.ends_with(",\"4625\",\"1\",\"\",\"\"\r\n"));
        assert!(!out.contains("alice"));
        let mut secured = group(0, 0, Some("alice"));
        secured.channel = "security".into();
        let groups = csv_groups(&[service("x", 1)], &[secured], &text, &time);
        assert!(groups.ends_with(",\"\",\"2\",\"1\",\"20\"\r\n"));
        assert!(!groups.contains("alice"));
    }
    #[test]
    fn places_out_of_range_are_skipped() {
        let events = [service("Spooler", 1)];
        let out = csv_events(&events, &[3, 0, 9], &text, &time);
        assert_eq!(out.matches("\r\n").count(), 2);
        assert!(out.contains("Spooler"));
        let empty = csv_events(&[], &[0, 1], &text, &time);
        assert_eq!(empty.matches("\r\n").count(), 1);
        let groups = csv_groups(&events, &[group(5, 2, None)], &text, &time);
        assert_eq!(groups.matches("\r\n").count(), 1);
        let empty = csv_groups(&events, &[], &text, &time);
        assert_eq!(empty.matches("\r\n").count(), 1);
    }
    #[test]
    fn a_group_level_comes_from_rank_and_newest_audit() {
        let events = [
            service("x", 1),
            Event {
                audit: Some(Audit::Failure),
                ..service("y", 2)
            },
        ];
        let out = csv_groups(
            &events,
            &[
                group(0, 0, None),
                group(0, 1, None),
                group(1, 1, None),
                group(0, 2, None),
                group(0, 3, None),
                group(0, 4, None),
            ],
            &text,
            &time,
        );
        let lines: Vec<_> = out.split("\r\n").collect();
        assert_eq!(
            lines[0],
            "\u{feff}\"level\",\"channel\",\"source\",\"id\",\"name\",\"subject\",\"count\",\"first\",\"last\""
        );
        assert_eq!(lines.len(), 8);
        let levels: Vec<_> = lines[1..7]
            .iter()
            .map(|line| line.split(',').next().unwrap_or_default())
            .collect();
        assert_eq!(
            levels,
            [
                "\"logs.level.critical\"",
                "\"logs.level.error\"",
                "\"logs.level.failure\"",
                "\"logs.level.warning\"",
                "\"logs.level.information\"",
                "\"logs.level.verbose\"",
            ]
        );
    }
}
