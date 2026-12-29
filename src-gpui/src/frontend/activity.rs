//! Short emphasis for processes that just started or exited.

use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

/// How long a new row stays green and an exited row stays red before the
/// exited row is removed on a following sample.
pub(super) const EMPHASIS: Duration = Duration::from_millis(2500);
/// The fraction of the window the tint holds at full strength before fading.
const HOLD: f32 = 0.25;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Kind {
    New,
    Exited,
}

/// A process that just exited, kept for its row until `EMPHASIS` passes.
#[derive(Clone, Debug)]
pub(super) struct Exited {
    /// The last process value seen, marked `"exited": true`.
    pub process: Value,
    pub at: Instant,
}

/// The transitions between the samples on screen.
#[derive(Default)]
pub(super) struct Tracker {
    /// Processes first seen after the baseline, and when.
    new_seen: HashMap<String, Instant>,
    /// Processes that just exited, by identity.
    exited: HashMap<String, Exited>,
}

impl Tracker {
    /// Records the processes that appeared or disappeared since the previous
    /// sample. A missing previous sample is the initial baseline: nothing on
    /// screen yet counts as new or exited. Returns whether the exited rows
    /// changed, so the process list must be rebuilt with them included or
    /// dropped.
    pub(super) fn observe(
        &mut self,
        previous: Option<&[Value]>,
        current: &[Value],
        now: Instant,
        enabled: bool,
    ) -> bool {
        if !enabled {
            let changed = !self.exited.is_empty();
            self.new_seen.clear();
            self.exited.clear();
            return changed;
        }
        let Some(previous) = previous else {
            self.new_seen.clear();
            self.exited.clear();
            return false;
        };
        let previous_ids: HashSet<String> = previous.iter().map(super::model::identity).collect();
        let mut current_ids = HashSet::new();
        for process in current {
            let id = super::model::identity(process);
            current_ids.insert(id.clone());
            self.exited.remove(&id);
            if !previous_ids.contains(&id) {
                self.new_seen.entry(id).or_insert(now);
            }
        }
        let mut changed = false;
        for process in previous {
            let id = super::model::identity(process);
            if !current_ids.contains(&id) && !self.exited.contains_key(&id) {
                let mut exited = process.clone();
                exited["exited"] = serde_json::json!(true);
                self.exited.insert(
                    id,
                    Exited {
                        process: exited,
                        at: now,
                    },
                );
                changed = true;
            }
        }
        self.new_seen
            .retain(|id, at| current_ids.contains(id) && now.duration_since(*at) < EMPHASIS);
        let before = self.exited.len();
        self.exited
            .retain(|_, entry| now.duration_since(entry.at) < EMPHASIS);
        changed || self.exited.len() != before
    }

    /// The short tint a process row carries for a new or just-exited process.
    pub(super) fn emphasis(
        &self,
        members: &[Value],
        now: Instant,
        animated: bool,
    ) -> Option<(Kind, f32)> {
        if members.is_empty() {
            return None;
        }
        if members
            .iter()
            .all(|member| super::boolean(member, "exited"))
        {
            let mut latest: Option<Instant> = None;
            for member in members {
                let entry = self.exited.get(&super::model::identity(member))?;
                latest = Some(latest.map_or(entry.at, |at| at.max(entry.at)));
            }
            let alpha = tint(now.saturating_duration_since(latest?), animated);
            return (alpha > 0.).then_some((Kind::Exited, alpha));
        }
        let mut latest: Option<Instant> = None;
        for member in members {
            let at = self
                .new_seen
                .get(&super::model::identity(member))
                .copied()?;
            latest = Some(latest.map_or(at, |seen| seen.max(at)));
        }
        let alpha = tint(now.saturating_duration_since(latest?), animated);
        (alpha > 0.).then_some((Kind::New, alpha))
    }

    /// Processes that just exited, with `"exited": true`, to show as rows.
    pub(super) fn exited_values(&self) -> impl Iterator<Item = &Value> {
        self.exited.values().map(|entry| &entry.process)
    }

    pub(super) fn exited_is_empty(&self) -> bool {
        self.exited.is_empty()
    }

    pub(super) fn has_exited(&self, identity: &str) -> bool {
        self.exited.contains_key(identity)
    }
}

