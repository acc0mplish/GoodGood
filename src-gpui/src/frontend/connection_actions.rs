//! Selecting IPv4 TCP connections for single, group and bulk close actions.
use super::lists::{self, Owners};
use serde_json::{Value, json};

/// Whether a connection can be closed by the existing IPv4 TCP action.
fn closable(raw: &Value) -> bool {
    raw["protocol"].as_str() == Some("tcp")
        && raw["ipv6"].as_bool() != Some(true)
        && raw["state"].as_str() == Some("established")
        && raw["localAddress"]
            .as_str()
            .is_some_and(|address| address.parse::<std::net::Ipv4Addr>().is_ok())
        && raw["remoteAddress"]
            .as_str()
            .is_some_and(|address| address.parse::<std::net::Ipv4Addr>().is_ok())
        && raw["localPort"].as_u64().is_some()
        && raw["remotePort"].as_u64().is_some()
}

/// The target shape the host command takes, or None when not closable.
pub(super) fn target_of(raw: &Value) -> Option<Value> {
    if !closable(raw) {
        return None;
    }
    Some(json!({
        "localAddress": raw["localAddress"],
        "localPort": raw["localPort"],
        "remoteAddress": raw["remoteAddress"],
        "remotePort": raw["remotePort"],
    }))
}

/// All closable connections in the same owning-program group as a row. The
/// group key matches the app grouping on the connections page.
pub(super) fn group_targets(rows: &[Value], row: &Value, owners: &Owners) -> Vec<Value> {
    let pid = row["pid"].as_u64();
    let owner = pid.filter(|pid| *pid != 0).and_then(|pid| owners.get(&pid));
    let key = lists::connection_group_key(row, owner);
    rows.iter()
        .filter(|candidate| {
            let candidate_pid = candidate["pid"].as_u64();
            let candidate_owner = candidate_pid
                .filter(|pid| *pid != 0)
                .and_then(|pid| owners.get(&pid));
            lists::connection_group_key(candidate, candidate_owner) == key
        })
        .filter_map(target_of)
        .collect()
}

/// Closable targets among a group heading's members.
pub(super) fn member_targets(members: &[Value]) -> Vec<Value> {
    members.iter().filter_map(target_of).collect()
}

/// Targets for "close all" and how many closable connections were left alone
/// because they belong to a system process or use loopback.
pub(super) fn close_all_targets(rows: &[Value]) -> (Vec<Value>, usize) {
    let mut targets = Vec::new();
    let mut protected = 0;
    for row in rows {
        let Some(target) = target_of(row) else {
            continue;
        };
        let pid = row["pid"].as_u64().unwrap_or(0);
        let loopback = row["scope"].as_str() == Some("loopback")
            || row["direction"].as_str() == Some("loopback");
        if pid <= 4 || loopback {
            protected += 1;
        } else {
            targets.push(target);
        }
    }
    (targets, protected)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn row(pid: u64, local_port: u16, state: &str, ipv6: bool, scope: &str) -> Value {
        json!({
            "protocol": "tcp",
            "ipv6": ipv6,
            "pid": pid,
            "localAddress": if ipv6 { "::1" } else { "10.0.0.2" },
            "localPort": local_port,
            "remoteAddress": if ipv6 { "::1" } else { "1.1.1.1" },
            "remotePort": 443,
            "state": state,
            "direction": if scope == "loopback" { "loopback" } else { "outbound" },
            "scope": scope
        })
    }

    #[test]
    fn targets_accept_only_ipv4_established_tcp() {
        assert!(target_of(&row(20, 50000, "established", false, "public")).is_some());
        assert!(target_of(&row(20, 50000, "established", true, "public")).is_none());
        assert!(target_of(&row(20, 50000, "timeWait", false, "public")).is_none());
        let mut udp = row(20, 50000, "established", false, "public");
        udp["protocol"] = json!("udp");
        assert!(target_of(&udp).is_none());
        let mut bad_address = row(20, 50000, "established", false, "public");
        bad_address["remoteAddress"] = json!("not-an-ip");
        assert!(target_of(&bad_address).is_none());
    }

    #[test]
    fn group_targets_follow_the_app_grouping() {
        let owner = lists::Owner {
            name: "chrome.exe".into(),
            description: "Google Chrome".into(),
            icon: json!(1),
            windows: true,
        };
        let mut owners = Owners::new();
        owners.insert(20, owner.clone());
        owners.insert(30, owner);
        let rows = vec![
            row(20, 50000, "established", false, "public"),
            row(20, 50001, "timeWait", false, "public"),
            row(20, 50002, "established", false, "public"),
            row(30, 50003, "established", false, "public"),
        ];
        let targets = group_targets(&rows, &rows[0], &owners);
        assert_eq!(targets.len(), 3);
        let ports: Vec<u64> = targets
            .iter()
            .filter_map(|target| target["localPort"].as_u64())
            .collect();
        assert_eq!(ports, vec![50000, 50002, 50003]);
        let heading = member_targets(&rows[..3]);
        assert_eq!(heading.len(), 2);
    }

    #[test]
    fn close_all_skips_system_and_loopback_connections() {
        let rows = vec![
            row(4, 50000, "established", false, "public"),
            row(20, 50001, "established", false, "loopback"),
            row(20, 50002, "established", false, "public"),
            row(20, 50003, "established", true, "public"),
            row(20, 50004, "timeWait", false, "public"),
        ];
        let (targets, protected) = close_all_targets(&rows);
        assert_eq!(targets.len(), 1);
        assert_eq!(targets[0]["localPort"], 50002);
        assert_eq!(protected, 2);
    }
}
