//! Pinned processes: user-chosen processes and the process being watched
//! stay at the top of the process list whatever its sort, and can be shown
//! alone. A pin names one process instance by PID and creation time, so a
//! reused PID never inherits it and a pin leaves no mark once the process has
//! exited.

use super::*;
use serde::{Deserialize, Serialize};
use widgets::Tone;

/// The preference storing the user's pinned process instances.
pub(super) const PREFERENCE: &str = "pinnedProcesses";
/// The preference showing only pinned processes.
pub(super) const PINNED_ONLY: &str = "processPinnedOnly";
const MAX_PINS: usize = 128;

/// One process instance by PID and creation time.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Pinned {
    pub pid: u32,
    pub create_time: i64,
}

impl Pinned {
    pub(super) fn of(process: &Value) -> Option<Self> {
        let pid = process["pid"]
            .as_u64()
            .and_then(|pid| u32::try_from(pid).ok())?;
        let create_time = process["createTime"].as_i64()?;
        (create_time > 0).then_some(Self { pid, create_time })
    }

    pub(super) fn key(&self) -> String {
        model::process_instance_key(self.pid, self.create_time)
    }

    pub(super) fn from_key(key: &str) -> Option<Self> {
        let (pid, create_time) = key.split_once(':')?;
        let pid = pid.parse().ok()?;
        let create_time = create_time.parse().ok()?;
        (create_time > 0).then_some(Self { pid, create_time })
    }
}

/// The saved pins and the watched process whose automatic pin the user
/// dismissed.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub(super) struct Pins {
    pub manual: Vec<Pinned>,
    pub watch_dismissed: Option<String>,
}

impl Pins {
    pub(super) fn load(prefs: &prefs::Prefs) -> Self {
        Self::parse(&prefs.get(PREFERENCE, Value::Null))
    }

    pub(super) fn parse(value: &Value) -> Self {
        let mut pins: Self = serde_json::from_value(value.clone()).unwrap_or_default();
        pins.normalize();
        pins
    }

    fn normalize(&mut self) -> bool {
        let before = self.clone();
        self.manual.retain(|pinned| pinned.create_time > 0);
        self.manual.sort();
        self.manual.dedup();
        if self.manual.len() > MAX_PINS {
            self.manual.truncate(MAX_PINS);
        }
        self.watch_dismissed = self
            .watch_dismissed
            .as_deref()
            .and_then(Pinned::from_key)
            .map(|pinned| pinned.key());
        *self != before
    }

    /// The watched process, when one is being observed.
    pub(super) fn watched(data: &HashMap<String, Value>) -> Option<Pinned> {
        let watch = data.get("processWatch")?;
        watch.is_object().then(|| Pinned::of(watch)).flatten()
    }

    pub(super) fn keys(&self, watched: Option<&Pinned>) -> HashSet<String> {
        let mut keys: HashSet<String> = self.manual.iter().map(Pinned::key).collect();
        if let Some(watched) = watched {
            let key = watched.key();
            if self.watch_dismissed.as_deref() != Some(key.as_str()) {
                keys.insert(key);
            }
        }
        keys
    }

    pub(super) fn has_any(&self, watched: Option<&Pinned>) -> bool {
        !self.manual.is_empty()
            || watched.is_some_and(|watched| {
                self.watch_dismissed.as_deref() != Some(watched.key().as_str())
            })
    }

    /// Pins or unpins `processes`, returning whether anything changed.
    pub(super) fn toggle(
        &mut self,
        processes: &[Pinned],
        pin: bool,
        watched: Option<&Pinned>,
    ) -> bool {
        let before = self.clone();
        if pin {
            for process in processes {
                if !self.manual.contains(process) && self.manual.len() < MAX_PINS {
                    self.manual.push(process.clone());
                }
                if let Some(watched) = watched
                    && watched.key() == process.key()
                    && self.watch_dismissed.as_deref() == Some(process.key().as_str())
                {
                    self.watch_dismissed = None;
                }
            }
        } else {
            self.manual
                .retain(|saved| !processes.iter().any(|process| process == saved));
            if let Some(watched) = watched
                && processes.contains(watched)
            {
                self.watch_dismissed = Some(watched.key());
            }
        }
        self.normalize();
        *self != before
    }

