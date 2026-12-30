//! The chooser for reading another log channel on this computer.
use super::helpers::channel_name;
use super::*;
use widgets::{Field, Tone};

/// Channels whose name contains `query`, ignoring case.
pub(super) fn filter_channels(available: &[String], query: &str) -> Vec<String> {
    let query = query.trim().to_lowercase();
    if query.is_empty() {
        return available.to_vec();
    }
    available
        .iter()
        .filter(|name| name.to_lowercase().contains(&query))
        .cloned()
        .collect()
}

fn selected_row(selected: Option<usize>, len: usize) -> Option<usize> {
    let last = len.checked_sub(1)?;
    Some(selected.unwrap_or(0).min(last))
}

fn move_selection(selected: Option<usize>, len: usize, by: isize) -> Option<usize> {
    let current = selected_row(selected, len)?;
    model::step(len, Some(current), by)
}

fn filtered_channels(cache: &ChannelCache, available: &[String], query: &str) -> Arc<Vec<String>> {
    let mut cache = cache.borrow_mut();
    if let Some((kept, list)) = cache.as_ref()
        && kept == query
    {
        return Arc::clone(list);
    }
    let list = Arc::new(filter_channels(available, query));
    *cache = Some((query.to_owned(), Arc::clone(&list)));
    list
}

impl Desktop {
    pub(in crate::frontend) fn logs_other_cycle(
        &mut self,
        back: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut handles: Vec<FocusHandle> = self
            .forms
            .get("logsChannelSearch")
            .map(|input| input.read(cx).focus_handle(cx))
            .into_iter()
            .collect();
        handles.push(self.focus_for("logsOtherCancel", cx));
        handles.push(self.focus_for("logsOtherOpen", cx));
        let len = handles.len();
        let at = window
            .focused(cx)
            .and_then(|handle| handles.iter().position(|kept| *kept == handle));
        let step = if back { len - 1 } else { 1 };
        let next = at.map_or(if back { len - 1 } else { 0 }, |index| (index + step) % len);
        if let Some(handle) = handles.get(next) {
            handle.focus(window, cx);
        }
    }

    pub(in crate::frontend) fn logs_open_other(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.logs.available_channels.is_none() {
            self.logs_load_channels(window, cx);
        }
        self.logs.other_return = window.focused(cx);
        self.logs.other_open = true;
        self.logs.other_selected = None;
        self.logs
            .other_scroll
            .scroll_to_item(0, ScrollStrategy::Top);
        self.form("logsChannelSearch", "", window, cx);
        if let Some(input) = self.forms.get("logsChannelSearch").cloned() {
            input.update(cx, |state, cx| state.focus(window, cx));
            let subscription = cx.subscribe_in(&input, window, |this, _, event, _, cx| {
                if matches!(event, InputEvent::Change) {
                    this.logs_other_query_changed(cx);
                }
            });
            self.logs.other_input = Some(subscription);
        }
        cx.notify();
    }

    pub(in crate::frontend) fn logs_close_other(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.logs.other_open = false;
        self.logs.other_input = None;
        let target = self.logs.other_return.take();
        target.as_ref().unwrap_or(&self.focus).focus(window, cx);
        cx.notify();
    }

    fn logs_other_query_changed(&mut self, cx: &mut Context<Self>) {
        self.logs.other_selected = None;
        self.logs
            .other_scroll
            .scroll_to_item(0, ScrollStrategy::Top);
        cx.notify();
    }

    fn logs_other_move(&mut self, by: isize, cx: &mut Context<Self>) {
        let query = self
            .forms
            .get("logsChannelSearch")
            .map_or_else(String::new, |input| input.read(cx).value().to_string());
        let Some(available) = self.logs.available_channels.as_ref() else {
            return;
        };
        let len = filtered_channels(&self.logs.other_filtered, available, &query).len();
        if let Some(next) = move_selection(self.logs.other_selected, len, by) {
            self.logs.other_selected = Some(next);
            self.logs
                .other_scroll
                .scroll_to_item(next, ScrollStrategy::Nearest);
            cx.notify();
        }
    }

