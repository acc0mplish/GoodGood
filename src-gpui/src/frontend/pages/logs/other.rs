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

impl Desktop {
    fn logs_other_cycle(&mut self, back: bool, window: &mut Window, cx: &mut Context<Self>) {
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
            self.logs_load_channels(cx);
        }
        self.logs.other_return = window.focused(cx);
        self.logs.other_open = true;
        self.form("logsChannelSearch", "", window, cx);
        if let Some(input) = self.forms.get("logsChannelSearch").cloned() {
            input.update(cx, |state, cx| state.focus(window, cx));
        }
        cx.notify();
    }

    pub(in crate::frontend) fn logs_close_other(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.logs.other_open = false;
        let target = self.logs.other_return.take();
        target.as_ref().unwrap_or(&self.focus).focus(window, cx);
        cx.notify();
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
        let Some(name) = filter_channels(available, &query).into_iter().next() else {
            return;
        };
        self.logs_action(LogsAction::OtherPick(name), window, cx);
    }

    fn logs_other_list(&self, filtered: Vec<String>, cx: &mut Context<Self>) -> AnyElement {
        let p = self.palette;
        let owner = cx.entity().downgrade();
        let list = uniform_list(
            "logs-channel-list",
            filtered.len(),
            move |range: Range<usize>, _, _| {
                range
                    .filter_map(|index| {
                        let name = filtered.get(index)?.clone();
                        let click = owner.clone();
                        let shown = channel_name(&name);
                        Some(
                            div()
                                .id(("logs-other-row", index))
                                .w_full()
                                .h(px(28.))
                                .flex()
                                .items_center()
                                .px(px(8.))
                                .rounded(px(4.))
                                .cursor_pointer()
                                .role(Role::ListBoxOption)
                                .aria_label(shown.clone())
                                .hover(move |s| s.bg(p.hover))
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
        .h(px(240.))
        .with_sizing_behavior(ListSizingBehavior::Auto)
        .track_scroll(&self.logs.other_scroll);
        div().h(px(240.)).child(list).into_any_element()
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
            .map(|available| filter_channels(available, &query));
        let body = match filtered.as_ref() {
            None => div()
                .text_color(p.muted)
                .child(label("logs.loading"))
                .into_any_element(),
            Some(list) if list.is_empty() => div()
                .text_color(p.muted)
                .child(label("logs.other.empty"))
                .into_any_element(),
            Some(list) => self.logs_other_list(list.clone(), cx),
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
        let has_pick = filtered.is_some_and(|list| !list.is_empty());
        let cancel = self
            .btn_small(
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
            .btn_small(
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
            .rounded(px(10.))
            .border_1()
            .border_color(p.stroke_strong)
            .bg(p.layer_strong)
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .capture_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                let key = event.keystroke.key.as_str();
                if key == "tab" {
                    cx.stop_propagation();
                    this.logs_other_cycle(event.keystroke.modifiers.shift, window, cx);
                } else if key == "escape" {
                    cx.stop_propagation();
                    this.act(Action::Logs(LogsAction::OtherClose), window, cx);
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
        div()
            .id("logs-other-overlay")
            .absolute()
            .inset_0()
            .occlude()
            .flex()
            .items_center()
            .justify_center()
            .bg(theme::token("scrim", p.dark).opacity(0.45))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| {
                    this.act(Action::Logs(LogsAction::OtherClose), window, cx)
                }),
            )
            .child(card)
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::filter_channels;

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
}
