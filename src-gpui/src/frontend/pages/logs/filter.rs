//! The log filter dialog, row menu and search help.
use super::helpers::channel_name;
use super::*;
use crate::frontend::logs::filter::{
    self as lf, DateError, HelpChoice, IdError, help_choices, insert_help,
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
    pub(in crate::frontend) fn logs_with_filter(
        &self,
        view: AnyElement,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if !self.logs.filter_open {
            return view;
        }
        div()
            .relative()
            .size_full()
            .min_h_0()
            .child(view)
            .child(self.logs_filter_dialog(window, cx))
            .into_any_element()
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
        self.logs.filter_providers = providers;
        self.logs.filter_errors = [None; 3];
        self.logs.filter_open = true;
        if let Some(input) = self.forms.get("logsFilterId").cloned() {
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

    pub(in crate::frontend) fn logs_close_filter(&mut self, cx: &mut Context<Self>) {
        self.logs.filter_open = false;
        self.logs.filter_errors = [None; 3];
        cx.notify();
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
        if let Some((from, to)) = range {
            self.logs.period = model::Period::Custom(from, to);
            self.logs_sync_range();
            if self.logs.period != old_period {
                self.logs_start(window, cx);
            } else {
                self.logs_recompute(cx);
            }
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

    pub(in crate::frontend) fn logs_filter_dialog(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let p = self.palette;
        let errors = self.logs.filter_errors;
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
        let choices = top_providers(&self.logs.events, &self.logs.filter_providers);
        let mut list = div()
            .id("logs-filter-sources")
            .flex()
            .flex_col()
            .max_h(px(150.))
            .overflow_y_scroll();
        if choices.is_empty() {
            list = list.child(
                div()
                    .px(px(8.))
                    .text_color(p.muted)
                    .child(label("logs.filterDialog.noSources")),
            );
        }
        for (name, count) in choices {
            let selected = self.logs.filter_providers.contains(&name);
            let picked = name.clone();
            list = list.child(
                Button::new(SharedString::from(format!("logs-filter-source-{name}")))
                    .w_full()
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .h(px(28.))
                    .px(px(8.))
                    .rounded(px(4.))
                    .role(Role::CheckBox)
                    .aria_toggled(if selected {
                        Toggled::True
                    } else {
                        Toggled::False
                    })
                    .accessibility_label(name.clone())
                    .hover(move |style| style.bg(p.hover))
                    .child(self.check_box(selected, false))
                    .child(div().flex_1().min_w_0().truncate().child(name))
                    .child(
                        div()
                            .text_size(theme::font(11.))
                            .text_color(p.faint)
                            .child(theme::count(count as f64)),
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
        let cancel = self
            .btn_small(
                "logs-filter-cancel",
                label("common.cancel"),
                None,
                Tone::Plain,
            )
            .on_click(cx.listener(|this, _, window, cx| {
                this.act(Action::Logs(LogsAction::FilterClose), window, cx)
            }));
        let apply = self
            .btn_small(
                "logs-filter-apply",
                label("logs.filterDialog.apply"),
                None,
                Tone::Accent,
            )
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
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape" {
                    cx.stop_propagation();
                    this.act(Action::Logs(LogsAction::FilterClose), window, cx);
                }
            }))
            .child(
                div()
                    .text_size(theme::font(15.))
                    .font_weight(theme::LABEL_WEIGHT)
                    .child(label("logs.filterDialog.title")),
            )
            .child(id)
            .child(div().flex().gap(px(8.)).child(start).child(end))
            .child(sources)
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap(px(8.))
                    .child(cancel)
                    .child(apply),
            );
        div()
            .id("logs-filter-overlay")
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
                    this.act(Action::Logs(LogsAction::FilterClose), window, cx)
                }),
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
        let mut names: Vec<String> = Vec::new();
        for event in self.logs.events.iter() {
            let name = event.channel.to_string();
            if !names.contains(&name) {
                names.push(name);
            }
        }
        names.sort();
        names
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

    fn logs_help_update(&mut self, window: &mut Window, cx: &mut Context<Self>, explicit: bool) {
        let focused = self.search.read(cx).focus_handle(cx).is_focused(window);
        let open = self.help_menu_open();
        if !explicit {
            if self.page != "logs" || self.logs.text_open || self.logs.filter_open {
                if open {
                    self.close_menu(window, cx);
                }
                return;
            }
            if !focused && !open {
                self.logs.help_closed = false;
                return;
            }
        }
        let value = self.search.read(cx).value().to_string();
        if self.logs.help_closed && value != self.logs.help_query {
            self.logs.help_closed = false;
        }
        self.logs.help_query = value.clone();
        if self.logs.help_closed && !explicit {
            return;
        }
        let choices = help_choices(&value, &self.logs_help_channels());
        if choices.is_empty() {
            if open {
                self.close_menu(window, cx);
            }
            if explicit {
                let search = self.search.clone();
                search.update(cx, |state, cx| state.focus(window, cx));
            }
            return;
        }
        let items = self.logs_help_items(&choices);
        if open {
            self.set_help_items(items);
            cx.notify();
        } else {
            let bounds = self
                .toolbar_regions
                .borrow()
                .get(1)
                .copied()
                .unwrap_or_default();
            if bounds.size.width <= px(0.) {
                return;
            }
            let at = point(bounds.left(), bounds.bottom() + px(4.));
            self.open_logs_help_at(items, at, window, cx);
        }
    }

    fn logs_help_set(&mut self, value: String, window: &mut Window, cx: &mut Context<Self>) {
        self.query = value.clone();
        self.logs.conditions.query = value.clone();
        self.logs.help_query = value.clone();
        self.logs.help_closed = false;
        let text = value.clone();
        self.search
            .update(cx, |state, cx| state.set_value(text, window, cx));
        self.logs_recompute(cx);
        self.logs_help_update(window, cx, true);
    }

    pub(in crate::frontend) fn logs_help_sync(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.logs_help_update(window, cx, false);
    }

    pub(in crate::frontend) fn logs_help_pick(
        &mut self,
        choice: HelpChoice,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let current = self.search.read(cx).value().to_string();
        let value = insert_help(&current, &choice);
        self.logs_help_set(value, window, cx);
    }

    pub(in crate::frontend) fn logs_help_key(
        &mut self,
        key: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let value = self.search.read(cx).value().to_string();
        let next = if key == "backspace" {
            let mut text = value;
            if let Some((at, _)) = text.char_indices().last() {
                text.truncate(at);
            }
            text
        } else if key == "space" {
            format!("{value} ")
        } else if key.chars().count() == 1 && !key.chars().any(char::is_control) {
            format!("{value}{key}")
        } else {
            return false;
        };
        self.logs_help_set(next, window, cx);
        true
    }

    pub(in crate::frontend) fn logs_help_dismiss(&mut self, cx: &App) {
        self.logs.help_closed = true;
        self.logs.help_query = self.search.read(cx).value().to_string();
    }
}
