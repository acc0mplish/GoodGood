//! The logs page's view: the events it reads and their details.
use super::*;

impl Desktop {
    pub(in crate::frontend) fn logs_view(
        &mut self,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> AnyElement {
        let p = self.palette;
        div()
            .size_full()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(12.))
            .px(px(24.))
            .child(icon("NotesIcon", p.muted).size(px(40.)))
            .child(div().text_color(p.muted).child(label("logs.empty")))
            .into_any_element()
    }
}
