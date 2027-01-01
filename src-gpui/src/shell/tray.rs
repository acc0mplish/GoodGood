//! The Shell may stop pumping messages. Keep one latest tray state on a
//! dedicated worker so neither sampling nor the interface waits for Explorer.
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

/// A notification area balloon to show, numbered so later updates do not
/// show it again.
#[derive(Clone, Default)]
pub(super) struct Notice {
    pub seq: u64,
    pub title: String,
    pub body: String,
}

#[derive(Clone, Default)]
pub(super) struct Update {
    pub title: String,
    pub badge: bool,
    pub generation: u64,
    pub closed: bool,
    /// What the icon shows (`tray_icon`).
    pub look: crate::settings::TrayIcon,
    /// The latest CPU load in percent, for a live icon.
    pub load: Option<u8>,
    /// The short figure a number icon shows instead of `load`; none keeps
    /// the load's digits.
    pub number: Option<String>,
    /// Draw the figure's bar under a number icon.
    pub bar: bool,
    /// Percent from which samples turn amber and red.
    pub caution: u8,
    pub danger: u8,
    /// The recent loads, oldest first, ending with `load`: the columns of the
    /// live icon that shows them.
    pub recent: [Option<u8>; super::tray_icon::RECENT],
    /// The taskbar is light (`SystemUsesLightTheme`).
    pub light: bool,
    /// The system tooltip shows on hover; off, the hover card does.
    pub tip: bool,
    /// A balloon to show once.
    pub notice: Option<Notice>,
}

struct State {
    update: Update,
    standby: bool,
    revision: u64,
    notice_seq: u64,
    done: bool,
}

pub(super) struct Worker {
    shared: Arc<(Mutex<State>, Condvar)>,
}

impl Worker {
    pub fn spawn(
        initial: Update,
        mut write: impl FnMut(Update) + Send + 'static,
    ) -> std::io::Result<Self> {
        let shared = Arc::new((
            Mutex::new(State {
                update: initial,
                standby: goodgood_core::standby::active().is_none(),
                revision: 1,
                notice_seq: 0,
                done: false,
            }),
            Condvar::new(),
        ));
        let worker = shared.clone();
        std::thread::Builder::new()
            .name("goodgood-tray".into())
            .spawn(move || {
                let mut applied = 0;
                loop {
                    let mut state = worker.0.lock().unwrap();
                    while !state.update.closed {
                        if state.standby {
                            state = worker.1.wait(state).unwrap();
                            continue;
                        }
                        if state.revision != applied {
                            break;
                        }
                        state = worker.1.wait(state).unwrap();
                    }
                    applied = state.revision;
                    let update = state.update.clone();
                    let closed = update.closed;
                    drop(state);
                    write(update);
                    if closed {
                        break;
                    }
                }
                drop(write);
                worker.0.lock().unwrap().done = true;
                worker.1.notify_all();
            })?;
        Ok(Self { shared })
    }

    pub fn title(&self, title: &str) {
        self.update(|state| {
            // An unchanged reading also retries an Explorer endpoint that recovered.
            if state.title != title {
                state.title = title.to_owned();
            }
            true
        });
    }

    /// A new sample: the tooltip and the load a live icon shows.
    #[cfg(test)]
    pub fn reading(&self, title: &str, load: u8, caution: u8, danger: u8) {
        self.reading_with(title, load, caution, danger, None, true);
    }

    /// A new sample, with a short figure a number icon shows instead of
    /// the load's digits and whether its bar is drawn.
    pub fn reading_with(
        &self,
        title: &str,
        load: u8,
        caution: u8,
        danger: u8,
        number: Option<&str>,
        bar: bool,
    ) {
        self.update(|state| {
            let number = number.map(str::to_owned);
            let changed = state.title != title
                || state.load != Some(load)
                || state.caution != caution
                || state.danger != danger
                || state.number != number
                || state.bar != bar;
            if !changed {
                return false;
            }
            state.title = title.to_owned();
            state.load = Some(load);
            state.caution = caution;
            state.danger = danger;
            state.number = number;
            state.bar = bar;
            state.recent.rotate_left(1);
            *state.recent.last_mut().unwrap() = Some(load);
            true
        });
    }

