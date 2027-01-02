//! Free space of mounted local volumes, read slowly on isolated worker
//! threads so a stalled removable drive cannot hold the sampler.
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::sync::mpsc::Sender;
use std::time::{Duration, Instant};

use serde::Serialize;
use windows::Win32::Storage::FileSystem::{GetDiskFreeSpaceExW, GetDriveTypeW};
use windows::core::PCWSTR;

use super::{DRIVE_FIXED, DRIVE_REMOVABLE};
use crate::util::wide;

/// Usage share at which a volume is called low on space.
pub const LOW_SPACE_PERCENT: f32 = 90.;
/// Free space below which a volume is called low on space.
pub const LOW_SPACE_BYTES: u64 = 1024 * 1024 * 1024;
/// How often a mounted volume's space is read again.
pub const SPACE_REFRESH_EVERY: Duration = Duration::from_secs(15);

/// One volume's capacity and free space, with the derived figures the screen shows.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct VolumeSpace {
    pub letter: String,
    pub total_bytes: u64,
    pub free_bytes: u64,
    pub used_bytes: u64,
    pub usage_percent: Option<f32>,
    pub low_space: bool,
}

impl VolumeSpace {
    pub fn new(letter: impl Into<String>, total_bytes: u64, free_bytes: u64) -> Self {
        let free_bytes = free_bytes.min(total_bytes);
        let used_bytes = total_bytes.saturating_sub(free_bytes);
        let usage_percent =
            (total_bytes > 0).then_some((used_bytes as f64 / total_bytes as f64 * 100.) as f32);
        let low_space = total_bytes > 0
            && (usage_percent.is_some_and(|percent| percent >= LOW_SPACE_PERCENT)
                || free_bytes < LOW_SPACE_BYTES);
        Self {
            letter: letter.into(),
            total_bytes,
            free_bytes,
            used_bytes,
            usage_percent,
            low_space,
        }
    }
}

fn valid_letter(letter: &str) -> bool {
    let bytes = letter.as_bytes();
    bytes.len() == 2 && bytes[0].is_ascii_uppercase() && bytes[1] == b':'
}