    pub(in crate::frontend) fn logs_confirm_other(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let query = self
            .forms
            .get("logsChannelSearch")
            .map_or_else(String::new, |input| input.read(cx).value().to_string());
        let Some(available) = self.logs.available_channels.as_ref() else {
            return;
        };
        let list = filtered_channels(&self.logs.other_filtered, available, &query);
        let Some(index) = selected_row(self.logs.other_selected, list.len()) else {
            return;
        };
        let Some(name) = list.get(index).cloned() else {
            return;
        };
        self.logs_action(LogsAction::OtherPick(name), window, cx);
    }

    fn logs_other_list(&self, filtered: Arc<Vec<String>>, cx: &mut Context<Self>) -> AnyElement {
        let p = self.palette;
        let owner = cx.entity().downgrade();
        let base = self.logs.other_scroll.0.borrow().base_handle.clone();
        let total = filtered.len();
        let selected_state = self.logs.other_selected;
        let list = uniform_list(
            "logs-channel-list",
            total,
            move |range: Range<usize>, _, _| {
                range
                    .filter_map(|index| {
                        let name = filtered.get(index)?.clone();
                        let click = owner.clone();
                        let shown = channel_name(&name);
                        let selected = selected_row(selected_state, total) == Some(index);
                        Some(
                            div()
                                .id(("logs-other-row", index))
                                .w_full()
                                .h(px(30.))
                                .text_size(theme::font(13.))
                                .line_height(relative(1.4))
                                .flex()
                                .items_center()
                                .px(px(8.))
                                .rounded(px(4.))
                                .cursor_pointer()
                                .role(Role::ListBoxOption)
                                .aria_selected(selected)
                                .aria_label(shown.clone())
                                .when(selected, |d| d.bg(p.hover_strong))
                                .when(!selected, |d| d.hover(move |s| s.bg(p.hover)))
                                .child(shown)
                                .on_click(move |_, window, cx| {
                                    if let Some(view) = click.upgrade() {
                                        view.update(cx, |this, cx| {
                                            let action = LogsAction::OtherPick(name.clone());
                                            this.act(Action::Logs(action), window, cx);
                                        });
                                    }
                                }),
                        )
                    })
                    .collect::<Vec<_>>()
            },
        )
        .size_full()
        .with_sizing_behavior(ListSizingBehavior::Auto)
        .track_scroll(&self.logs.other_scroll);
        div()
            .id("logs-other-list")
            .role(Role::ListBox)
            .relative()
            .h(px(240.))
            .border_1()
            .border_color(p.stroke)
            .rounded(px(8.))
            .overflow_hidden()
            .child(list)
            .child(scrollbar::scrollbar("logs-other-scrollbar", &base, p.dark))
            .into_any_element()
    }

