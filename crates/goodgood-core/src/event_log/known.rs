//! The events GoodGood explains in its own words, and the codes in them.
//!
//! Every event is told by its channel, provider and ID together. The sources
//! are Microsoft's public descriptions of these events.

use super::{Audit, Event, Filter};

const AUDITING: &str = "Microsoft-Windows-Security-Auditing";
const EVENTLOG: &str = "Microsoft-Windows-Eventlog";
const SERVICES: &str = "Service Control Manager";

/// A topic of the key events, in the order they are shown.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Topic {
    LogonFailed,
    LockedOut,
    LogCleared,
    ServiceStopped,
    ServiceInstalled,
    AppFailed,
    Restarted,
}

pub const TOPICS: [Topic; 7] = [
    Topic::LogonFailed,
    Topic::LockedOut,
    Topic::LogCleared,
    Topic::ServiceStopped,
    Topic::ServiceInstalled,
    Topic::AppFailed,
    Topic::Restarted,
];

impl Topic {
    /// The name of its texts and of its place in a command line.
    pub fn key(self) -> &'static str {
        match self {
            Topic::LogonFailed => "logonFailed",
            Topic::LockedOut => "lockedOut",
            Topic::LogCleared => "logCleared",
            Topic::ServiceStopped => "serviceStopped",
            Topic::ServiceInstalled => "serviceInstalled",
            Topic::AppFailed => "appFailed",
            Topic::Restarted => "restarted",
        }
    }
}

/// One explained event: where it is written, its texts' key, its topic and
/// which of its values names what it is about.
struct Entry {
    channel: &'static str,
    provider: &'static str,
    id: u16,
    key: &'static str,
    topic: Topic,
    subject: Option<usize>,
}

const fn entry(
    channel: &'static str,
    provider: &'static str,
    id: u16,
    key: &'static str,
    topic: Topic,
    subject: Option<usize>,
) -> Entry {
    Entry {
        channel,
        provider,
        id,
        key,
        topic,
        subject,
    }
}

const ENTRIES: [Entry; 13] = [
    entry("Security", AUDITING, 4625, "4625", Topic::LogonFailed, None),
    // Kerberos and NTLM, which a domain controller writes for its domain.
    entry("Security", AUDITING, 4771, "4771", Topic::LogonFailed, None),
    entry("Security", AUDITING, 4776, "4776", Topic::LogonFailed, None),
    entry("Security", AUDITING, 4740, "4740", Topic::LockedOut, None),
    entry("Security", EVENTLOG, 1102, "1102", Topic::LogCleared, None),
    entry("System", EVENTLOG, 104, "104", Topic::LogCleared, None),
    entry(
        "System",
        SERVICES,
        7031,
        "7031",
        Topic::ServiceStopped,
        Some(0),
    ),
    entry(
        "System",
        SERVICES,
        7034,
        "7034",
        Topic::ServiceStopped,
        Some(0),
    ),
    entry(
        "System",
        SERVICES,
        7045,
        "7045",
        Topic::ServiceInstalled,
        Some(0),
    ),
    entry(
        "Application",
        "Application Error",
        1000,
        "1000",
        Topic::AppFailed,
        Some(0),
    ),
    entry(
        "Application",
        "Application Hang",
        1002,
        "1002",
        Topic::AppFailed,
        Some(0),
    ),
    entry(
        "System",
        "Microsoft-Windows-Kernel-Power",
        41,
        "41",
        Topic::Restarted,
        None,
    ),
    entry("System", "EventLog", 6008, "6008", Topic::Restarted, None),
];

fn find(event: &Event) -> Option<&'static Entry> {
    ENTRIES.iter().find(|entry| {
        entry.id == event.id
            && *entry.provider == *event.provider
            && *entry.channel == *event.channel
            // 4776 is written for every check of a password, failed or not.
            && (entry.id != 4776 || event.audit == Some(Audit::Failure))
    })
}

/// The key of the event's own texts (`logs.event.<key>`).
pub fn key(event: &Event) -> Option<&'static str> {
    find(event).map(|entry| entry.key)
}

pub fn topic(event: &Event) -> Option<Topic> {
    find(event).map(|entry| entry.topic)
}

/// The value at `index` of an event's kept data; `None` when empty.
pub fn value(event: &Event, index: usize) -> Option<&str> {
    event
        .data
        .split('\n')
        .nth(index)
        .map(str::trim)
        .filter(|value| !value.is_empty())
}

/// The service or program an event is about.
pub fn subject(event: &Event) -> Option<&str> {
    value(event, find(event)?.subject?)
}

/// The channels with key events, and what to ask each for.
pub fn queries(from: Option<i64>, to: Option<i64>) -> Vec<(&'static str, Filter)> {
    ["Security", "System", "Application"]
        .into_iter()
        .map(|channel| {
            let mut filter = Filter {
                from,
                to,
                ..Filter::default()
            };
            for entry in ENTRIES.iter().filter(|entry| entry.channel == channel) {
                filter.ids.push((entry.id, entry.id));
                if !filter.providers.iter().any(|name| name == entry.provider) {
                    filter.providers.push(entry.provider.into());
                }
            }
            (channel, filter)
        })
        .collect()
}

