//! The log filter dialog, row menu and search help.
use super::helpers::channel_name;
use super::*;
use crate::frontend::logs::filter::{
    self as lf, DateError, HelpChoice, IdError, help_choices, help_visible, insert_help,
};
use std::collections::HashMap;
use widgets::{Field, Tone};

fn top_providers(events: &[Event], selected: &[String]) -> Vec<(String, usize)> {
    let mut counts: HashMap<&str, usize> = HashMap::new();
    for event in events {
        *counts.entry(&event.provider).or_insert(0) += 1;
    }
    let mut list: Vec<(String, usize)> =
        counts.into_iter().map(|(n, c)| (n.to_owned(), c)).collect();
    list.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    list.truncate(30);
    for name in selected {
        if !list.iter().any(|(kept, _)| kept == name) {
            let count = events
                .iter()
                .filter(|event| &*event.provider == name.as_str())
                .count();
            list.push((name.clone(), count));
        }
    }
    list
}

fn mark(errors: &mut [Option<&'static str>; 3], slot: usize, error: &'static str) {
    if let Some(cell) = errors.get_mut(slot) {
        *cell = Some(error);
    }
}

fn parse_field(text: &str, slot: usize, errors: &mut [Option<&'static str>; 3]) -> Option<i64> {
    let error = match lf::parse_date(text) {
        Ok(ms) => return Some(ms),
        Err(DateError::Format) => "logs.filterDialog.error.dateFormat",
        Err(DateError::Missing) => "logs.filterDialog.error.dateMissing",
        Err(DateError::Reversed) => "logs.filterDialog.error.dateReversed",
    };
    mark(errors, slot, error);
    None
}

fn row_menu(id: u16, provider: &str, time: i64, group: Option<usize>) -> Vec<MenuItem> {
    let mut items = vec![
        MenuItem::new(
            label("logs.menu.onlyId"),
            Action::Logs(LogsAction::Only(model::Tag::Id(id, id))),
        ),
        MenuItem::new(
            label("logs.menu.withoutId"),
            Action::Logs(LogsAction::Only(model::Tag::WithoutId(id))),
        ),
        MenuItem::new(
            label("logs.menu.onlyProvider"),
            Action::Logs(LogsAction::Only(model::Tag::Provider(provider.to_owned()))),
        ),
        MenuItem::new(
            label("logs.menu.withoutProvider"),
            Action::Logs(LogsAction::Only(model::Tag::WithoutProvider(
                provider.to_owned(),
            ))),
        ),
        MenuItem::new(
            label("logs.menu.around"),
            Action::Logs(LogsAction::Around(time)),
        ),
        MenuItem::separator(),
        MenuItem::new(
            label("logs.menu.copyId"),
            Action::Copy(id.to_string(), "logs.column.id"),
        )
        .icon("CopyIcon"),
    ];
    if let Some(row) = group {
        items.push(MenuItem::new(
            label("logs.menu.openGroup"),
            Action::Logs(LogsAction::OpenGroup(row)),
        ));
    }
    items
}

impl Desktop {
    /// The open logs dialog, drawn over the whole window.
    pub(in crate::frontend) fn logs_dialog(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !self.logs_dialog_open() {
            None
        } else if self.logs.other_open {
            Some(self.logs_other_dialog(window, cx))
        } else {
            Some(self.logs_filter_dialog(window, cx))
        }
    }
    pub(in crate::frontend) fn logs_dialog_open(&self) -> bool {
        self.page == "logs" && (self.logs.filter_open || self.logs.other_open)
    }

    pub(in crate::frontend) fn logs_close_dialogs(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.logs.filter_open {
            self.logs_close_filter(window, cx);
        } else if self.logs.other_open {
            self.logs_close_other(window, cx);
        }
    }

    pub(in crate::frontend) fn logs_open_filter(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let narrow = &self.logs.conditions.narrow;
        let (id_text, providers) = (
            lf::format_ids(&narrow.ids, &narrow.without_ids),
            narrow.providers.clone(),
        );
        let (start_text, end_text) = match self.logs.period {
            model::Period::Custom(from, to) => (lf::format_local(from), lf::format_local(to)),
            _ => (String::new(), String::new()),
        };
        self.form("logsFilterId", &id_text, window, cx);
        self.form("logsFilterStart", &start_text, window, cx);
        self.form("logsFilterEnd", &end_text, window, cx);
        self.form("logsPresetName", "", window, cx);
        self.logs.preset_error = None;
        self.logs.filter_providers = providers;
        self.logs.filter_provider_choices = if self.logs.view == model::View::Key {
            Vec::new()
        } else {
            top_providers(&self.logs.events, &self.logs.filter_providers)
        };
        self.logs.filter_errors = [None; 3];
        self.logs.filter_return = window.focused(cx);
        self.logs.filter_open = true;
        let k = if self.logs.view == model::View::Key {
            "logsFilterStart"
        } else {
            "logsFilterId"
        };
        if let Some(input) = self.forms.get(k).cloned() {
            input.update(cx, |state, cx| state.focus(window, cx));
        }
        cx.notify();
    }

    pub(in crate::frontend) fn logs_toggle_provider(
        &mut self,
        name: String,
        cx: &mut Context<Self>,
    ) {
        let list = &mut self.logs.filter_providers;
        if let Some(at) = list.iter().position(|kept| kept == &name) {
            list.remove(at);
        } else {
            list.push(name);
        }
        cx.notify();
    }

    pub(crate) fn logs_close_filter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.logs.filter_open = false;
        self.logs.filter_errors = [None; 3];
        self.logs.preset_error = None;
        self.logs_restore_filter_focus(window, cx);
        cx.notify();
    }

    /// Saves the dialog's ID and source selection together with the current
    /// levels and search text under the typed name. No file path or channel
    /// is stored.
    pub(in crate::frontend) fn logs_save_preset(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let _ = window;
        let name = self
            .forms
            .get("logsPresetName")
            .map(|input| input.read(cx).value().trim().to_owned())
            .unwrap_or_default();
        if name.is_empty() {
            self.logs.preset_error = Some("logs.filterDialog.presetNameRequired");
            cx.notify();
            return;
        }
        let id_text = self
            .forms
            .get("logsFilterId")
            .map(|input| input.read(cx).value().to_string())
            .unwrap_or_default();
        let (ids, without_ids) = match lf::parse_ids(&id_text) {
            Ok(parsed) => parsed,
            Err(IdError::Number) => {
                self.logs.preset_error = Some("logs.filterDialog.error.idNumber");
                cx.notify();
                return;
            }
            Err(IdError::Range) => {
                self.logs.preset_error = Some("logs.filterDialog.error.idRange");
                cx.notify();
                return;
            }
            Err(IdError::Many) => {
                self.logs.preset_error = Some("logs.filterDialog.error.idMany");
                cx.notify();
                return;
            }
        };
        let mut preset = model::Preset::from_conditions(name, &self.logs.conditions);
        preset.ids = ids;
        preset.without_ids = without_ids;
        preset.providers = self.logs.filter_providers.clone();
        match model::save_preset(&mut self.logs.presets, preset) {
            Ok(()) => {
                self.logs.preset_error = None;
                self.prefs
                    .set("logPresets", model::presets_value(&self.logs.presets));
                self.notify_toast(
                    widgets::ToastKind::Success,
                    label("logs.filterDialog.presetSaved"),
                );
            }
            Err(()) => {
                self.logs.preset_error = Some("logs.filterDialog.presetFull");
            }
        }
        cx.notify();
    }

    pub(in crate::frontend) fn logs_apply_preset(
        &mut self,
        name: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(preset) = self
            .logs
            .presets
            .iter()
            .find(|preset| preset.name == name)
            .cloned()
        else {
            return;
        };
        preset.apply(&mut self.logs.conditions);
        self.logs.filter_providers = preset.providers.clone();
        self.logs.filter_provider_choices = if self.logs.view == model::View::Key {
            Vec::new()
        } else {
            top_providers(&self.logs.events, &self.logs.filter_providers)
        };
        let id_text = lf::format_ids(&preset.ids, &preset.without_ids);
        if let Some(input) = self.forms.get("logsFilterId").cloned() {
            input.update(cx, |state, cx| state.set_value(id_text, window, cx));
        }
        self.logs_set_query(preset.query.clone(), window, cx);
        self.logs.preset_error = None;
        self.logs_close_filter(window, cx);
        self.logs_recompute(cx);
        cx.notify();
    }

    pub(in crate::frontend) fn logs_delete_preset(&mut self, name: &str, cx: &mut Context<Self>) {
        model::remove_preset(&mut self.logs.presets, name);
        self.prefs
            .set("logPresets", model::presets_value(&self.logs.presets));
        cx.notify();
    }

    fn logs_restore_filter_focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let target = self.logs.filter_return.take();
        target.as_ref().unwrap_or(&self.focus).focus(window, cx);
    }

    pub(in crate::frontend) fn logs_filter_cycle(
        &mut self,
        back: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let key_view = self.logs.view == model::View::Key;
        let keys = ["logsFilterId", "logsFilterStart", "logsFilterEnd"];
        let mut handles: Vec<FocusHandle> = keys
            .into_iter()
            .filter(|key| !key_view || *key != "logsFilterId")
            .filter_map(|key| self.forms.get(key))
            .map(|input| input.read(cx).focus_handle(cx))
            .collect();
        if !key_view {
            for (name, _) in self.logs.filter_provider_choices.clone() {
                handles.push(self.focus_for(&format!("logsFilterSource-{name}"), cx));
            }
        }
        handles.extend([
            self.focus_for("logsFilterCancel", cx),
            self.focus_for("logsFilterApply", cx),
        ]);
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

    pub(in crate::frontend) fn logs_apply_filter(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let value = |key: &str| {
            self.forms
                .get(key)
                .map_or_else(String::new, |input| input.read(cx).value().to_string())
        };
        let (id_text, start_text, end_text) = (
            value("logsFilterId"),
            value("logsFilterStart"),
            value("logsFilterEnd"),
        );
        let mut errors: [Option<&'static str>; 3] = [None; 3];
        let parsed_ids = match lf::parse_ids(&id_text) {
            Ok(parsed) => Some(parsed),
            Err(IdError::Number) => {
                mark(&mut errors, 0, "logs.filterDialog.error.idNumber");
                None
            }
            Err(IdError::Range) => {
                mark(&mut errors, 0, "logs.filterDialog.error.idRange");
                None
            }
            Err(IdError::Many) => {
                mark(&mut errors, 0, "logs.filterDialog.error.idMany");
                None
            }
        };
        let (start_text, end_text) = (start_text.trim(), end_text.trim());
        let mut range = None;
        if !start_text.is_empty() || !end_text.is_empty() {
            if start_text.is_empty() {
                mark(&mut errors, 1, "logs.filterDialog.error.dateBoth");
            }
            if end_text.is_empty() {
                mark(&mut errors, 2, "logs.filterDialog.error.dateBoth");
            }
            if !start_text.is_empty() && !end_text.is_empty() {
                let from = parse_field(start_text, 1, &mut errors);
                let to = parse_field(end_text, 2, &mut errors);
                if let (Some(from), Some(to)) = (from, to) {
                    if lf::validate_period(from, to).is_err() {
                        mark(&mut errors, 2, "logs.filterDialog.error.dateReversed");
                    } else {
                        range = Some((from, to));
                    }
                }
            }
        }
        if errors.iter().any(Option::is_some) {
            self.logs.filter_errors = errors;
            cx.notify();
            return;
        }
        let Some((ids, without_ids)) = parsed_ids else {
            return;
        };
        let old_period = self.logs.period;
        let providers = self.logs.filter_providers.clone();
        let narrow = &mut self.logs.conditions.narrow;
        narrow.ids = ids;
        narrow.without_ids = without_ids;
        narrow.providers = providers;
        self.logs.filter_errors = errors;
        self.logs.filter_open = false;
        self.logs_restore_filter_focus(window, cx);
        let period = model::applied_period(old_period, range, self.logs.file.is_some());
        if period != old_period {
            self.logs.period = period;
            self.logs_live_stop();
            self.logs_sync_range();
            self.logs_start(window, cx);
        } else {
            self.logs_recompute(cx);
        }
        cx.notify();
    }

    fn filter_field(
        &self,
        key: &str,
        hint: &'static str,
        error: Option<&'static str>,
        window: &Window,
        cx: &App,
    ) -> AnyElement {
        let p = self.palette;
        let mut column = div().flex().flex_col().gap(px(4.));
        if let Some(state) = self.forms.get(key) {
            column = column.child(self.text_field(
                state,
                widgets::input(state),
                Field::Boxed,
                label(hint).into(),
                true,
                window,
                cx,
            ));
        }
        if let Some(error) = error {
            column = column.child(
                div()
                    .text_size(theme::font(11.))
                    .text_color(p.danger)
                    .child(label(error)),
            );
        }
        column.into_any_element()
    }

    pub(in crate::frontend) fn logs_filter_typing(&self, window: &Window, cx: &App) -> bool {
        let key_view = self.logs.view == model::View::Key;
        let keys: &[&str] = if self.logs.other_open {
            &["logsChannelSearch"]
        } else if self.logs.filter_open {
            &[
                "logsFilterId",
                "logsFilterStart",
                "logsFilterEnd",
                "logsPresetName",
            ]
        } else {
            return false;
        };
        keys.iter()
            .filter(|key| !key_view || **key != "logsFilterId")
            .filter_map(|key| self.forms.get(*key))
            .any(|input| input.read(cx).focus_handle(cx).is_focused(window))
    }

    pub(in crate::frontend) fn logs_filter_dialog(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let p = self.palette;
        let errors = self.logs.filter_errors;
        let key_view = self.logs.view == model::View::Key;
        let heading = |key: &'static str| {
            div()
                .text_size(theme::font(12.))
                .text_color(p.muted)
                .child(label(key))
        };
        let id = div()
            .flex()
            .flex_col()
            .gap(px(4.))
            .child(heading("logs.filterDialog.id"))
            .child(self.filter_field(
                "logsFilterId",
                "logs.filterDialog.idHint",
                errors[0],
                window,
                cx,
            ));
        let start = div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .gap(px(4.))
            .child(heading("logs.filterDialog.start"))
            .child(self.filter_field(
                "logsFilterStart",
                "logs.filterDialog.dateHint",
                errors[1],
                window,
                cx,
            ));
        let end = div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .gap(px(4.))
            .child(heading("logs.filterDialog.end"))
            .child(self.filter_field(
                "logsFilterEnd",
                "logs.filterDialog.dateHint",
                errors[2],
                window,
                cx,
            ));
        let choices = &self.logs.filter_provider_choices;
        let scroll =
            window.use_keyed_state("logs-filter-sources-scroll", cx, |_, _| ScrollHandle::new());
        let scroll = scroll.read(cx).clone();
        let mut list = div()
            .id("logs-filter-sources")
            .flex()
            .flex_col()
            .max_h(px(150.))
            .overflow_y_scroll()
            .track_scroll(&scroll)
            .p(px(4.))
            .pr(px(4. + scrollbar::SIZE))
            .border_1()
            .border_color(p.stroke)
            .rounded(px(8.))
            .text_size(theme::font(13.))
            .line_height(relative(1.4))
            .on_scroll(|_, _, cx| cx.stop_propagation());
        if choices.is_empty() {
            list = list.child(
                div()
                    .px(px(8.))
                    .text_color(p.muted)
                    .child(label("logs.filterDialog.noSources")),
            );
        }
        for (name, count) in choices {
            let selected = self.logs.filter_providers.contains(name);
            let picked = name.to_string();
            list = list.child(
                Button::new(SharedString::from(format!("logs-filter-source-{name}")))
                    .track_focus(&self.focus_for(&format!("logsFilterSource-{name}"), cx))
                    .w_full()
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .h(px(30.))
                    .px(px(8.))
                    .rounded(px(4.))
                    .text_size(theme::font(13.))
                    .line_height(relative(1.4))
                    .role(Role::CheckBox)
                    .aria_toggled(if selected {
                        Toggled::True
                    } else {
                        Toggled::False
                    })
                    .accessibility_label(name.to_string())
                    .hover(move |style| style.bg(p.hover))
                    .child(self.check_box(selected, false))
                    .child(div().flex_1().min_w_0().truncate().child(name.to_string()))
                    .child(
                        div()
                            .text_size(theme::font(11.))
                            .text_color(p.faint)
                            .child(theme::count(*count as f64)),
                    )
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.act(
                            Action::Logs(LogsAction::FilterProvider(picked.clone())),
                            window,
                            cx,
                        )
                    })),
            );
        }
        list = list.child(scrollbar::scrollbar(
            "logs-filter-sources-scrollbar",
            &scroll,
            p.dark,
        ));
        let presets = self.logs.presets.clone();
        let mut preset_list = div()
            .id("logs-presets")
            .flex()
            .flex_col()
            .gap(px(2.))
            .max_h(px(120.))
            .overflow_y_scroll()
            .on_scroll(|_, _, cx| cx.stop_propagation());
        if presets.is_empty() {
            preset_list = preset_list.child(
                div()
                    .px(px(8.))
                    .py(px(4.))
                    .text_size(theme::font(12.))
                    .text_color(p.muted)
                    .child(label("logs.filterDialog.noPresets")),
            );
        }
        for preset in presets {
            let name = preset.name.clone();
            let apply_name = name.clone();
            let delete_name = name.clone();
            preset_list = preset_list.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .child(
                        Button::new(SharedString::from(format!("logs-preset-{name}")))
                            .flex_1()
                            .min_w_0()
                            .h(px(28.))
                            .px(px(8.))
                            .rounded(px(4.))
                            .flex()
                            .items_center()
                            .text_size(theme::font(12.))
                            .text_color(p.ink)
                            .hover(move |style| style.bg(p.hover))
                            .child(div().flex_1().min_w_0().truncate().child(name.clone()))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.act(
                                    Action::Logs(LogsAction::PresetApply(apply_name.clone())),
                                    window,
                                    cx,
                                )
                            })),
                    )
                    .child(
                        Button::new(SharedString::from(format!("logs-preset-delete-{name}")))
                            .h(px(28.))
                            .px(px(6.))
                            .rounded(px(4.))
                            .flex()
                            .items_center()
                            .hover(move |style| style.bg(p.hover))
                            .accessibility_label(label("logs.filterDialog.presetDelete"))
                            .child(icon("TrashIcon", p.muted).size(px(13.)))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.act(
                                    Action::Logs(LogsAction::PresetDelete(delete_name.clone())),
                                    window,
                                    cx,
                                )
                            })),
                    ),
            );
        }
        let save = self
            .btn_small(
                "logs-preset-save",
                label("logs.filterDialog.presetSave"),
                None,
                Tone::Plain,
            )
            .on_click(cx.listener(|this, _, window, cx| {
                this.act(Action::Logs(LogsAction::PresetSave), window, cx)
            }));
        let mut preset_name_row = div().flex().items_center().gap(px(6.));
        if let Some(state) = self.forms.get("logsPresetName") {
            preset_name_row =
                preset_name_row.child(div().flex_1().min_w_0().child(self.text_field(
                    state,
                    widgets::input(state),
                    Field::Boxed,
                    label("logs.filterDialog.presetNameHint").into(),
                    true,
                    window,
                    cx,
                )));
        }
        preset_name_row = preset_name_row.child(save);
        let mut presets_section = div()
            .flex()
            .flex_col()
            .gap(px(4.))
            .child(heading("logs.filterDialog.presets"))
            .child(preset_list)
            .child(preset_name_row);
        if let Some(error) = self.logs.preset_error {
            presets_section = presets_section.child(
                div()
                    .text_size(theme::font(11.))
                    .text_color(p.danger)
                    .child(label(error)),
            );
        }
        let cancel = self
            .btn(
                "logs-filter-cancel",
                label("common.cancel"),
                None,
                Tone::Plain,
            )
            .track_focus(&self.focus_for("logsFilterCancel", cx))
            .on_click(cx.listener(|this, _, window, cx| {
                this.act(Action::Logs(LogsAction::FilterClose), window, cx)
            }));
        let apply = self
            .btn(
                "logs-filter-apply",
                label("logs.filterDialog.apply"),
                None,
                Tone::Accent,
            )
            .track_focus(&self.focus_for("logsFilterApply", cx))
            .on_click(cx.listener(|this, _, window, cx| {
                this.act(Action::Logs(LogsAction::FilterApply), window, cx)
            }));
        let sources = div()
            .flex()
            .flex_col()
            .gap(px(4.))
            .child(heading("logs.filterDialog.sources"))
            .child(list);
        let card = div()
            .id("logs-filter-dialog")
            .w(px(440.))
            .max_h(px(640.))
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
                    this.logs_filter_cycle(event.keystroke.modifiers.shift, window, cx);
                } else if key == "escape" {
                    cx.stop_propagation();
                    this.act(Action::Logs(LogsAction::FilterClose), window, cx);
                } else if key == "enter" && this.logs_filter_typing(window, cx) {
                    cx.stop_propagation();
                    let preset_typing = this
                        .forms
                        .get("logsPresetName")
                        .is_some_and(|input| input.read(cx).focus_handle(cx).is_focused(window));
                    this.act(
                        Action::Logs(if preset_typing {
                            LogsAction::PresetSave
                        } else {
                            LogsAction::FilterApply
                        }),
                        window,
                        cx,
                    );
                }
            }))
            .child(
                div()
                    .text_size(theme::font(15.))
                    .font_weight(theme::LABEL_WEIGHT)
                    .child(label("logs.filterDialog.title")),
            )
            .when(!key_view, |card| card.child(id))
            .child(div().flex().gap(px(8.)).child(start).child(end))
            .when(!key_view, |card| card.child(sources))
            .child(presets_section)
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap(px(8.))
                    .child(cancel)
                    .child(apply),
            );
        self.logs_dialog_layer("logs-filter-overlay", card, LogsAction::FilterClose, cx)
    }

    /// A dialog card over the whole window, closed by a click outside it.
    pub(super) fn logs_dialog_layer(
        &self,
        id: &'static str,
        card: impl IntoElement,
        close: LogsAction,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let scrim = theme::token("scrim", self.palette.dark);
        let toolbar = theme::dimension("toolbarHeight");
        div()
            .id(id)
            .absolute()
            .inset_0()
            .flex()
            .items_center()
            .justify_center()
            // Blocks hover and clicks below, while keeping title bar control
            // areas visible to the window's hit test for drag and captions.
            .block_mouse_except_scroll()
            .on_scroll(|_, _, cx| cx.stop_propagation())
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _, window, cx| {
                    cx.stop_propagation();
                    this.act(Action::Logs(close.clone()), window, cx)
                }),
            )
            .child(
                div()
                    .absolute()
                    .top_0()
                    .left_0()
                    .right(crate::frontend::dialogs::captions_width())
                    .h(toolbar)
                    .bg(scrim),
            )
            .child(
                div()
                    .absolute()
                    .top(toolbar)
                    .left_0()
                    .right_0()
                    .bottom_0()
                    .bg(scrim),
            )
            .child(card)
            .into_any_element()
    }

    #[allow(clippy::too_many_arguments)]
    pub(in crate::frontend) fn logs_open_row_menu(
        &mut self,
        id: u16,
        provider: String,
        time: i64,
        group: Option<usize>,
        at: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_popup_at(row_menu(id, &provider, time, group), at, window, cx);
    }

    fn logs_help_channels(&self) -> Vec<String> {
        if !self.logs.channels.is_empty() {
            return self.logs.channels.clone();
        }
        self.logs.shown.event_channels.clone()
    }

    fn logs_help_items(&self, choices: &[HelpChoice]) -> Vec<MenuItem> {
        choices
            .iter()
            .map(|choice| {
                let (text, detail) = match choice {
                    HelpChoice::Key(key) => (
                        format!("{key}:"),
                        lf::help_key_description(key).map(label).unwrap_or_default(),
                    ),
                    HelpChoice::Value(key, value) => (
                        format!("{key}:{value}"),
                        if *key == "level" {
                            label(&format!("logs.level.{value}"))
                        } else {
                            channel_name(value)
                        },
                    ),
                };
                MenuItem::new(text, Action::Logs(LogsAction::HelpPick(choice.clone())))
                    .detail(detail)
            })
            .collect()
    }

    pub(in crate::frontend) fn logs_help_panel(
        &mut self,
        left: Pixels,
        top: Pixels,
        width: Pixels,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let focused = self.search.read(cx).focus_handle(cx).is_focused(window);
        if self.page == "logs" && focused != self.logs.help_focus {
            self.logs.help_focus = focused;
            if focused {
                self.logs.help_closed = false;
                self.logs.help_selected = None;
            }
        }
        let query = self.search.read(cx).value().to_string();
        let flags = self.logs.help_flags(focused);
        if !help_visible(&self.page, flags, 1) {
            return None;
        }
        let choices = help_choices(&query, &self.logs_help_channels());
        if choices.is_empty() {
            return None;
        }
        let p = self.palette;
        let selected = self.logs.help_selected;
        let rows =
            self.logs_help_items(&choices)
                .into_iter()
                .enumerate()
                .map(move |(index, item)| {
                    let action = item.action;
                    div()
                        .id(("logs-help-row", index))
                        .flex()
                        .items_center()
                        .h(px(30.))
                        .px(px(10.))
                        .rounded(px(4.))
                        .whitespace_nowrap()
                        .when(selected == Some(index), |d| d.bg(p.hover))
                        .hover(move |s| s.bg(p.hover))
                        .child(item.label)
                        .when_some(item.detail, |d, detail| {
                            d.child(
                                div()
                                    .ml_auto()
                                    .text_size(theme::font(12.))
                                    .text_color(p.muted)
                                    .child(detail),
                            )
                        })
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _, window, cx| {
                                window.prevent_default();
                                this.act(action.clone(), window, cx);
                            }),
                        )
                });
        let panel = div()
            .id("logs-help")
            .w(width)
            .p(px(4.))
            .border_1()
            .border_color(p.stroke_strong)
            .rounded(px(8.))
            .bg(widgets::solid(p.flyout))
            .shadow(widgets::flyout_shadow(p.dark))
            .text_size(theme::font(13.))
            .line_height(relative(1.4))
            .text_color(p.ink)
            .occlude()
            .on_mouse_down(MouseButton::Left, |_, window, cx| {
                window.prevent_default();
                cx.stop_propagation();
            })
            .children(rows);
        Some(
            deferred(anchored().position(point(left, top)).child(panel))
                .with_priority(1)
                .into_any_element(),
        )
    }

    pub(in crate::frontend) fn logs_help_capture(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.page != "logs" || self.logs.text_open || self.logs.filter_open {
            return false;
        }
        if self
            .search
            .update(cx, |s, cx| s.marked_text_range(window, cx))
            .is_some()
        {
            return false;
        }
        let query = self.search.read(cx).value().to_string();
        let focused = self.search.read(cx).focus_handle(cx).is_focused(window);
        let flags = self.logs.help_flags(focused);
        if !help_visible(&self.page, flags, 1) {
            return false;
        }
        let choices = help_choices(&query, &self.logs_help_channels());
        if choices.is_empty() {
            return false;
        }
        let key = event.keystroke.key.as_str();
        let handled = match key {
            "escape" => {
                self.logs.help_closed = true;
                self.logs.help_selected = None;
                true
            }
            "up" | "down" => {
                let by = if key == "up" { -1 } else { 1 };
                self.logs.help_selected = model::step(choices.len(), self.logs.help_selected, by);
                true
            }
            "enter" | "tab" => {
                let picked = self
                    .logs
                    .help_selected
                    .and_then(|i| choices.get(i))
                    .cloned();
                if let Some(choice) = picked {
                    self.logs_help_pick(choice, window, cx);
                    true
                } else if key == "tab" {
                    if event.keystroke.modifiers.shift {
                        window.focus_prev(cx);
                    } else {
                        window.focus_next(cx);
                    }
                    true
                } else {
                    false
                }
            }
            _ => false,
        };
        if handled {
            cx.stop_propagation();
            cx.notify();
        }
        handled
    }

    pub(in crate::frontend) fn logs_help_pick(
        &mut self,
        choice: HelpChoice,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let value = insert_help(&self.search.read(cx).value(), &choice);
        self.query = value.clone();
        self.logs.conditions.query = value.clone();
        self.logs.help_closed = false;
        self.logs.help_selected = None;
        self.search
            .update(cx, |state, cx| state.set_value(value, window, cx));
        self.logs_recompute(cx);
        cx.notify();
    }
}
