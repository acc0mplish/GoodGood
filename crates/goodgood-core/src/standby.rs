//! Process-local power gate and the Modern Standby pause decision.
//!
//! The host's window notifications feed [`Standby`], a pure state machine over
//! the inputs that decide whether periodic sampling may run: Modern Standby
//! support, the console display state, whether this session is a connected
//! remote session, and suspend notifications. The process-local [`POWER`]
//! gate shares the decision with the sampler, hardware workers and background
//! clients; its epoch lets work that crossed a sleep/wake transition be
//! discarded instead of recorded.

use std::sync::atomic::{AtomicU64, Ordering};

pub(super) static POWER: Power = Power(AtomicU64::new(0));

#[derive(Default)]
pub(super) struct Power(AtomicU64);

/// Identifies one uninterrupted period of sampling.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Epoch(u64);

impl Power {
    pub(super) fn pause(&self, paused: bool) -> bool {
        // Odd epochs are paused. Duplicate notifications preserve the baseline.
        self.0
            .try_update(Ordering::AcqRel, Ordering::Acquire, |n| {
                (n & 1 != u64::from(paused)).then(|| n.wrapping_add(1))
            })
            .is_ok()
    }

    pub(super) fn active(&self) -> Option<Epoch> {
        let n = self.0.load(Ordering::Acquire);
        (n & 1 == 0).then_some(Epoch(n))
    }
}

/// Returns true when the pause state changed and the host must wake the
/// sampler and shell workers.
pub fn set_paused(paused: bool) -> bool {
    POWER.pause(paused)
}

/// The current sampling epoch, or None while sampling is paused.
pub fn active() -> Option<Epoch> {
    POWER.active()
}

/// Skip queued work and discard answers that crossed a power transition.
pub fn read<T>(sample: impl FnOnce() -> T) -> Option<T> {
    let epoch = active()?;
    let value = sample();
    epoch.current().then_some(value)
}

impl Epoch {
    pub fn current(self) -> bool {
        active() == Some(self)
    }
}

/// Display state reported by `GUID_CONSOLE_DISPLAY_STATE`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DisplayState {
    #[default]
    Unknown,
    Off,
    On,
    Dim,
}

/// Connection state of the process's own logon session.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SessionState {
    #[default]
    Unknown,
    Console,
    Remote,
    Disconnected,
}

impl SessionState {
    pub fn is_remote(self) -> bool {
        self == Self::Remote
    }
}

/// Inputs to the pause decision.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Inputs {
    pub modern_standby: bool,
    pub display: DisplayState,
    pub session: SessionState,
    pub suspended: bool,
}

impl Inputs {
    /// Whether periodic sampling must stop. A connected remote session has
    /// the client's display, so the console display turning off does not stop
    /// it; a real suspend stops everything.
    pub fn paused(&self) -> bool {
        self.suspended
            || (self.modern_standby
                && self.display == DisplayState::Off
                && !self.session.is_remote())
    }

    /// Whether Windows must be asked for the live session state before the
    /// display-off decision can be trusted.
    pub fn needs_session_query(&self) -> bool {
        self.modern_standby
            && !self.suspended
            && self.display == DisplayState::Off
            && self.session == SessionState::Unknown
    }
}

/// Window notifications and recovery checks applied to the decision state.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Event {
    Display(DisplayState),
    Session(SessionState),
    Suspend,
    Resume,
    /// Ask Windows for the session again (activation or a recovery check).
    Recheck,
    Closed,
}

/// Result of applying an event to [`Standby`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Transition {
    pub paused: bool,
    pub changed: bool,
    pub query_session: bool,
}

/// Pure state machine deciding whether sampling pauses.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Standby {
    modern_standby: bool,
    display: DisplayState,
    session: SessionState,
    suspended: bool,
}

impl Standby {
    pub fn new(modern_standby: bool) -> Self {
        Self {
            modern_standby,
            display: DisplayState::Unknown,
            session: SessionState::Unknown,
            suspended: false,
        }
    }

    pub fn inputs(&self) -> Inputs {
        Inputs {
            modern_standby: self.modern_standby,
            display: self.display,
            session: self.session,
            suspended: self.suspended,
        }
    }

