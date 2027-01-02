//! Capture pause state and history storage limits.

/// The smallest capture history limit offered in settings.
pub const CAPTURE_MIN: usize = 100;
/// The largest capture history limit offered in settings.
pub const CAPTURE_MAX: usize = 10_000;
/// The default capture history limit; matches the previous fixed cap.
pub const CAPTURE_DEFAULT: usize = 400;

/// Clamps a saved or typed capture limit to the offered range.
pub fn clamp_limit(limit: usize) -> usize {
    limit.clamp(CAPTURE_MIN, CAPTURE_MAX)
}

/// Runtime capture settings: whether new exchanges are recorded, how many
/// exchanges are kept and when the last exchange was recorded.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CaptureState {
    pub paused: bool,
    pub limit: usize,
    pub clear_on_start: bool,
    pub last_recorded_at: Option<u64>,
}

impl Default for CaptureState {
    fn default() -> Self {
        Self {
            paused: false,
            limit: CAPTURE_DEFAULT,
            clear_on_start: false,
            last_recorded_at: None,
        }
    }
}

impl CaptureState {
    /// Applies the configured limit and clear-on-start option; returns the
    /// limit in effect.
    pub fn configure(&mut self, limit: usize, clear_on_start: bool) -> usize {
        self.limit = clamp_limit(limit);
        self.clear_on_start = clear_on_start;
        self.limit
    }

    pub fn set_paused(&mut self, paused: bool) -> bool {
        if self.paused == paused {
            return false;
        }
        self.paused = paused;
        true
    }

    /// Whether a new exchange should be added to the history.
    pub fn recording(&self) -> bool {
        !self.paused
    }

    pub fn recorded(&mut self, time: u64) {
        self.last_recorded_at = Some(time);
    }

    /// Clearing the history leaves the pause state and the configured limit
    /// untouched, and forgets the last recorded time because nothing remains.
    pub fn cleared(&mut self) {
        self.last_recorded_at = None;
    }

    /// Starting or stopping the proxy resumes recording.
    pub fn resumed(&mut self) -> bool {
        self.set_paused(false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn limits_clamp_to_the_offered_range() {
        assert_eq!(CAPTURE_DEFAULT, 400);
        assert_eq!(clamp_limit(0), CAPTURE_MIN);
        assert_eq!(clamp_limit(5), CAPTURE_MIN);
        assert_eq!(clamp_limit(100), 100);
        assert_eq!(clamp_limit(400), 400);
        assert_eq!(clamp_limit(10_000), 10_000);
        assert_eq!(clamp_limit(99_999), CAPTURE_MAX);
    }

    #[test]
    fn pause_only_stops_recording_and_clear_keeps_pause() {
        let mut capture = CaptureState::default();
        assert!(capture.recording());
        assert!(capture.set_paused(true));
        assert!(!capture.recording());
        assert!(!capture.set_paused(true));
        capture.recorded(123);
        assert_eq!(capture.last_recorded_at, Some(123));
        capture.cleared();
        assert_eq!(capture.last_recorded_at, None);
        assert!(capture.paused);
        assert!(capture.resumed());
        assert!(capture.recording());
        assert_eq!(capture.configure(50, true), CAPTURE_MIN);
        assert_eq!(capture.limit, CAPTURE_MIN);
        assert!(capture.clear_on_start);
    }
}