    /// Clears the user's pins and dismisses the watched process's pin.
    pub(super) fn clear(&mut self, watched: Option<&Pinned>) -> bool {
        let changed = !self.manual.is_empty()
            || watched.is_some_and(|watched| {
                self.watch_dismissed.as_deref() != Some(watched.key().as_str())
            });
        self.manual.clear();
        self.watch_dismissed = watched.map(Pinned::key);
        changed
    }

    /// Drops pins of processes not in `live`, and a dismissal left from an
    /// earlier watched process. Returns whether the saved pins changed.
    pub(super) fn prune(&mut self, live: &HashSet<String>, watched: Option<&Pinned>) -> bool {
        let before = self.clone();
        if !live.is_empty() {
            self.manual.retain(|pinned| live.contains(&pinned.key()));
        }
        match watched {
            Some(watched) => {
                let key = watched.key();
                if self
                    .watch_dismissed
                    .as_deref()
                    .is_some_and(|dismissed| dismissed != key)
                {
                    self.watch_dismissed = None;
                }
            }
            None => self.watch_dismissed = None,
        }
        self.normalize();
        *self != before
    }
}

/// The pins in force without saving anything: the user's pins and the
/// watched process's pin.
pub(in crate::frontend) fn current_keys(
    prefs: &prefs::Prefs,
    data: &HashMap<String, Value>,
) -> HashSet<String> {
    let watched = Pins::watched(data);
    Pins::load(prefs).keys(watched.as_ref())
}

impl Desktop {
    /// The pin keys of the current sample: stale pins are dropped, as the
    /// process they named has exited.
    pub(in crate::frontend) fn process_pins(&mut self) -> HashSet<String> {
        let watched = Pins::watched(&self.data);
        let mut pins = Pins::load(&self.prefs);
        let live = self.live_process_keys();
        let changed = if live.is_empty() {
            let before = pins.clone();
            pins.prune(&HashSet::new(), watched.as_ref());
            if pins != before {
                // Without a sample there is nothing to prune, but a dismissal
                // for another watched process can still be cleared.
                true
            } else {
                false
            }
        } else {
            pins.prune(&live, watched.as_ref())
        };
        if changed {
            self.prefs.set(PREFERENCE, &pins);
        }
        pins.keys(watched.as_ref())
    }

    /// The pin keys of the processes in the current snapshot.
    pub(in crate::frontend) fn live_process_keys(&self) -> HashSet<String> {
        self.snapshot["processes"]
            .as_array()
            .map(|processes| {
                processes
                    .iter()
                    .filter_map(Pinned::of)
                    .map(|pinned| pinned.key())
                    .collect()
            })
            .unwrap_or_default()
    }

    /// Whether only pinned processes are shown.
    pub(in crate::frontend) fn pinned_only(&self) -> bool {
        self.prefs.get(PINNED_ONLY, false)
    }

    /// Pins or unpins the given process instances.
    pub(in crate::frontend) fn pin_processes(&mut self, value: &Value, cx: &mut Context<Self>) {
        let processes: Vec<Pinned> = value["processes"]
            .as_array()
            .map(|items| items.iter().filter_map(Pinned::of).collect())
            .unwrap_or_default();
        if processes.is_empty() {
            return;
        }
        let pin = value["pin"].as_bool().unwrap_or(true);
        let watched = Pins::watched(&self.data);
        let mut pins = Pins::load(&self.prefs);
        if pins.toggle(&processes, pin, watched.as_ref()) {
            self.prefs.set(PREFERENCE, &pins);
            self.rebuild_rows(false, cx);
            cx.notify();
        }
    }

    /// Unpins every process, including the watched one.
    pub(in crate::frontend) fn unpin_all_processes(&mut self, cx: &mut Context<Self>) {
        let watched = Pins::watched(&self.data);
        let mut pins = Pins::load(&self.prefs);
        if pins.clear(watched.as_ref()) {
            self.prefs.set(PREFERENCE, &pins);
            self.rebuild_rows(false, cx);
            cx.notify();
        }
    }