/// Why a logon failed: the name of a text, from the codes of event 4625.
/// `SubStatus` is the exact reason unless it is zero.
pub fn logon_reason(status: u32, sub_status: u32) -> Option<&'static str> {
    let code = if sub_status != 0 { sub_status } else { status };
    Some(match code {
        0xC000_0064 => "noUser",
        0xC000_006A => "badPassword",
        0xC000_006D => "badLogon",
        0xC000_006E => "restricted",
        0xC000_006F => "hours",
        0xC000_0070 => "workstation",
        0xC000_0071 => "passwordExpired",
        0xC000_0072 => "disabled",
        0xC000_0133 => "clock",
        0xC000_015B => "notGranted",
        0xC000_0193 => "accountExpired",
        0xC000_0224 => "mustChange",
        0xC000_0234 => "locked",
        0xC000_005E => "noServer",
        _ => return None,
    })
}

/// Why Kerberos refused, from the failure code of event 4771.
pub fn kerberos_reason(code: u32) -> Option<&'static str> {
    Some(match code {
        0x6 => "noUser",
        0x12 => "revoked",
        0x17 => "passwordExpired",
        0x18 => "badPassword",
        0x25 => "clock",
        _ => return None,
    })
}

/// How someone logged on: the name of a text, from `LogonType`.
pub fn logon_type(value: u32) -> Option<&'static str> {
    Some(match value {
        2 => "interactive",
        3 => "network",
        4 => "batch",
        5 => "service",
        7 => "unlock",
        8 => "clearText",
        9 => "newCredentials",
        10 => "remote",
        11 => "cached",
        _ => return None,
    })
}

/// What stopped a program, from the exception code of event 1000. Windows'
/// own text for these is about a debugger's addresses.
pub fn exception(code: u32) -> Option<&'static str> {
    Some(match code {
        0xC000_0005 => "access",
        0xC000_00FD => "stack",
        0xC000_0374 => "heap",
        0xC000_0409 => "failFast",
        0xC000_001D => "instruction",
        0xC000_0094 => "divide",
        0xC000_0135 => "missingDll",
        0xE043_4352 => "dotnet",
        0x8000_0003 => "breakpoint",
        _ => return None,
    })
}

/// Windows Update errors Windows has no message text for.
pub fn update_error(code: u32) -> Option<&'static str> {
    Some(match code {
        0x8024_0022 => "allFailed",
        0x8024_001E => "serviceStopped",
        0x8024_000B => "cancelled",
        0x8024_0017 => "notApplicable",
        0x8024_2006 => "metadata",
        0x8024_401C => "timeout",
        0x8024_4022 => "unavailable",
        0x8024_402C => "nameResolution",
        0x8024_200D => "again",
        _ => return None,
    })
}

/// An event about `subject`, as tests of other modules need it.
#[cfg(test)]
pub(crate) fn sample(channel: &str, provider: &str, id: u16, data: &str) -> Event {
    Event {
        record: 1,
        time: 1_000,
        id,
        level: super::Level::Error,
        audit: None,
        channel: channel.into(),
        provider: provider.into(),
        data: data.into(),
        file: None,
    }
}

#[cfg(test)]
mod tests {
    use super::{Topic, key, logon_reason, queries, sample, subject, topic, value};
    use crate::event_log::{Audit, filter::xpath};

    #[test]
    fn an_id_alone_does_not_make_an_event_known() {
        let crash = sample("Application", "Application Error", 1000, "report.exe\n1.0");
        assert_eq!(
            (key(&crash), topic(&crash)),
            (Some("1000"), Some(Topic::AppFailed))
        );
        assert_eq!(subject(&crash), Some("report.exe"));
        let other = sample("Application", "Some Service", 1000, "report.exe");
        assert_eq!((key(&other), subject(&other)), (None, None));
        let elsewhere = sample("Setup", "Application Error", 1000, "report.exe");
        assert_eq!(key(&elsewhere), None);
    }

    #[test]
    fn a_password_check_counts_only_when_it_failed() {
        let mut check = sample("Security", super::AUDITING, 4776, "");
        check.audit = Some(Audit::Success);
        assert_eq!(topic(&check), None);
        check.audit = Some(Audit::Failure);
        assert_eq!(topic(&check), Some(Topic::LogonFailed));
    }

    #[test]
    fn values_keep_their_places_when_some_are_empty() {
        let event = sample("System", "x", 1, "\n\nthird\n ");
        assert_eq!((value(&event, 0), value(&event, 2)), (None, Some("third")));
        assert_eq!((value(&event, 3), value(&event, 9)), (None, None));
    }

    #[test]
    fn the_exact_reason_comes_from_the_sub_status() {
        assert_eq!(logon_reason(0xC000_006D, 0xC000_006A), Some("badPassword"));
        assert_eq!(logon_reason(0xC000_0234, 0), Some("locked"));
        assert_eq!(logon_reason(0xC000_9999, 0), None);
    }

    #[test]
    fn the_queries_fit_what_windows_accepts() {
        for (channel, filter) in queries(Some(0), Some(1)) {
            assert!(!filter.ids.is_empty(), "{channel}");
            xpath(&filter).unwrap();
        }
    }
}