/// The tint's opacity at `elapsed`. With `animated` false the tint stays at
/// full strength for its whole window and then goes at once (the interface's
/// reduced-motion setting). With it, the tint holds briefly and then fades
/// on a smooth curve to zero at `EMPHASIS`.
pub(super) fn tint(elapsed: Duration, animated: bool) -> f32 {
    let t = (elapsed.as_secs_f32() / EMPHASIS.as_secs_f32()).clamp(0., 1.);
    if t >= 1. {
        return 0.;
    }
    if !animated {
        return 1.;
    }
    let fade = ((t - HOLD) / (1. - HOLD)).clamp(0., 1.);
    1. - fade * fade * (3. - 2. * fade)
}

#[cfg(test)]
mod tests {
    use super::{EMPHASIS, Kind, Tracker, tint};
    use serde_json::json;
    use std::time::{Duration, Instant};

    #[test]
    fn tint_holds_then_fades_to_nothing_at_the_end() {
        assert_eq!(tint(Duration::ZERO, true), 1.);
        assert_eq!(tint(EMPHASIS.mul_f32(0.2), true), 1.);
        let mid = tint(EMPHASIS.mul_f32(0.6), true);
        assert!(mid > 0. && mid < 1., "{mid}");
        let later = tint(EMPHASIS.mul_f32(0.8), true);
        assert!(later < mid);
        assert_eq!(tint(EMPHASIS, true), 0.);
        assert_eq!(tint(EMPHASIS * 2, true), 0.);
    }

    #[test]
    fn reduced_motion_keeps_the_tint_steady_and_drops_it_at_the_end() {
        let half = EMPHASIS.mul_f32(0.5);
        assert_eq!(tint(Duration::ZERO, false), 1.);
        assert_eq!(tint(half, false), 1.);
        assert_eq!(tint(EMPHASIS, false), 0.);
    }

    fn process(pid: u32, created: i64) -> serde_json::Value {
        json!({"pid": pid, "createTime": created, "name": "p.exe"})
    }

    #[test]
    fn the_baseline_is_not_tinted_and_only_later_changes_are() {
        let start = Instant::now();
        let mut tracker = Tracker::default();
        let baseline = vec![process(1, 10), process(2, 20)];
        assert!(!tracker.observe(None, &baseline, start, true));
        assert_eq!(tracker.emphasis(&baseline[..1], start, true), None);
        assert!(tracker.exited_is_empty());
        let next = vec![process(2, 20), process(3, 30)];
        assert!(tracker.observe(Some(&baseline), &next, start, true));
        // Old rows stay plain, a new one is green.
        assert_eq!(tracker.emphasis(&next[..1], start, true), None);
        assert_eq!(
            tracker.emphasis(&next[1..], start, true),
            Some((Kind::New, 1.))
        );
        // The exited row is kept, marked, and shows red for its window.
        let exited: Vec<_> = tracker.exited_values().cloned().collect();
        assert_eq!(exited.len(), 1);
        assert_eq!(exited[0]["pid"], 1);
        assert_eq!(exited[0]["exited"], true);
        assert_eq!(
            tracker.emphasis(&exited, start + Duration::from_millis(500), true),
            Some((Kind::Exited, 1.))
        );
        // After the window it is gone, and the list must rebuild.
        let later = start + EMPHASIS + Duration::from_millis(1);
        assert!(tracker.observe(Some(&next), &next, later, true));
        assert!(tracker.exited_is_empty());
    }

    #[test]
    fn disabled_highlight_clears_kept_exits_and_mixed_groups_stay_plain() {
        let start = Instant::now();
        let mut tracker = Tracker::default();
        let first = vec![process(1, 10), process(2, 20)];
        tracker.observe(None, &first, start, true);
        let second = vec![process(2, 20), process(3, 30)];
        assert!(tracker.observe(Some(&first), &second, start, true));
        // A group mixing an exited and a live process gets no single tint.
        let mixed = vec![
            tracker.exited_values().next().unwrap().clone(),
            second[0].clone(),
        ];
        assert_eq!(tracker.emphasis(&mixed, start, true), None);
        assert!(tracker.observe(Some(&second), &second, start, false));
        assert!(tracker.exited_is_empty());
        assert_eq!(tracker.emphasis(&second[1..], start, true), None);
    }
}