    /// The process list's pin controls: showing only pinned processes and
    /// clearing every pin.
    pub(in crate::frontend) fn pins_controls(&self, cx: &mut Context<Self>) -> AnyElement {
        let active = self.pinned_only();
        let watched = Pins::watched(&self.data);
        let store = Pins::load(&self.prefs);
        let has_pins = store.has_any(watched.as_ref());
        div()
            .flex()
            .items_center()
            .gap(px(6.))
            .child(self.filter_chip(
                "process-pinned-only",
                label("processes.pin.only"),
                Some("PinIcon"),
                active,
                Action::Preference("processPinnedOnly".into(), json!(!active)),
                cx,
            ))
            .when(has_pins, |row| {
                row.child(
                    self.btn_small(
                        "process-unpin-all",
                        label("processes.pin.unpinAll"),
                        Some("UnpinIcon"),
                        Tone::Plain,
                    )
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.preference("unpinAllProcesses", json!(null), window, cx)
                    })),
                )
            })
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::{Pinned, Pins};
    use serde_json::json;
    use std::collections::HashSet;

    fn pinned(pid: u32, create_time: i64) -> Pinned {
        Pinned { pid, create_time }
    }

    #[test]
    fn pins_name_one_process_instance_and_drop_exited_ones() {
        let mut pins = Pins::parse(&json!({
            "manual": [
                {"pid": 10, "createTime": 100},
                {"pid": 10, "createTime": 100},
                {"pid": 20, "createTime": 0}
            ]
        }));
        assert_eq!(pins.manual, [pinned(10, 100)]);
        let live: HashSet<String> = [pinned(10, 100).key(), pinned(10, 200).key()]
            .into_iter()
            .collect();
        // A reused PID with another creation time is not pinned; the live
        // instance keeps its pin.
        assert!(!pins.prune(&live, None));
        assert_eq!(pins.manual, [pinned(10, 100)]);
        let other: HashSet<String> = [pinned(10, 200).key()].into_iter().collect();
        assert!(pins.prune(&other, None));
        assert!(pins.manual.is_empty());
    }

    #[test]
    fn toggling_and_clearing_pins_keep_the_watched_process_dismissed() {
        let watched = pinned(7, 70);
        let mut pins = Pins::default();
        assert!(pins.toggle(&[pinned(1, 10)], true, Some(&watched)));
        assert!(pins.keys(Some(&watched)).contains(&pinned(1, 10).key()));
        assert!(pins.keys(Some(&watched)).contains(&watched.key()));
        // Unpinning the watched process hides its automatic pin until the
        // watch changes.
        assert!(pins.toggle(std::slice::from_ref(&watched), false, Some(&watched)));
        assert!(!pins.keys(Some(&watched)).contains(&watched.key()));
        assert!(!pins.prune(&HashSet::new(), Some(&watched)));
        let next_watch = pinned(7, 71);
        assert!(pins.prune(&HashSet::new(), Some(&next_watch)));
        assert!(pins.keys(Some(&next_watch)).contains(&next_watch.key()));
        // Pinning it again clears the dismissal; clearing all pins hides both.
        assert!(pins.toggle(std::slice::from_ref(&next_watch), false, Some(&next_watch)));
        assert!(pins.toggle(std::slice::from_ref(&next_watch), true, Some(&next_watch)));
        assert!(pins.keys(Some(&next_watch)).contains(&next_watch.key()));
        assert!(pins.clear(Some(&next_watch)));
        assert!(!pins.keys(Some(&next_watch)).contains(&next_watch.key()));
        assert!(!pins.has_any(Some(&next_watch)));
        // A damaged watch dismissal is dropped rather than kept forever.
        let damaged = Pins::parse(&json!({"manual": [], "watchDismissed": "bad"}));
        assert_eq!(damaged.watch_dismissed, None);
    }
}