    pub(in crate::frontend) fn logs_other_dialog(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let p = self.palette;
        let query = self
            .forms
            .get("logsChannelSearch")
            .map_or_else(String::new, |input| input.read(cx).value().to_string());
        let filtered = self
            .logs
            .available_channels
            .as_ref()
            .map(|available| filtered_channels(&self.logs.other_filtered, available, &query));
        let body = match filtered.as_ref() {
            None => div()
                .text_color(p.muted)
                .child(label("logs.loading"))
                .into_any_element(),
            Some(list) if list.is_empty() => div()
                .text_color(p.muted)
                .child(label("logs.other.empty"))
                .into_any_element(),
            Some(list) => self.logs_other_list(Arc::clone(list), cx),
        };
        let search = self.forms.get("logsChannelSearch").map(|state| {
            self.text_field(
                state,
                widgets::input(state),
                Field::Boxed,
                label("logs.other.search").into(),
                true,
                window,
                cx,
            )
        });
        let has_pick = filtered.as_ref().is_some_and(|list| !list.is_empty());
        let cancel = self
            .btn(
                "logs-other-cancel",
                label("common.cancel"),
                None,
                Tone::Plain,
            )
            .track_focus(&self.focus_for("logsOtherCancel", cx))
            .on_click(cx.listener(|this, _, window, cx| {
                this.act(Action::Logs(LogsAction::OtherClose), window, cx)
            }));
        let open = self
            .btn(
                "logs-other-open",
                label("logs.file.open"),
                None,
                Tone::Accent,
            )
            .track_focus(&self.focus_for("logsOtherOpen", cx))
            .disabled(!has_pick)
            .on_click(cx.listener(|this, _, window, cx| {
                this.act(Action::Logs(LogsAction::OtherConfirm), window, cx)
            }));
        let card = div()
            .id("logs-other-dialog")
            .w(px(440.))
            .max_h(px(540.))
            .flex()
            .flex_col()
            .gap(px(12.))
            .p(px(16.))
            .rounded(px(8.))
            .border_1()
            .border_color(p.stroke_strong)
            .bg(widgets::solid(p.flyout))
            .shadow(widgets::flyout_shadow(p.dark))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .capture_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                let key = event.keystroke.key.as_str();
                if key == "tab" {
                    cx.stop_propagation();
                    this.logs_other_cycle(event.keystroke.modifiers.shift, window, cx);
                } else if key == "escape" {
                    cx.stop_propagation();
                    this.act(Action::Logs(LogsAction::OtherClose), window, cx);
                } else if key == "up" || key == "down" {
                    cx.stop_propagation();
                    let by = if key == "up" { -1 } else { 1 };
                    this.logs_other_move(by, cx);
                } else if key == "enter" && this.logs_filter_typing(window, cx) {
                    cx.stop_propagation();
                    this.act(Action::Logs(LogsAction::OtherConfirm), window, cx);
                }
            }))
            .child(
                div()
                    .text_size(theme::font(15.))
                    .font_weight(theme::LABEL_WEIGHT)
                    .child(label("logs.other.title")),
            )
            .when_some(search, |card, search| card.child(search))
            .child(body)
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap(px(8.))
                    .child(cancel)
                    .child(open),
            );
        self.logs_dialog_layer("logs-other-overlay", card, LogsAction::OtherClose, cx)
    }
}

#[cfg(test)]
mod tests {
    use super::{filter_channels, filtered_channels, move_selection, selected_row};
    use std::cell::RefCell;
    use std::sync::Arc;

    #[test]
    fn filtering_channels_ignores_case_and_keeps_order() {
        let all = vec![
            "Application".to_owned(),
            "Microsoft-Windows-PowerShell/Operational".to_owned(),
            "System".to_owned(),
        ];
        assert_eq!(filter_channels(&all, ""), all);
        assert_eq!(filter_channels(&all, "  sys "), ["System"]);
        assert_eq!(filter_channels(&all, "POWERSHELL"), [all[1].clone()]);
        assert!(filter_channels(&all, "missing").is_empty());
    }

    #[test]
    fn arrow_keys_move_the_chosen_row_within_the_list() {
        assert_eq!(selected_row(None, 3), Some(0));
        assert_eq!(selected_row(Some(9), 3), Some(2));
        assert_eq!(move_selection(Some(0), 3, 1), Some(1));
        assert_eq!(move_selection(Some(2), 3, 1), Some(2));
        assert_eq!(move_selection(Some(2), 3, -1), Some(1));
        assert_eq!(move_selection(Some(9), 3, 1), Some(2));
        assert_eq!(move_selection(None, 0, 1), None);
    }

    #[test]
    fn a_new_query_starts_at_the_first_row_and_reuses_a_cached_list() {
        let all = vec![
            "Application".to_owned(),
            "Microsoft-Windows-PowerShell/Operational".to_owned(),
            "System".to_owned(),
        ];
        let cache = RefCell::new(None);
        let first = filtered_channels(&cache, &all, "");
        assert_eq!(selected_row(None, first.len()), Some(0));
        assert_eq!(first.first().map(String::as_str), Some("Application"));
        let same = filtered_channels(&cache, &all, "");
        assert!(Arc::ptr_eq(&first, &same));
        let narrowed = filtered_channels(&cache, &all, "sys");
        assert_eq!(narrowed.as_slice(), ["System"]);
        assert_eq!(selected_row(None, narrowed.len()), Some(0));
    }
}
