//! Manual keep-awake timer: presets of 30 minutes, 1 hour, 2 hours or until
//! turned off, optionally keeping the display on. The timer is combined in
//! the power worker with the keep-awake requests of process rules and is
//! released when it expires, is turned off or GoodGood exits.
use super::*;
use goodgood_core::power::KeepAwake;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Preset {
    Minutes30,
    Hour1,
    Hours2,
    Indefinite,
}

pub(super) const PRESETS: [Preset; 4] = [
    Preset::Minutes30,
    Preset::Hour1,
    Preset::Hours2,
    Preset::Indefinite,
];

impl Preset {
    pub(super) fn key(self) -> &'static str {
        match self {
            Preset::Minutes30 => "30m",
            Preset::Hour1 => "1h",
            Preset::Hours2 => "2h",
            Preset::Indefinite => "indefinite",
        }
    }

    pub(super) fn parse(key: &str) -> Option<Self> {
        PRESETS.into_iter().find(|preset| preset.key() == key)
    }

    pub(super) fn label_key(self) -> &'static str {
        match self {
            Preset::Minutes30 => "shell.awake.presets.30m",
            Preset::Hour1 => "shell.awake.presets.1h",
            Preset::Hours2 => "shell.awake.presets.2h",
            Preset::Indefinite => "shell.awake.presets.indefinite",
        }
    }

    pub(super) fn duration(self) -> Option<Duration> {
        match self {
            Preset::Minutes30 => Some(Duration::from_secs(30 * 60)),
            Preset::Hour1 => Some(Duration::from_secs(60 * 60)),
            Preset::Hours2 => Some(Duration::from_secs(2 * 60 * 60)),
            Preset::Indefinite => None,
        }
    }
}

#[derive(Clone, Default)]
pub(in crate::frontend) struct AwakeReading {
    pub active: bool,
    pub display: bool,
    pub preset: String,
    pub remaining: String,
}

#[derive(Default, Clone)]
pub(in crate::frontend) struct Awake {
    pub preset: Option<Preset>,
    pub deadline: Option<Instant>,
    pub indefinite: bool,
    /// Keep the display on as well as preventing sleep.
    pub display: bool,
}

impl Awake {
    pub fn active(&self) -> bool {
        self.indefinite || self.deadline.is_some()
    }

    pub fn keep(&self) -> Option<KeepAwake> {
        if !self.active() {
            None
        } else if self.display {
            Some(KeepAwake::Display)
        } else {
            Some(KeepAwake::System)
        }
    }

    pub fn start(&mut self, preset: Preset, now: Instant) {
        self.preset = Some(preset);
        self.indefinite = preset == Preset::Indefinite;
        self.deadline = preset.duration().map(|duration| now + duration);
    }

    pub fn stop(&mut self) {
        self.preset = None;
        self.deadline = None;
        self.indefinite = false;
    }

    /// Ends a timed request once its deadline passed; returns whether it did.
    pub fn expire(&mut self, now: Instant) -> bool {
        if self.deadline.is_some_and(|deadline| deadline <= now) {
            self.stop();
            true
        } else {
            false
        }
    }

    pub fn remaining(&self, now: Instant) -> Option<Duration> {
        self.deadline
            .map(|deadline| deadline.saturating_duration_since(now))
    }

    pub fn remaining_text(&self, now: Instant) -> String {
        if self.indefinite {
            return label("shell.awake.indefinite");
        }
        let Some(left) = self.remaining(now) else {
            return String::new();
        };
        let seconds = left.as_secs();
        if seconds >= 3600 {
            let hours = seconds / 3600;
            let minutes = seconds % 3600 / 60;
            tr!(
                "shell.awake.remainingHoursMinutes",
                hours = hours,
                minutes = minutes
            )
        } else if seconds >= 60 {
            let minutes = seconds.div_ceil(60);
            tr!("shell.awake.remainingMinutes", minutes = minutes)
        } else {
            tr!("shell.awake.remainingSeconds", seconds = seconds.max(1))
        }
    }

    pub fn reading(&self, now: Instant) -> AwakeReading {
        AwakeReading {
            active: self.active(),
            display: self.display,
            preset: self
                .preset
                .map(|preset| preset.key().to_owned())
                .unwrap_or_default(),
            remaining: if self.active() {
                self.remaining_text(now)
            } else {
                String::new()
            },
        }
    }
}

impl Desktop {
    fn send_awake(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let keep = self.awake.keep();
        self.request("set_awake", json!({"keep": keep}), None, window, cx);
        self.refresh_tray(cx);
        cx.notify();
    }

