//! What the logs page shows when it is opened from another page.

use super::Event;

const AUDITING: &str = "Microsoft-Windows-Security-Auditing";
const EVENTLOG: &str = "Microsoft-Windows-Eventlog";
const SERVICES: &str = "Service Control Manager";

/// What the logs page shows when it is opened from another page.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Related {
    pub channels: Vec<&'static str>,
    pub ids: Vec<(u32, u32)>,
    pub providers: Vec<&'static str>,
    /// Compared with one whole line of the event's data, ignoring case.
    pub subject: Option<String>,
}

fn named(name: &str) -> Option<&str> {
    let name = name.trim();
    (!name.is_empty()).then_some(name)
}

/// `display` is the name Event Log writes for a service.
pub fn service(display: &str) -> Option<Related> {
    let subject = named(display)?;
    Some(Related {
        channels: vec!["System"],
        ids: vec![(7000, 7046)],
        providers: vec![SERVICES],
        subject: Some(subject.to_owned()),
    })
}

/// `image` is a file name such as `app.exe`.
pub fn process(image: &str) -> Option<Related> {
    let path = named(image)?;
    let file = named(path.rsplit(['/', '\\']).next().unwrap_or_default())?;
    Some(Related {
        channels: vec!["Application"],
        ids: vec![(1000, 1000), (1002, 1002)],
        providers: vec!["Application Error", "Application Hang"],
        subject: Some(file.to_owned()),
    })
}

/// None for an item that no log answers.
pub fn audit(item: &str) -> Option<Related> {
    let item = item.trim();
    if item.eq_ignore_ascii_case("W-04") {
        return Some(Related {
            channels: vec!["Security"],
            ids: vec![(4625, 4625), (4740, 4740), (4771, 4771), (4776, 4776)],
            providers: vec![AUDITING],
            subject: None,
        });
    }
    if item.eq_ignore_ascii_case("W-40") {
        return Some(Related {
            channels: vec!["Security"],
            ids: vec![(1102, 1102), (4719, 4719)],
            providers: vec![EVENTLOG, AUDITING],
            subject: None,
        });
    }
    if item.eq_ignore_ascii_case("W-42") {
        return Some(Related {
            channels: vec!["System", "Security"],
            ids: vec![(104, 104), (1102, 1102)],
            providers: vec![EVENTLOG],
            subject: None,
        });
    }
    None
}

impl Related {
    pub fn admits(&self, event: &Event) -> bool {
        if !self.channels.is_empty()
            && !self
                .channels
                .iter()
                .any(|c| c.eq_ignore_ascii_case(event.channel.as_ref()))
        {
            return false;
        }
        if !self.ids.is_empty()
            && !self
                .ids
                .iter()
                .any(|(a, b)| (*a..=*b).contains(&u32::from(event.id)))
        {
            return false;
        }
        if !self.providers.is_empty()
            && !self.providers.iter().any(|p| *p == event.provider.as_ref())
        {
            return false;
        }
        match &self.subject {
            None => true,
            Some(subject) => {
                let want = subject.to_lowercase();
                event
                    .data
                    .split('\n')
                    .any(|line| line.trim().to_lowercase() == want)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{audit, process, service};
    use crate::event_log::known::sample;

    const SERVICES: &str = "Service Control Manager";
    const AUDITING: &str = "Microsoft-Windows-Security-Auditing";
    const EVENTLOG: &str = "Microsoft-Windows-Eventlog";

    #[test]
    fn a_service_name_matches_a_whole_line_only() {
        let related = service("Print").unwrap();
        let exact = sample("System", SERVICES, 7031, "Print");
        let partial = sample("System", SERVICES, 7031, "Print Spooler");
        assert!(related.admits(&exact));
        assert!(!related.admits(&partial));
        assert!(related.admits(&sample("System", SERVICES, 7031, "more\nPrint")));
        assert!(related.admits(&sample("system", SERVICES, 7031, "PRINT")));
        for id in [7000, 7031, 7046] {
            assert!(
                related.admits(&sample("System", SERVICES, id, "Print")),
                "{id}"
            );
        }
        assert!(!related.admits(&sample("System", SERVICES, 6999, "Print")));
        assert!(!related.admits(&sample("System", SERVICES, 7047, "Print")));
    }

    #[test]
    fn a_process_keeps_only_the_file_name() {
        for path in [
            "app.exe",
            r"C:\Apps\app.exe",
            "C:/Apps/app.exe",
            "  C:\\Apps\\app.exe \n",
        ] {
            let related = process(path).unwrap();
            assert_eq!(related.subject.as_deref(), Some("app.exe"), "{path}");
        }
        let related = process(r"C:\Apps\app.exe").unwrap();
        let crash = sample("Application", "Application Error", 1000, "app.exe\n1.0");
        let hang = sample("Application", "Application Hang", 1002, "APP.EXE");
        assert!(related.admits(&crash));
        assert!(related.admits(&hang));
        assert!(!related.admits(&sample("Application", "Application Error", 999, "app.exe")));
    }

    #[test]
    fn empty_names_have_no_related_logs() {
        for name in ["", "   ", "\t\n"] {
            assert_eq!(service(name), None, "{name:?}");
            assert_eq!(process(name), None, "{name:?}");
        }
        assert_eq!(process(r"C:\Apps\"), None);
        assert_eq!(audit(""), None);
        assert_eq!(audit("W-99"), None);
    }

    #[test]
    fn the_provider_and_channel_join_the_id() {
        let service = service("Spooler").unwrap();
        assert!(service.admits(&sample("System", SERVICES, 7031, "Spooler")));
        assert!(!service.admits(&sample("System", "Other", 7031, "Spooler")));
        assert!(!service.admits(&sample("Application", SERVICES, 7031, "Spooler")));

        let crash = process("app.exe").unwrap();
        let error = sample("Application", "Application Error", 1000, "app.exe");
        assert!(crash.admits(&error));
        assert!(!crash.admits(&sample("Application", "Other", 1000, "app.exe")));
        assert!(!crash.admits(&sample("System", "Application Error", 1000, "app.exe")));
        assert!(!crash.admits(&sample("Application", "Application Hang", 1001, "app.exe")));
    }

    #[test]
    fn each_audit_item_matches_its_own_events() {
        let w04 = audit("W-04").unwrap();
        for id in [4625, 4740, 4771, 4776] {
            assert!(w04.admits(&sample("Security", AUDITING, id, "")), "{id}");
        }
        assert!(!w04.admits(&sample("Security", EVENTLOG, 4625, "")));
        assert_eq!(w04.subject, None);

        let w40 = audit("W-40").unwrap();
        assert!(w40.admits(&sample("Security", EVENTLOG, 1102, "")));
        assert!(w40.admits(&sample("Security", AUDITING, 4719, "")));
        assert!(!w40.admits(&sample("Security", "Other", 1102, "")));
        assert!(!w40.admits(&sample("Security", "Other", 4719, "")));
        assert!(!w40.admits(&sample("System", EVENTLOG, 1102, "")));

        let w42 = audit("W-42").unwrap();
        assert!(w42.admits(&sample("System", EVENTLOG, 104, "")));
        assert!(w42.admits(&sample("Security", EVENTLOG, 1102, "")));
        assert!(!w42.admits(&sample("Application", EVENTLOG, 104, "")));
        assert!(!w42.admits(&sample("Application", EVENTLOG, 1102, "")));
        assert!(!w42.admits(&sample("System", AUDITING, 104, "")));
        assert!(!w42.admits(&sample("Security", EVENTLOG, 4625, "")));
        assert!(audit("w-42").is_some());
    }
}