    pub fn paused(&self) -> bool {
        self.inputs().paused()
    }

    pub fn display(&self) -> DisplayState {
        self.display
    }

    pub fn session(&self) -> SessionState {
        self.session
    }

    pub fn apply(&mut self, event: Event) -> Transition {
        let before = self.paused();
        let mut recheck = false;
        match event {
            Event::Display(state) => self.display = state,
            Event::Session(state) => self.session = state,
            Event::Suspend => self.suspended = true,
            Event::Resume => {
                self.suspended = false;
                recheck = true;
            }
            Event::Recheck => {
                // A timer tick or window activation proves the machine is awake.
                self.suspended = false;
                recheck = true;
            }
            Event::Closed => {
                self.display = DisplayState::Unknown;
                self.session = SessionState::Unknown;
                self.suspended = false;
            }
        }
        let inputs = self.inputs();
        let query_session = recheck || inputs.needs_session_query();
        let paused = inputs.paused();
        Transition {
            paused,
            changed: paused != before,
            query_session,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decision_follows_modern_standby_display_remote_and_suspend_inputs() {
        for display in [
            DisplayState::Unknown,
            DisplayState::Off,
            DisplayState::On,
            DisplayState::Dim,
        ] {
            for session in [
                SessionState::Unknown,
                SessionState::Console,
                SessionState::Remote,
                SessionState::Disconnected,
            ] {
                // Conventional desktops and S3-only PCs keep sampling with the
                // display off, for every session state.
                for suspended in [false, true] {
                    assert_eq!(
                        Inputs {
                            modern_standby: false,
                            display,
                            session,
                            suspended,
                        }
                        .paused(),
                        suspended
                    );
                    // A real suspend pauses even a connected remote session.
                    assert!(
                        Inputs {
                            modern_standby: true,
                            display,
                            session,
                            suspended: true,
                        }
                        .paused()
                    );
                }
                let expected = display == DisplayState::Off && !session.is_remote();
                assert_eq!(
                    Inputs {
                        modern_standby: true,
                        display,
                        session,
                        suspended: false,
                    }
                    .paused(),
                    expected
                );
            }
        }
    }

    #[test]
    fn remote_connection_keeps_sampling_while_the_console_display_stays_off() {
        let mut state = Standby::new(true);
        assert!(!state.paused());
        let transition = state.apply(Event::Display(DisplayState::Off));
        assert!(transition.paused && transition.changed && transition.query_session);
        state.apply(Event::Session(SessionState::Console));
        assert!(state.paused());
        // Connecting over Remote Desktop brings no power notification while
        // the console display remains off.
        let transition = state.apply(Event::Session(SessionState::Remote));
        assert!(!transition.paused && transition.changed && !transition.query_session);
        assert_eq!(
            state.apply(Event::Display(DisplayState::On)),
            Transition {
                paused: false,
                changed: false,
                query_session: false,
            }
        );
        assert_eq!(
            state.apply(Event::Display(DisplayState::Off)),
            Transition {
                paused: false,
                changed: false,
                query_session: false,
            }
        );
        // Disconnecting returns control to the console display, still off.
        let transition = state.apply(Event::Session(SessionState::Disconnected));
        assert!(transition.paused && transition.changed && !transition.query_session);
        let transition = state.apply(Event::Session(SessionState::Remote));
        assert!(!transition.paused && transition.changed);
        let transition = state.apply(Event::Session(SessionState::Console));
        assert!(transition.paused && transition.changed);
        let transition = state.apply(Event::Display(DisplayState::On));
        assert!(!transition.paused && transition.changed);
    }

    #[test]
    fn suspend_pauses_even_remote_and_resume_reevaluates_the_session() {
        let mut state = Standby::new(true);
        state.apply(Event::Display(DisplayState::Off));
        state.apply(Event::Session(SessionState::Remote));
        assert!(!state.paused());
        let transition = state.apply(Event::Suspend);
        assert!(transition.paused && transition.changed && !transition.query_session);
        let transition = state.apply(Event::Resume);
        assert!(!transition.paused && transition.changed && transition.query_session);
        // The connection may have changed while suspended: resolving console
        // with the display still off pauses again.
        let transition = state.apply(Event::Session(SessionState::Console));
        assert!(transition.paused && transition.changed);
    }

    #[test]
    fn unknown_session_while_display_is_off_asks_windows_and_can_resume() {
        let mut state = Standby::new(true);
        // Started with the console display already off: no session event has
        // arrived, so the host must query instead of staying paused forever.
        let transition = state.apply(Event::Display(DisplayState::Off));
        assert!(transition.query_session);
        let transition = state.apply(Event::Session(SessionState::Remote));
        assert!(!transition.paused && transition.changed && !transition.query_session);
        // A missed notification is recovered by asking Windows again.
        let transition = state.apply(Event::Recheck);
        assert!(transition.query_session && !transition.paused);
        let transition = state.apply(Event::Session(SessionState::Console));
        assert!(transition.paused && transition.changed);
        let transition = state.apply(Event::Recheck);
        assert!(transition.query_session && transition.paused && !transition.changed);
        let transition = state.apply(Event::Session(SessionState::Remote));
        assert!(!transition.paused && transition.changed);
        // A dimmed or lit display is on; closing the window clears the pause.
        assert!(!state.apply(Event::Display(DisplayState::Dim)).paused);
        state.apply(Event::Display(DisplayState::Off));
        state.apply(Event::Session(SessionState::Console));
        let transition = state.apply(Event::Closed);
        assert!(!transition.paused && transition.changed && !transition.query_session);
    }

    #[test]
    fn conventional_desktop_requests_no_session_query_for_the_display() {
        let mut state = Standby::new(false);
        let transition = state.apply(Event::Display(DisplayState::Off));
        assert!(!transition.paused && !transition.query_session);
        assert!(state.apply(Event::Suspend).paused);
        let transition = state.apply(Event::Resume);
        assert!(!transition.paused && transition.query_session);
    }

    #[test]
    fn recheck_clears_a_missed_resume_and_unknown_display_keeps_sampling() {
        let mut state = Standby::new(true);
        state.apply(Event::Display(DisplayState::On));
        state.apply(Event::Session(SessionState::Console));
        assert!(state.apply(Event::Suspend).paused);
        // A recovery check proves the machine is awake even without a resume.
        let transition = state.apply(Event::Recheck);
        assert!(!transition.paused && transition.changed && transition.query_session);
        assert!(!state.inputs().suspended);
        // Still inside a display-off standby: clearing suspend keeps it paused.
        state.apply(Event::Display(DisplayState::Off));
        assert!(state.apply(Event::Suspend).paused);
        let transition = state.apply(Event::Recheck);
        assert!(transition.paused && !transition.changed && transition.query_session);
        assert!(!state.inputs().suspended);
        // Re-registration delivers the same state once and does not recheck again.
        assert_eq!(
            state.apply(Event::Display(DisplayState::Off)),
            Transition {
                paused: true,
                changed: false,
                query_session: false,
            }
        );
        // A failed re-registration leaves the display unknown so sampling runs.
        let transition = state.apply(Event::Display(DisplayState::Unknown));
        assert_eq!(
            transition,
            Transition {
                paused: false,
                changed: true,
                query_session: false,
            }
        );
        // The next recheck tries the session and display again.
        let transition = state.apply(Event::Recheck);
        assert_eq!(
            transition,
            Transition {
                paused: false,
                changed: false,
                query_session: true,
            }
        );
    }

    #[test]
    fn a_conventional_desktop_recheck_also_clears_suspend() {
        let mut state = Standby::new(false);
        assert!(state.apply(Event::Suspend).paused);
        let transition = state.apply(Event::Recheck);
        assert!(!transition.paused && transition.changed && transition.query_session);
        assert!(!state.inputs().suspended);
    }

    #[test]
    fn power_gate_epochs_track_transitions_and_drop_crossing_reads() {
        let gate = Power::default();
        let before = gate.active().unwrap();
        assert!(!gate.pause(false));
        assert!(gate.pause(true));
        assert!(!gate.pause(true));
        assert_eq!(gate.active(), None);
        assert!(gate.pause(false));
        let after = gate.active().unwrap();
        assert_ne!(after, before);
    }
}
