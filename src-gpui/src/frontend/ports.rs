//! How the process table shows the sockets a process listens on
//! (`goodgood_core::connections::ListeningPort`).

use super::*;

/// One listening endpoint as a process row carries it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Entry {
    pub protocol: String,
    pub ipv6: bool,
    pub address: String,
    pub port: u16,
}

/// The listening endpoints of one process, as the snapshot serializes them.
pub(super) fn parse(value: &Value) -> Vec<Entry> {
    values(value)
        .iter()
        .filter_map(|entry| {
            let port = u16::try_from(entry["port"].as_u64()?).ok()?;
            let protocol = text(entry, "protocol");
            let address = text(entry, "address");
            (port != 0 && !protocol.is_empty()).then(|| Entry {
                protocol: protocol.to_owned(),
                ipv6: boolean(entry, "ipv6"),
                address: address.to_owned(),
                port,
            })
        })
        .collect()
}

/// The union of several processes' endpoints, sorted by port, protocol and
/// address, without duplicates. App groups use this so a port listened on by
/// two members appears once.
pub(super) fn union(members: &[Value]) -> Vec<Entry> {
    let mut entries: Vec<Entry> = Vec::new();
    for member in members {
        for entry in parse(&member["listeningPorts"]) {
            if !entries.contains(&entry) {
                entries.push(entry);
            }
        }
    }
    entries.sort_by(|a, b| {
        (a.port, &a.protocol, &a.address, a.ipv6).cmp(&(b.port, &b.protocol, &b.address, b.ipv6))
    });
    entries
}

/// The short summary the column shows: distinct ports in ascending order,
/// such as `3000, 8080`; None when no port is listening.
pub(super) fn summary(entries: &[Entry]) -> Option<String> {
    let mut ports: Vec<u16> = entries.iter().map(|entry| entry.port).collect();
    ports.sort_unstable();
    ports.dedup();
    (!ports.is_empty()).then(|| {
        ports
            .iter()
            .map(u16::to_string)
            .collect::<Vec<_>>()
            .join(", ")
    })
}

/// The ports a process value listens on, as the column shows them.
pub(super) fn summary_of_process(process: &Value) -> Option<String> {
    summary(&parse(&process["listeningPorts"]))
}

/// The hover text: every protocol and address, one per line.
pub(super) fn hint(entries: &[Entry]) -> Option<String> {
    (!entries.is_empty()).then(|| {
        entries
            .iter()
            .map(|entry| {
                let address = if entry.ipv6 {
                    format!("[{}]", entry.address)
                } else {
                    entry.address.clone()
                };
                format!(
                    "{} {address}:{}",
                    entry.protocol.to_ascii_uppercase(),
                    entry.port
                )
            })
            .collect::<Vec<_>>()
            .join("\n")
    })
}

#[cfg(test)]
mod tests {
    use super::{hint, parse, summary, union};
    use serde_json::json;

    fn row(entries: serde_json::Value) -> serde_json::Value {
        json!({"listeningPorts": entries})
    }

    #[test]
    fn summary_lists_distinct_ports_and_hint_keeps_protocols_and_addresses() {
        let process = row(json!([
            {"protocol":"tcp","ipv6":false,"address":"0.0.0.0","port":8080},
            {"protocol":"tcp","ipv6":true,"address":"::","port":3000},
            {"protocol":"udp","ipv6":false,"address":"127.0.0.1","port":3000},
            {"protocol":"tcp","ipv6":false,"address":"0.0.0.0","port":8080}
        ]));
        let entries = parse(&process["listeningPorts"]);
        assert_eq!(entries.len(), 4);
        assert_eq!(summary(&entries).as_deref(), Some("3000, 8080"));
        assert_eq!(
            hint(&entries).as_deref(),
            Some("TCP 0.0.0.0:8080\nTCP [::]:3000\nUDP 127.0.0.1:3000\nTCP 0.0.0.0:8080")
        );
        assert_eq!(summary(&parse(&json!(null))), None);
        assert_eq!(hint(&[]), None);
    }

    #[test]
    fn group_members_merge_without_duplicates() {
        let a = row(json!([
            {"protocol":"tcp","ipv6":false,"address":"0.0.0.0","port":3000}
        ]));
        let b = row(json!([
            {"protocol":"tcp","ipv6":false,"address":"0.0.0.0","port":3000},
            {"protocol":"udp","ipv6":false,"address":"0.0.0.0","port":5353}
        ]));
        let merged = union(&[a, b]);
        assert_eq!(merged.len(), 2);
        assert_eq!(summary(&merged).as_deref(), Some("3000, 5353"));
        assert_eq!(merged[0].protocol, "tcp");
        assert_eq!(merged[1].protocol, "udp");
    }

    #[test]
    fn malformed_entries_are_ignored() {
        let entries = parse(&json!([
            {"protocol":"tcp","port":0,"address":"0.0.0.0"},
            {"protocol":"","port":80,"address":"0.0.0.0"},
            {"protocol":"tcp","port":"80","address":"0.0.0.0"},
            {"protocol":"tcp","port":443,"address":"0.0.0.0"}
        ]));
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].port, 443);
    }
}