    /// The icon's look and whether the system tooltip shows.
    pub fn style(&self, look: crate::settings::TrayIcon, tip: bool) {
        self.update(|state| {
            if state.look == look && state.tip == tip {
                return false;
            }
            state.look = look;
            state.tip = tip;
            true
        });
    }

    /// The taskbar's theme, which a live icon's glyph follows.
    pub fn taskbar(&self, light: bool) {
        self.update(|state| {
            if state.light == light {
                return false;
            }
            state.light = light;
            true
        });
    }

    pub fn badge(&self, badge: bool) {
        self.update(|state| {
            if state.badge == badge {
                return false;
            }
            state.badge = badge;
            true
        });
    }

    /// Shows a notification area balloon once and returns its sequence
    /// number, for clearing it when its display time ends.
    pub fn notice(&self, title: String, body: String) -> u64 {
        let mut state = self.shared.0.lock().unwrap();
        if state.update.closed {
            return 0;
        }
        state.notice_seq = state.notice_seq.wrapping_add(1);
        let seq = state.notice_seq;
        state.update.notice = Some(Notice { seq, title, body });
        state.revision = state.revision.wrapping_add(1);
        self.shared.1.notify_one();
        seq
    }

    /// Removes `seq`'s balloon if it is still the latest one.
    pub fn clear_notice(&self, seq: u64) {
        let mut state = self.shared.0.lock().unwrap();
        if state.update.closed
            || seq == 0
            || state.update.notice.as_ref().map(|notice| notice.seq) != Some(seq)
        {
            return;
        }
        state.notice_seq = state.notice_seq.wrapping_add(1);
        state.update.notice = Some(Notice {
            seq: state.notice_seq,
            title: String::new(),
            body: String::new(),
        });
        state.revision = state.revision.wrapping_add(1);
        self.shared.1.notify_one();
    }

    pub fn recreate(&self) {
        self.update(|state| {
            state.generation = state.generation.wrapping_add(1);
            true
        });
    }

    /// Keep the latest readings and Explorer restarts queued while Modern
    /// Standby is paused. On wake apply them even when only the icon is unchanged.
    pub fn set_standby(&self, paused: bool) {
        let mut state = self.shared.0.lock().unwrap();
        if state.standby != paused {
            state.standby = paused;
            state.revision = state.revision.wrapping_add(1);
            self.shared.1.notify_one();
        }
    }

    fn update(&self, update: impl FnOnce(&mut Update) -> bool) {
        let mut state = self.shared.0.lock().unwrap();
        if state.update.closed || !update(&mut state.update) {
            return;
        }
        state.revision = state.revision.wrapping_add(1);
        self.shared.1.notify_one();
    }

    pub fn shutdown(&self, budget: Duration) {
        let until = Instant::now() + budget;
        let mut state = self.shared.0.lock().unwrap();
        state.update.closed = true;
        self.shared.1.notify_all();
        while !state.done && Instant::now() < until {
            state = self
                .shared
                .1
                .wait_timeout(state, until.saturating_duration_since(Instant::now()))
                .unwrap()
                .0;
        }
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.shutdown(Duration::ZERO);
    }
}

#[cfg(test)]
mod tests {
    use super::{Update, Worker};
    use crate::settings::TrayIcon;
    use std::{
        sync::mpsc,
        time::{Duration, Instant},
    };

    fn initial() -> Update {
        Update {
            title: "initial".into(),
            ..Update::default()
        }
    }

