//! The selected event's details, built in the next step.
use super::*;

impl Desktop {
    pub(super) fn logs_details(
        &mut self,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        None
    }
}
