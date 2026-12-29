//! System state snapshots and their differences: added, removed and changed
//! processes, services and drivers, startup entries and listening ports.
//!
//! A snapshot stores only what the comparison needs. Account names, command
//! lines and service paths are left out by default, so a saved file does not
//! carry them.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::connections::Connection;
use crate::process::ProcessRow;
use crate::services::ServiceInfo;
use crate::startup::StartupItem;

/// Current snapshot file format.
pub const VERSION: u32 = 1;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProcessEntry {
    pub name: String,
    /// Image path; the process identity in a snapshot. Empty when unreadable.
    pub path: String,
    pub description: Option<String>,
    pub company: Option<String>,
}

impl ProcessEntry {
    fn key(&self) -> String {
        if self.path.is_empty() {
            format!("name:{}", self.name.to_lowercase())
        } else {
            self.path.to_lowercase()
        }
    }

    fn summary(&self) -> String {
        match &self.description {
            Some(description) if !description.trim().is_empty() => {
                format!("{} · {}", self.name, description)
            }
            _ => self.name.clone(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ServiceEntry {
    pub name: String,
    pub display_name: String,
    /// `service` | `kernelDriver` | `fileSystemDriver`.
    pub kind: String,
    pub state: String,
    pub start_type: Option<String>,
}

impl ServiceEntry {
    fn key(&self) -> String {
        self.name.to_lowercase()
    }

    fn summary(&self) -> String {
        let start = self.start_type.as_deref().unwrap_or("");
        format!("{} · {} · {}", self.kind, self.state, start)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StartupEntry {
    pub id: String,
    pub name: String,
    pub location: String,
    pub enabled: bool,
}

impl StartupEntry {
    fn key(&self) -> String {
        if self.id.is_empty() {
            format!("{}|{}", self.location, self.name).to_lowercase()
        } else {
            self.id.to_lowercase()
        }
    }

    fn summary(&self) -> String {
        format!(
            "{} · {}",
            self.location,
            if self.enabled { "enabled" } else { "disabled" }
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PortEntry {
    pub protocol: String,
    pub address: String,
    pub port: u16,
    pub state: Option<String>,
    pub direction: String,
    /// Owning executable path, or its name when the path was unreadable.
    pub owner: String,
}

impl PortEntry {
    fn key(&self) -> String {
        format!(
            "{}|{}|{}",
            self.protocol.to_lowercase(),
            self.address.to_lowercase(),
            self.port
        )
    }

    fn summary(&self) -> String {
        let state = self.state.as_deref().unwrap_or(&self.direction);
        if self.owner.is_empty() {
            state.to_owned()
        } else {
            format!("{state} · {}", self.owner)
        }
    }
}

/// A captured state of the machine.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SystemSnapshot {
    pub version: u32,
    /// Unix milliseconds when it was captured.
    pub captured_at: u64,
    #[serde(default)]
    pub processes: Vec<ProcessEntry>,
    #[serde(default)]
    pub services: Vec<ServiceEntry>,
    #[serde(default)]
    pub startup: Vec<StartupEntry>,
    #[serde(default)]
    pub ports: Vec<PortEntry>,
}

impl SystemSnapshot {
    /// A snapshot from the collected lists, sorted by key and without
    /// duplicate entries. Only display and comparison fields are kept.
    pub fn from_sources(
        captured_at: u64,
        processes: &[ProcessRow],
        services: &[ServiceInfo],
        startup: &[StartupItem],
        connections: &[Connection],
    ) -> Self {
        let mut process_map: BTreeMap<String, ProcessEntry> = BTreeMap::new();
        let mut process_labels: BTreeMap<u32, String> = BTreeMap::new();
        for process in processes {
            let name = process.name.to_string();
            let path = process.path.as_deref().unwrap_or("").to_string();
            if process.pid != 0 {
                let label = if path.is_empty() {
                    name.clone()
                } else {
                    path.clone()
                };
                process_labels.insert(process.pid, label);
            }
            let entry = ProcessEntry {
                name,
                path,
                description: process
                    .description
                    .as_deref()
                    .filter(|value| !value.trim().is_empty())
                    .map(str::to_owned),
                company: process
                    .company
                    .as_deref()
                    .filter(|value| !value.trim().is_empty())
                    .map(str::to_owned),
            };
            let key = entry.key();
            // Several instances of one image are one entry; prefer the one
            // with metadata when only some instances could be queried.
            match process_map.get(&key) {
                Some(existing)
                    if (existing.description.is_some() || existing.company.is_some())
                        || (entry.description.is_none() && entry.company.is_none()) => {}
                _ => {
                    process_map.insert(key, entry);
                }
            }
        }
        let services = {
            let mut map: BTreeMap<String, ServiceEntry> = BTreeMap::new();
            for service in services {
                let entry = ServiceEntry {
                    name: service.name.clone(),
                    display_name: service.display_name.clone(),
                    kind: service.kind.to_owned(),
                    state: service.state.to_owned(),
                    start_type: service.start_type.map(str::to_owned),
                };
                map.entry(entry.key()).or_insert(entry);
            }
            map.into_values().collect()
        };
        let startup = {
            let mut map: BTreeMap<String, StartupEntry> = BTreeMap::new();
            for item in startup {
                let entry = StartupEntry {
                    id: item.id.clone(),
                    name: item.name.clone(),
                    location: item.location.to_owned(),
                    enabled: item.enabled,
                };
                map.entry(entry.key()).or_insert(entry);
            }
            map.into_values().collect()
        };
        let ports = {
            let mut map: BTreeMap<String, PortEntry> = BTreeMap::new();
            for connection in connections {
                let listening = connection.direction == "listen" || connection.direction == "bound";
                if !listening {
                    continue;
                }
                let owner = process_labels
                    .get(&connection.pid)
                    .filter(|path| !path.is_empty())
                    .cloned()
                    .unwrap_or_default();
                let entry = PortEntry {
                    protocol: connection.protocol.to_owned(),
                    address: connection.local_address.clone(),
                    port: connection.local_port,
                    state: connection.state.map(str::to_owned),
                    direction: connection.direction.to_owned(),
                    owner,
                };
                map.entry(entry.key()).or_insert(entry);
            }
            map.into_values().collect()
        };
        Self {
            version: VERSION,
            captured_at,
            processes: process_map.into_values().collect(),
            services,
            startup,
            ports,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Category {
    Processes,
    Services,
    Startup,
    Ports,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ChangeKind {
    Added,
    Removed,
    Changed,
}

/// One difference between a baseline and a current snapshot.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Change {
    pub kind: ChangeKind,
    pub category: Category,
    pub key: String,
    pub title: String,
    /// A short line describing the item (path, address or final state).
    pub detail: String,
    /// The search text that takes the matching page to this item.
    pub target: String,
    pub before: Option<String>,
    pub after: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Diff {
    pub changes: Vec<Change>,
}

impl Diff {
    pub fn count(&self, category: Category, kind: Option<ChangeKind>) -> usize {
        self.changes
            .iter()
            .filter(|change| {
                change.category == category && kind.is_none_or(|kind| change.kind == kind)
            })
            .count()
    }
}

#[allow(clippy::too_many_arguments)]
fn compare<T>(
    category: Category,
    before: &[T],
    after: &[T],
    key: fn(&T) -> String,
    title: fn(&T) -> String,
    detail: fn(&T) -> String,
    target: fn(&T, &str) -> String,
    summary: fn(&T) -> String,
    changes: &mut Vec<Change>,
) {
    let old: BTreeMap<String, &T> = before.iter().map(|item| (key(item), item)).collect();
    let new: BTreeMap<String, &T> = after.iter().map(|item| (key(item), item)).collect();
    for (key, entry) in &new {
        match old.get(key) {
            None => changes.push(Change {
                kind: ChangeKind::Added,
                category,
                key: key.clone(),
                title: title(entry),
                detail: detail(entry),
                target: target(entry, key),
                before: None,
                after: Some(summary(entry)),
            }),
            Some(previous) => {
                let before = summary(previous);
                let after = summary(entry);
                if before != after {
                    changes.push(Change {
                        kind: ChangeKind::Changed,
                        category,
                        key: key.clone(),
                        title: title(entry),
                        detail: detail(entry),
                        target: target(entry, key),
                        before: Some(before),
                        after: Some(after),
                    });
                }
            }
        }
    }
    for (key, entry) in &old {
        if !new.contains_key(key) {
            changes.push(Change {
                kind: ChangeKind::Removed,
                category,
                key: key.clone(),
                title: title(entry),
                detail: detail(entry),
                target: target(entry, key),
                before: Some(summary(entry)),
                after: None,
            });
        }
    }
}

/// Every entry that was added, removed or changed between the two snapshots.
pub fn diff(baseline: &SystemSnapshot, current: &SystemSnapshot) -> Diff {
    let mut changes = Vec::new();
    compare::<ProcessEntry>(
        Category::Processes,
        &baseline.processes,
        &current.processes,
        |entry| entry.key(),
        |entry| entry.name.clone(),
        |entry| entry.path.clone(),
        |entry, key| {
            if entry.path.is_empty() {
                entry.name.clone()
            } else {
                key.to_owned()
            }
        },
        |entry| entry.summary(),
        &mut changes,
    );
    compare::<ServiceEntry>(
        Category::Services,
        &baseline.services,
        &current.services,
        |entry| entry.key(),
        |entry| {
            if entry.display_name.trim().is_empty() {
                entry.name.clone()
            } else {
                entry.display_name.clone()
            }
        },
        |entry| entry.name.clone(),
        |entry, _| entry.name.clone(),
        |entry| entry.summary(),
        &mut changes,
    );
    compare::<StartupEntry>(
        Category::Startup,
        &baseline.startup,
        &current.startup,
        |entry| entry.key(),
        |entry| entry.name.clone(),
        |entry| entry.location.clone(),
        |entry, _| entry.name.clone(),
        |entry| entry.summary(),
        &mut changes,
    );
    compare::<PortEntry>(
        Category::Ports,
        &baseline.ports,
        &current.ports,
        |entry| entry.key(),
        |entry| {
            format!(
                "{} {}:{}",
                entry.protocol.to_uppercase(),
                entry.address,
                entry.port
            )
        },
        |entry| entry.address.clone(),
        |entry, _| entry.port.to_string(),
        |entry| entry.summary(),
        &mut changes,
    );
    Diff { changes }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn process(name: &str, path: &str, description: Option<&str>) -> ProcessRow {
        ProcessRow {
            pid: 10,
            name: name.into(),
            path: Some(path.into()),
            description: description.map(Into::into),
            ..ProcessRow::default()
        }
    }

    fn service(name: &str, state: &'static str, start: Option<&'static str>) -> ServiceInfo {
        ServiceInfo {
            name: name.into(),
            display_name: format!("{name} display"),
            kind: "service",
            description: None,
            state,
            start_type: start,
            pid: 0,
            path: None,
            account: None,
            can_stop: false,
            shared: false,
        }
    }

    fn startup(id: &str, name: &str, enabled: bool) -> StartupItem {
        StartupItem {
            id: id.into(),
            name: name.into(),
            entry: name.into(),
            command: "secret.exe --token".into(),
            path: None,
            location: "hkcuRun",
            triggers: Vec::new(),
            extra_actions: 0,
            machine: false,
            enabled,
            blocked: None,
            exists: true,
            publisher: None,
            description: None,
            icon: None,
            advanced: false,
            is_default: None,
        }
    }

    fn connection(
        protocol: &'static str,
        port: u16,
        pid: u32,
        direction: &'static str,
    ) -> Connection {
        Connection {
            protocol,
            ipv6: false,
            local_address: "0.0.0.0".into(),
            local_port: port,
            remote_address: None,
            remote_port: None,
            state: (protocol == "tcp").then_some("listen"),
            pid,
            direction,
            scope: "any",
            service: None,
        }
    }

    fn snapshot(
        processes: Vec<ProcessEntry>,
        services: Vec<ServiceEntry>,
        startup: Vec<StartupEntry>,
        ports: Vec<PortEntry>,
    ) -> SystemSnapshot {
        SystemSnapshot {
            version: VERSION,
            captured_at: 1,
            processes,
            services,
            startup,
            ports,
        }
    }

    #[test]
    fn capture_keeps_only_comparison_fields_and_deduplicates() {
        let mut first = process("app.exe", "C:/Apps/App.exe", None);
        first.pid = 10;
        let mut second = process("app.exe", "C:/Apps/App.exe", Some("App"));
        second.pid = 20;
        let capture = SystemSnapshot::from_sources(
            42,
            &[first, second],
            &[service("Spooler", "running", Some("auto"))],
            &[startup("hkcuRun|App", "App", true)],
            &[
                connection("tcp", 80, 10, "listen"),
                connection("udp", 53, 20, "bound"),
                connection("tcp", 50000, 10, "established"),
            ],
        );
        assert_eq!(capture.version, VERSION);
        assert_eq!(capture.captured_at, 42);
        assert_eq!(capture.processes.len(), 1);
        assert_eq!(
            capture.processes[0].description.as_deref(),
            Some("App"),
            "keeps metadata from another instance"
        );
        assert_eq!(capture.services.len(), 1);
        assert_eq!(capture.startup.len(), 1);
        assert_eq!(capture.ports.len(), 2);
        assert_eq!(capture.ports[0].owner, "C:/Apps/App.exe");
        let json = serde_json::to_string(&capture).unwrap();
        assert!(!json.contains("secret.exe"));
        assert!(!json.contains("account"));
        assert!(!json.contains("commandLine"));
        let read: SystemSnapshot = serde_json::from_str(&json).unwrap();
        assert_eq!(read, capture);
    }

    #[test]
    fn diff_reports_added_removed_and_changed_only() {
        let baseline = snapshot(
            vec![
                ProcessEntry {
                    name: "old.exe".into(),
                    path: "C:/old.exe".into(),
                    description: None,
                    company: None,
                },
                ProcessEntry {
                    name: "same.exe".into(),
                    path: "C:/same.exe".into(),
                    description: Some("Same".into()),
                    company: None,
                },
            ],
            vec![ServiceEntry {
                name: "Spooler".into(),
                display_name: "Print Spooler".into(),
                kind: "service".into(),
                state: "running".into(),
                start_type: Some("auto".into()),
            }],
            vec![StartupEntry {
                id: "hkcuRun|App".into(),
                name: "App".into(),
                location: "hkcuRun".into(),
                enabled: true,
            }],
            vec![PortEntry {
                protocol: "tcp".into(),
                address: "0.0.0.0".into(),
                port: 8080,
                state: Some("listen".into()),
                direction: "listen".into(),
                owner: "C:/old.exe".into(),
            }],
        );
        let current = snapshot(
            vec![
                ProcessEntry {
                    name: "same.exe".into(),
                    path: "C:/same.exe".into(),
                    description: Some("Same".into()),
                    company: None,
                },
                ProcessEntry {
                    name: "new.exe".into(),
                    path: "C:/new.exe".into(),
                    description: Some("New".into()),
                    company: None,
                },
            ],
            vec![ServiceEntry {
                name: "Spooler".into(),
                display_name: "Print Spooler".into(),
                kind: "service".into(),
                state: "stopped".into(),
                start_type: Some("auto".into()),
            }],
            vec![StartupEntry {
                id: "hkcuRun|App".into(),
                name: "App".into(),
                location: "hkcuRun".into(),
                enabled: false,
            }],
            vec![PortEntry {
                protocol: "tcp".into(),
                address: "0.0.0.0".into(),
                port: 8080,
                state: Some("listen".into()),
                direction: "listen".into(),
                owner: "C:/new.exe".into(),
            }],
        );
        let diff = diff(&baseline, &current);
        assert_eq!(diff.count(Category::Processes, None), 2);
        assert_eq!(diff.count(Category::Processes, Some(ChangeKind::Added)), 1);
        assert_eq!(
            diff.count(Category::Processes, Some(ChangeKind::Removed)),
            1
        );
        assert_eq!(diff.count(Category::Services, Some(ChangeKind::Changed)), 1);
        assert_eq!(diff.count(Category::Startup, Some(ChangeKind::Changed)), 1);
        assert_eq!(diff.count(Category::Ports, Some(ChangeKind::Changed)), 1);
        let port = diff
            .changes
            .iter()
            .find(|change| change.category == Category::Ports)
            .unwrap();
        assert_eq!(port.target, "8080");
        assert!(port.before.as_deref().unwrap().contains("C:/old.exe"));
        assert!(port.after.as_deref().unwrap().contains("C:/new.exe"));
        let added = diff
            .changes
            .iter()
            .find(|change| change.kind == ChangeKind::Added)
            .unwrap();
        assert_eq!(added.target, "c:/new.exe");
        assert!(added.before.is_none());
    }

    #[test]
    fn identical_snapshots_have_no_changes() {
        let entries = [service("Fax", "stopped", Some("manual"))];
        let a = SystemSnapshot::from_sources(1, &[], &entries, &[], &[]);
        let b = SystemSnapshot::from_sources(2, &[], &entries, &[], &[]);
        assert!(diff(&a, &b).changes.is_empty());
    }

    #[test]
    fn unsupported_versions_are_kept_for_the_caller_to_check() {
        let json = r#"{"version":99,"capturedAt":5,"processes":[]}"#;
        let snapshot: SystemSnapshot = serde_json::from_str(json).unwrap();
        assert_eq!(snapshot.version, 99);
        assert_eq!(snapshot.services.len(), 0);
    }
}