    pub(in crate::frontend) fn awake_choice(
        &mut self,
        choice: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match choice {
            "off" => {
                self.awake.stop();
                self.send_awake(window, cx);
            }
            "display" => {
                self.awake.display = !self.awake.display;
                self.send_awake(window, cx);
            }
            preset => {
                if let Some(preset) = Preset::parse(preset) {
                    self.awake.start(preset, Instant::now());
                    self.send_awake(window, cx);
                }
            }
        }
    }

    pub(in crate::frontend) fn awake_stop(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.awake_choice("off", window, cx);
    }

    /// The quarter-second clock: releases an expired timer and refreshes the
    /// remaining-time label when the minute or the last minute changes.
    pub(in crate::frontend) fn tick_awake(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let now = Instant::now();
        if self.awake.expire(now) {
            self.request("set_awake", json!({"keep": null}), None, window, cx);
            self.refresh_tray(cx);
            return true;
        }
        if !self.awake.active() {
            return false;
        }
        let short = self
            .awake
            .remaining(now)
            .is_some_and(|left| left.as_secs() < 60);
        short || self.ui.ticks.is_multiple_of(60)
    }

    /// The status bar's elapsed-time control, lit while a timer is active.
    pub(in crate::frontend) fn awake_indicator(
        &self,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !self.awake.active() {
            return None;
        }
        let p = self.palette;
        let remaining = self.awake.remaining_text(Instant::now());
        let hint = label("shell.awake.turnOffHint");
        let text = tr!("shell.awake.remaining", time = remaining);
        Some(
            Button::new("status-awake")
                .flex()
                .items_center()
                .gap(px(5.))
                .h(px(20.))
                .my(px(-2.))
                .px(px(8.))
                .border_1()
                .border_color(p.accent.opacity(0.5))
                .rounded_full()
                .text_color(p.accent)
                .hover(move |s| s.bg(p.hover))
                .active(move |s| s.bg(p.press))
                .accessibility_label(hint.clone())
                .tooltip(move |window, cx| widgets::tooltip(hint.clone(), window, cx))
                .child(icon("TimerIcon", p.accent).size(px(12.)))
                .child(text)
                .on_click(cx.listener(|this, _, window, cx| this.awake_stop(window, cx)))
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::{Awake, PRESETS, Preset};
    use goodgood_core::power::KeepAwake;
    use std::time::{Duration, Instant};

    #[test]
    fn presets_round_trip_and_have_expected_lengths() {
        for preset in PRESETS {
            assert_eq!(Preset::parse(preset.key()), Some(preset));
            match preset {
                Preset::Minutes30 => {
                    assert_eq!(preset.duration(), Some(Duration::from_secs(1800)))
                }
                Preset::Hour1 => assert_eq!(preset.duration(), Some(Duration::from_secs(3600))),
                Preset::Hours2 => assert_eq!(preset.duration(), Some(Duration::from_secs(7200))),
                Preset::Indefinite => assert_eq!(preset.duration(), None),
            }
        }
        assert_eq!(Preset::parse("tomorrow"), None);
    }

    #[test]
    fn timer_expires_and_releases_the_request() {
        let now = Instant::now();
        let mut awake = Awake::default();
        assert_eq!(awake.keep(), None);
        assert!(!awake.active());
        awake.start(Preset::Minutes30, now);
        assert!(awake.active());
        assert_eq!(awake.keep(), Some(KeepAwake::System));
        assert_eq!(awake.remaining(now), Some(Duration::from_secs(1800)));
        assert!(!awake.expire(now + Duration::from_secs(1799)));
        assert!(awake.active());
        assert!(awake.expire(now + Duration::from_secs(1800)));
        assert!(!awake.active());
        assert_eq!(awake.keep(), None);
        assert!(!awake.expire(now + Duration::from_secs(4000)));
    }

    #[test]
    fn display_choice_upgrades_and_indefinite_stays_active() {
        let now = Instant::now();
        let mut awake = Awake::default();
        awake.start(Preset::Indefinite, now);
        assert!(awake.active());
        assert_eq!(awake.remaining(now), None);
        awake.display = true;
        assert_eq!(awake.keep(), Some(KeepAwake::Display));
        awake.display = false;
        assert_eq!(awake.keep(), Some(KeepAwake::System));
        awake.stop();
        assert!(!awake.active());
        assert_eq!(awake.keep(), None);
        // Stopping keeps the display preference for the next timer.
        awake.display = true;
        awake.start(Preset::Hour1, now);
        assert_eq!(awake.keep(), Some(KeepAwake::Display));
    }
}
