//! Recently closed connections derived from the connection snapshots.
//!
//! The list is kept in memory only, bounded by count and age, and is never
//! written to settings. Each read compares the previous and current socket
//! tables and records the rows that disappeared with their last observed
//! state, first seen time, end time and an inferred close reason.
use std::collections::{HashMap, VecDeque};

use serde_json::{Value, json};

/// The most recently closed connections kept at once.
pub(super) const MAX_CLOSED: usize = 500;
/// How long a closed connection stays in the history.
pub(super) const CLOSED_TTL_MS: u64 = 10 * 60 * 1000;

/// The close reason inferred from the last state a connection was seen in.
/// The TCP table does not report why a connection ended, so this is limited
/// to what the last observed state allows.
pub(super) fn close_reason(last_state: &str) -> &'static str {
    match last_state {
        "timeWait" | "finWait1" | "finWait2" | "closeWait" | "closing" | "lastAck" | "closed" => {
            "normal"
        }
        "synSent" | "synReceived" => "timeout",
        "established" => "reset",
        _ => "unknown",
    }
}

/// Closed connection rows kept in memory, newest first.
#[derive(Default)]
pub(super) struct History {
    active: HashMap<String, (Value, u64)>,
    closed: VecDeque<Value>,
    revision: u64,
    initialized: bool,
}

impl History {
    /// Observes one snapshot of active connections. Returns whether the
    /// closed history changed (a connection closed, expired or was dropped).
    pub(super) fn observe(&mut self, current: &[Value], now: u64) -> bool {
        let mut changed = false;
        let cutoff = now.saturating_sub(CLOSED_TTL_MS);
        let before = self.closed.len();
        self.closed.retain(|entry| {
            entry["endedAt"]
                .as_u64()
                .is_some_and(|ended| ended >= cutoff)
        });
        if self.closed.len() != before {
            changed = true;
        }
        let mut next = HashMap::with_capacity(current.len());
        for raw in current {
            let key = super::lists::connection_key(raw);
            let started = self
                .active
                .get(&key)
                .map(|(_, started)| *started)
                .unwrap_or(now);
            next.insert(key, (raw.clone(), started));
        }
        if self.initialized {
            for (key, (raw, started)) in &self.active {
                if next.contains_key(key) {
                    continue;
                }
                let last_state = raw["state"]
                    .as_str()
                    .filter(|state| !state.is_empty())
                    .unwrap_or("unknown");
                let mut entry = raw.clone();
                entry["state"] = json!("closed");
                entry["lastState"] = json!(last_state);
                entry["closeReason"] = json!(close_reason(last_state));
                entry["startedAt"] = json!(started);
                entry["endedAt"] = json!(now);
                self.closed.push_front(entry);
                changed = true;
            }
        }
        self.initialized = true;
        self.active = next;
        while self.closed.len() > MAX_CLOSED {
            self.closed.pop_back();
            changed = true;
        }
        if changed {
            self.revision = self.revision.wrapping_add(1);
        }
        changed
    }

    /// The closed rows, newest first.
    pub(super) fn values(&self) -> Vec<Value> {
        self.closed.iter().cloned().collect()
    }

    pub(super) fn len(&self) -> usize {
        self.closed.len()
    }

    /// Forgets every closed connection. Active tracking continues.
    pub(super) fn clear(&mut self) {
        self.closed.clear();
        self.revision = self.revision.wrapping_add(1);
    }
}

#[cfg(test)]
mod tests {
    use super::{CLOSED_TTL_MS, History, MAX_CLOSED, close_reason};
    use serde_json::{Value, json};

    fn row(local_port: u16, remote_port: u16, state: &str, pid: u32, scope: &str) -> Value {
        json!({
            "protocol": "tcp",
            "ipv6": false,
            "localAddress": "10.0.0.2",
            "localPort": local_port,
            "remoteAddress": "1.1.1.1",
            "remotePort": remote_port,
            "state": state,
            "pid": pid,
            "direction": "outbound",
            "scope": scope,
            "service": "HTTPS"
        })
    }

    #[test]
    fn disappearing_connections_become_bounded_history() {
        let mut history = History::default();
        let first = vec![
            row(50000, 443, "established", 20, "public"),
            row(50001, 443, "timeWait", 21, "public"),
        ];
        assert!(!history.observe(&first, 1_000));
        assert_eq!(history.len(), 0);
        // The first connection resets, the second finishes gracefully.
        let second = vec![row(50001, 443, "timeWait", 21, "public")];
        assert!(history.observe(&second, 2_000));
        let closed = history.values();
        assert_eq!(closed.len(), 1);
        assert_eq!(closed[0]["localPort"], 50000);
        assert_eq!(closed[0]["state"], "closed");
        assert_eq!(closed[0]["lastState"], "established");
        assert_eq!(closed[0]["closeReason"], "reset");
        assert_eq!(closed[0]["startedAt"], 1_000);
        assert_eq!(closed[0]["endedAt"], 2_000);
        // The still-present row keeps its first seen time when it closes.
        assert!(history.observe(&[], 3_000));
        let closed = history.values();
        assert_eq!(closed.len(), 2);
        assert_eq!(closed[0]["localPort"], 50001);
        assert_eq!(closed[0]["closeReason"], "normal");
        assert_eq!(closed[0]["startedAt"], 1_000);
        assert_eq!(closed[0]["endedAt"], 3_000);
        // An identical snapshot does not add anything.
        assert!(!history.observe(&[], 4_000));
        assert_eq!(history.len(), 2);
    }

    #[test]
    fn old_entries_expire_and_the_count_is_capped() {
        let mut history = History::default();
        history.observe(&[], 0);
        let mut active = Vec::new();
        for index in 0..(MAX_CLOSED as u16 + 10) {
            active.push(row(50000 + index, 443, "established", 20, "public"));
        }
        history.observe(&active, 100);
        assert!(history.observe(&[], 200));
        assert_eq!(history.len(), MAX_CLOSED);
        assert!(
            history
                .values()
                .iter()
                .all(|entry| entry["endedAt"].as_u64() == Some(200))
        );
        // Entries older than the TTL are removed on the next observation.
        let later = 200 + CLOSED_TTL_MS + 1;
        assert!(history.observe(&[], later));
        assert_eq!(history.len(), 0);
    }

    #[test]
    fn close_reasons_cover_the_readable_states() {
        for state in [
            "timeWait",
            "finWait1",
            "finWait2",
            "closeWait",
            "closing",
            "lastAck",
            "closed",
        ] {
            assert_eq!(close_reason(state), "normal", "{state}");
        }
        assert_eq!(close_reason("synSent"), "timeout");
        assert_eq!(close_reason("established"), "reset");
        assert_eq!(close_reason("unexpected"), "unknown");
    }

    #[test]
    fn clearing_forgets_closed_rows_and_resumes_tracking() {
        let mut history = History::default();
        history.observe(&[row(50000, 443, "established", 20, "public")], 1_000);
        history.observe(&[], 2_000);
        assert_eq!(history.len(), 1);
        history.clear();
        assert_eq!(history.len(), 0);
        history.observe(&[], 3_000);
        assert_eq!(history.len(), 0);
    }
}