fn read_space(letter: &str) -> Option<(u64, u64)> {
    if !valid_letter(letter) {
        return None;
    }
    let root = wide(&format!(r"{letter}\"));
    let kind = unsafe { GetDriveTypeW(PCWSTR(root.as_ptr())) };
    if kind != DRIVE_FIXED && kind != DRIVE_REMOVABLE {
        return None;
    }
    let mut available = 0u64;
    let mut total = 0u64;
    let mut total_free = 0u64;
    unsafe {
        GetDiskFreeSpaceExW(
            PCWSTR(root.as_ptr()),
            Some(&mut available),
            Some(&mut total),
            Some(&mut total_free),
        )
    }
    .ok()?;
    (total > 0).then_some((total, available))
}

pub(super) struct SpaceReply {
    pub(super) letter: String,
    pub(super) generation: u64,
    pub(super) space: Option<(u64, u64)>,
    pub(super) at: Instant,
}

pub(super) type SpaceReader = Arc<dyn Fn(&str) -> Option<(u64, u64)> + Send + Sync>;

#[derive(Default)]
struct Entry {
    generation: u64,
    in_flight: bool,
    read_at: Option<Instant>,
    space: Option<(u64, u64)>,
}

pub(super) struct SpaceTracker {
    entries: HashMap<String, Entry>,
    reader: SpaceReader,
    every: Duration,
    next_generation: u64,
}

impl SpaceTracker {
    pub(super) fn new() -> Self {
        Self::with_reader(Arc::new(read_space), SPACE_REFRESH_EVERY)
    }

    pub(super) fn with_reader(reader: SpaceReader, every: Duration) -> Self {
        Self {
            entries: HashMap::new(),
            reader,
            every,
            next_generation: 0,
        }
    }

    /// Dispatches reads for active letters that have never been read or are due.
    pub(super) fn sync<E: Send + 'static>(
        &mut self,
        now: Instant,
        letters: &[String],
        paused: bool,
        sink: &Sender<E>,
        wrap: fn(SpaceReply) -> E,
    ) -> usize {
        let active: HashSet<&str> = letters.iter().map(String::as_str).collect();
        self.entries
            .retain(|letter, _| active.contains(letter.as_str()));
        if paused {
            return 0;
        }
        let mut dispatched = 0;
        for letter in letters {
            if !valid_letter(letter) {
                continue;
            }
            let due = self.entries.get(letter).is_none_or(|entry| {
                !entry.in_flight
                    && entry
                        .read_at
                        .is_none_or(|at| now.saturating_duration_since(at) >= self.every)
            });
            if !due {
                continue;
            }
            let reader = self.reader.clone();
            self.next_generation = self.next_generation.wrapping_add(1);
            let generation = self.next_generation;
            let entry = self.entries.entry(letter.clone()).or_default();
            if entry.in_flight {
                continue;
            }
            entry.generation = generation;
            let name = letter.clone();
            let tx = sink.clone();
            if std::thread::Builder::new()
                .name(format!(
                    "goodgood-space-{}",
                    letter.chars().next().unwrap_or('?')
                ))
                .spawn(move || {
                    let space = reader(&name);
                    let at = Instant::now();
                    let _ = tx.send(wrap(SpaceReply {
                        letter: name,
                        generation,
                        space,
                        at,
                    }));
                })
                .is_ok()
            {
                entry.in_flight = true;
                dispatched += 1;
            }
        }
        dispatched
    }

    pub(super) fn apply(&mut self, reply: SpaceReply) {
        let Some(entry) = self.entries.get_mut(&reply.letter) else {
            return;
        };
        if entry.generation != reply.generation {
            return;
        }
        entry.in_flight = false;
        entry.read_at = Some(reply.at);
        entry.space = reply.space.filter(|(total, _)| *total > 0);
    }

    pub(super) fn spaces_for(&self, letters: &[String]) -> Vec<VolumeSpace> {
        let mut out: Vec<VolumeSpace> = letters
            .iter()
            .filter_map(|letter| {
                let (total, free) = self.entries.get(letter)?.space?;
                Some(VolumeSpace::new(letter.clone(), total, free))
            })
            .collect();
        out.sort_by(|left, right| left.letter.cmp(&right.letter));
        out
    }
}

#[cfg(test)]
mod tests {
    use super::{LOW_SPACE_BYTES, SpaceReply, SpaceTracker, VolumeSpace, valid_letter};
    use std::sync::Arc;
    use std::sync::mpsc;
    use std::time::{Duration, Instant};

    #[test]
    fn volume_space_derives_used_free_percent_and_low_space() {
        let gb = 1024u64 * 1024 * 1024;
        let roomy = VolumeSpace::new("C:", 100 * gb, 30 * gb);
        assert_eq!(roomy.used_bytes, 70 * gb);
        assert_eq!(roomy.usage_percent.map(f32::round), Some(70.));
        assert!(!roomy.low_space);
        // Exactly 90% used counts as low space.
        let full = VolumeSpace::new("D:", 100 * gb, 10 * gb);
        assert_eq!(full.usage_percent.map(f32::round), Some(90.));
        assert!(full.low_space);
        // A volume with little absolute free space is low even below 90% used.
        let small = VolumeSpace::new("E:", 100 * 1024 * 1024 * 1024, LOW_SPACE_BYTES - 1);
        assert!(small.low_space);
        let empty = VolumeSpace::new("F:", 0, 0);
        assert_eq!(empty.usage_percent, None);
        assert_eq!(empty.used_bytes, 0);
        assert!(!empty.low_space);
        // A contradictory free figure cannot exceed the capacity.
        assert_eq!(VolumeSpace::new("G:", 10, 20).free_bytes, 10);
    }

    #[test]
    fn space_tracker_refreshes_slowly_and_drops_removed_volumes() {
        let (tx, rx) = mpsc::channel::<SpaceReply>();
        let mut tracker = SpaceTracker::with_reader(
            Arc::new(|letter| (letter == "C:").then_some((2000, 500))),
            Duration::from_secs(15),
        );
        let start = Instant::now();
        assert_eq!(
            tracker.sync(start, &["C:".into(), "Z:".into()], false, &tx, |reply| {
                reply
            }),
            2
        );
        for _ in 0..2 {
            let reply = rx.recv_timeout(Duration::from_secs(5)).unwrap();
            tracker.apply(reply);
        }
        let spaces = tracker.spaces_for(&["C:".into(), "Z:".into()]);
        assert_eq!(spaces.len(), 1);
        assert_eq!(spaces[0].letter, "C:");
        assert_eq!(spaces[0].total_bytes, 2000);
        assert_eq!(spaces[0].free_bytes, 500);
        // Not due again before the refresh interval.
        assert_eq!(
            tracker.sync(
                start + Duration::from_secs(5),
                &["C:".into()],
                false,
                &tx,
                |reply| reply
            ),
            0
        );
        // Due after the interval.
        assert_eq!(
            tracker.sync(
                start + Duration::from_secs(16),
                &["C:".into()],
                false,
                &tx,
                |reply| reply
            ),
            1
        );
        let reply = rx.recv_timeout(Duration::from_secs(5)).unwrap();
        tracker.apply(reply);
        // Removed volumes disappear from the results; paused syncs do not spawn.
        tracker.sync(start + Duration::from_secs(32), &[], false, &tx, |reply| {
            reply
        });
        assert!(tracker.spaces_for(&["C:".into()]).is_empty());
        assert_eq!(
            tracker.sync(
                start + Duration::from_secs(33),
                &["C:".into()],
                true,
                &tx,
                |reply| reply
            ),
            0
        );
    }

    #[test]
    fn only_drive_letter_paths_are_queried() {
        assert!(valid_letter("C:"));
        assert!(!valid_letter("c:"));
        assert!(!valid_letter("C"));
        assert!(!valid_letter("CC:"));
        assert!(!valid_letter("C:\\"));
    }
}
