//! The logs page: what it has read and what its controls do.
use super::*;

mod model;

/// The preference that shows the logs page; on until turned off.
pub(super) const LOGS_PREFERENCE: &str = "logs.page";

impl Desktop {
    /// Whether the logs page is turned on (`logs.page`, on until turned off).
    pub(in crate::frontend) fn logs_enabled(&self) -> bool {
        self.prefs.get(LOGS_PREFERENCE, true)
    }
    /// Turns the page on or off. Off, a page that is shown moves to the first.
    pub(in crate::frontend) fn set_logs_page(
        &mut self,
        on: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.prefs.set(LOGS_PREFERENCE, on);
        if !on && self.page == "logs" {
            self.act(Action::Page(PAGES[0].0.into()), window, cx);
        }
        cx.notify();
    }
}