    #[test]
    fn a_hung_shell_does_not_block_updates_and_only_the_latest_state_is_sent() {
        let (entered, waiting) = mpsc::channel();
        let (release, gate) = mpsc::channel();
        let (seen, results) = mpsc::channel();
        let mut first = true;
        let worker = Worker::spawn(initial(), move |update| {
            if first {
                first = false;
                entered.send(()).unwrap();
                let _ = gate.recv_timeout(Duration::from_secs(3));
            }
            seen.send(update).unwrap();
        })
        .unwrap();
        waiting.recv_timeout(Duration::from_secs(2)).unwrap();
        let started = Instant::now();
        for i in 0..20_000 {
            worker.title(&i.to_string());
        }
        for load in 0..=100 {
            worker.reading("19999", load, 80, 90);
        }
        worker.style(TrayIcon::Number, true);
        worker.taskbar(true);
        worker.badge(true);
        worker.recreate();
        assert!(started.elapsed() < Duration::from_millis(200));
        release.send(()).unwrap();
        assert_eq!(
            results.recv_timeout(Duration::from_secs(2)).unwrap().title,
            "initial"
        );
        let last = results.recv_timeout(Duration::from_secs(2)).unwrap();
        assert_eq!(last.title, "19999");
        assert!(last.badge && last.generation == 1);
        assert_eq!(last.load, Some(100));
        // Readings sent while the shell was busy still reach the columns.
        assert_eq!(last.recent, [95, 96, 97, 98, 99, 100].map(Some));
        assert!(last.look == TrayIcon::Number && last.tip && last.light);
        worker.shutdown(Duration::from_secs(1));
        assert!(results.recv_timeout(Duration::from_secs(2)).unwrap().closed);
    }

    #[test]
    fn each_notice_is_numbered_so_later_updates_do_not_repeat_it() {
        let (tx, rx) = mpsc::channel();
        let worker = Worker::spawn(initial(), move |update| {
            let _ = tx.send(update);
        })
        .unwrap();
        let wait = Duration::from_secs(2);
        let _ = rx.recv_timeout(wait).unwrap();
        let first_seq = worker.notice("Title".into(), "Body".into());
        let first = rx.recv_timeout(wait).unwrap().notice.expect("notice");
        assert_eq!(first.seq, 1);
        assert_eq!(first_seq, 1);
        assert_eq!(first.title, "Title");
        assert_eq!(first.body, "Body");
        worker.notice("Next".into(), "Other".into());
        let second = rx.recv_timeout(wait).unwrap().notice.expect("notice");
        assert_eq!(second.seq, 2);
        // Clearing by an old sequence does nothing; the current one empties it.
        worker.clear_notice(first_seq);
        assert!(rx.recv_timeout(Duration::from_millis(50)).is_err());
        worker.clear_notice(second.seq);
        let cleared = rx.recv_timeout(wait).unwrap().notice.expect("clear");
        assert_eq!(cleared.seq, 3);
        assert!(cleared.title.is_empty() && cleared.body.is_empty());
        worker.shutdown(wait);
    }

    #[test]
    fn standby_holds_updates_until_wake_and_still_shuts_down() {
        let (tx, rx) = mpsc::channel();
        let worker = Worker::spawn(initial(), move |update| {
            let _ = tx.send(update);
        })
        .unwrap();
        let wait = Duration::from_secs(2);
        let first = rx.recv_timeout(wait).unwrap();
        worker.set_standby(true);
        worker.reading("latest", 100, 80, 90);
        worker.recreate();
        assert!(rx.recv_timeout(Duration::from_millis(100)).is_err());
        worker.set_standby(false);
        let resumed = rx.recv_timeout(wait).unwrap();
        assert_eq!(resumed.title, "latest");
        assert_eq!(resumed.load, Some(100));
        assert_eq!((resumed.caution, resumed.danger), (80, 90));
        assert_ne!(resumed.generation, first.generation);
        worker.set_standby(true);
        worker.shutdown(wait);
        assert!(rx.recv_timeout(wait).unwrap().closed);
    }

    #[test]
    fn shutdown_has_a_deadline_while_the_shell_is_unresponsive() {
        let (entered, waiting) = mpsc::channel();
        let (release, gate) = mpsc::channel();
        let mut first = true;
        let worker = Worker::spawn(initial(), move |_| {
            if first {
                first = false;
                entered.send(()).unwrap();
                let _ = gate.recv_timeout(Duration::from_secs(3));
            }
        })
        .unwrap();
        waiting.recv_timeout(Duration::from_secs(2)).unwrap();
        let started = Instant::now();
        worker.shutdown(Duration::from_millis(20));
        assert!(started.elapsed() < Duration::from_millis(200));
        release.send(()).unwrap();
        worker.shutdown(Duration::from_secs(1));
    }
}
