//! Process search qualifier completion and syntax help below the search box.

use super::*;

const SAMPLES: &[(&str, &str)] = &[
    ("name", "\"chrome.exe\""),
    ("path", "\"C:\\Program Files\""),
    ("pid", "1234"),
    ("ppid", "1234"),
    ("cpu", ">50"),
    ("mem", ">500m"),
    ("gpu", ">10"),
    ("net", ">1m"),
    ("port", "8080"),
    ("elevated", "yes"),
    ("suspended", "no"),
    ("under", "1234"),
];

fn sample(key: &str) -> &'static str {
    SAMPLES
        .iter()
        .find(|(name, _)| *name == key)
        .map(|(_, example)| *example)
        .unwrap_or("")
}

/// The qualifier being typed at the end of `query`, if any.
fn partial_qualifier(query: &str) -> Option<&str> {
    let word = query.split_whitespace().last()?;
    if word.is_empty()
        || word.starts_with('-')
        || word.contains(':')
        || !word.chars().all(|c| c.is_ascii_alphanumeric())
    {
        return None;
    }
    Some(word)
}

fn suggestions(query: &str) -> Vec<(&'static str, &'static str)> {
    let Some(partial) = partial_qualifier(query) else {
        return Vec::new();
    };
    let partial = partial.to_lowercase();
    model::PROCESS_QUALIFIERS
        .iter()
        .filter(|key| key.starts_with(&partial))
        .map(|key| (*key, sample(key)))
        .collect()
}

impl Desktop {
    pub(in crate::frontend) fn process_search_help_panel(
        &mut self,
        left: Pixels,
        top: Pixels,
        width: Pixels,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if self.page != "processes" {
            return None;
        }
        let focused = self.search.read(cx).focus_handle(cx).is_focused(window);
        if focused != self.search_help_focus {
            self.search_help_focus = focused;
            if focused {
                self.search_help_closed = false;
                self.search_help_selected = None;
            }
        }
        if !focused || self.search_help_closed {
            return None;
        }
        let query = self.search.read(cx).value().to_string();
        let error = model::regex_query_error(&query);
        let choices = suggestions(&query);
        let show_help = query.trim().is_empty();
        if error.is_none() && choices.is_empty() && !show_help {
            return None;
        }
        let p = self.palette;
        let selected = self.search_help_selected;
        let mut rows = Vec::new();
        if let Some(error) = error {
            rows.push(
                div()
                    .px(px(10.))
                    .py(px(5.))
                    .text_color(p.caution)
                    .child(tr!("processes.searchHelp.invalid", error = error))
                    .into_any_element(),
            );
        }
        if !choices.is_empty() {
            for (index, (key, example)) in choices.iter().enumerate() {
                let key = (*key).to_owned();
                rows.push(
                    div()
                        .id(("process-search-help", index))
                        .flex()
                        .items_center()
                        .h(px(30.))
                        .px(px(10.))
                        .rounded(px(4.))
                        .whitespace_nowrap()
                        .when(selected == Some(index), |d| d.bg(p.hover))
                        .hover(move |s| s.bg(p.hover))
                        .child(format!("{key}:"))
                        .when(!example.is_empty(), |d| {
                            d.child(
                                div()
                                    .ml_auto()
                                    .text_size(theme::font(12.))
                                    .text_color(p.muted)
                                    .child(*example),
                            )
                        })
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _, window, cx| {
                                window.prevent_default();
                                this.process_search_help_pick(&key, window, cx);
                            }),
                        )
                        .into_any_element(),
                );
            }
        } else if show_help {
            rows.push(
                div()
                    .px(px(10.))
                    .py(px(4.))
                    .text_color(p.muted)
                    .child(label("processes.searchHelp.hint"))
                    .into_any_element(),
            );
            for (key, example) in [
                ("name", "\"chrome.exe\""),
                ("path", "\"C:\\Program Files\""),
                ("cpu", ">50"),
                ("mem", ">500m"),
                ("port", "8080"),
                ("under", "1234"),
            ] {
                rows.push(
                    div()
                        .flex()
                        .items_center()
                        .h(px(28.))
                        .px(px(10.))
                        .child(format!("{key}:{example}"))
                        .into_any_element(),
                );
            }
            rows.push(
                div()
                    .px(px(10.))
                    .py(px(4.))
                    .text_size(theme::font(12.))
                    .text_color(p.muted)
                    .child(label("processes.searchHelp.exact"))
                    .into_any_element(),
            );
            rows.push(
                div()
                    .px(px(10.))
                    .py(px(4.))
                    .text_size(theme::font(12.))
                    .text_color(p.muted)
                    .child(label("processes.searchHelp.regex"))
                    .into_any_element(),
            );
        }
        let panel = div()
            .id("process-search-help")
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

    pub(in crate::frontend) fn process_search_help_capture(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.page != "processes" || self.search_help_closed {
            return false;
        }
        let focused = self.search.read(cx).focus_handle(cx).is_focused(window);
        if !focused {
            return false;
        }
        let query = self.search.read(cx).value().to_string();
        let choices = suggestions(&query);
        let has_error = model::regex_query_error(&query).is_some();
        if choices.is_empty() && !has_error {
            return false;
        }
        let key = event.keystroke.key.as_str();
        let handled = match key {
            "escape" => {
                self.search_help_closed = true;
                self.search_help_selected = None;
                true
            }
            "up" | "down" if !choices.is_empty() => {
                let count = choices.len();
                let by = if key == "up" { -1 } else { 1 };
                let current = self.search_help_selected.map(|i| i as isize);
                self.search_help_selected = Some(match current {
                    Some(i) => (i + by).rem_euclid(count as isize) as usize,
                    None if by < 0 => count - 1,
                    None => 0,
                });
                true
            }
            "enter" | "tab" if !choices.is_empty() => {
                let picked = self
                    .search_help_selected
                    .and_then(|i| choices.get(i))
                    .map(|(key, _)| *key)
                    .unwrap_or(choices[0].0);
                self.process_search_help_pick(picked, window, cx);
                true
            }
            _ => false,
        };
        if handled {
            cx.stop_propagation();
            cx.notify();
        }
        handled
    }

    fn process_search_help_pick(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) {
        let value = self.search.read(cx).value().to_string();
        let trimmed = value.trim_end();
        let start = trimmed
            .rfind(char::is_whitespace)
            .map(|at| at + 1)
            .unwrap_or(0);
        let next = format!("{}{key}:", &trimmed[..start]);
        self.query = next.clone();
        self.search_help_selected = None;
        self.search
            .update(cx, |state, cx| state.set_value(next, window, cx));
        self.rebuild_rows(false, cx);
        cx.notify();
    }
}
