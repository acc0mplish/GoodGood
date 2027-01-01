//! Changed settings: the settings and interface preferences that differ from
//! their defaults, with a way to jump to each card and return an item or all
//! of them to their defaults.

use super::*;
use goodgood_app::settings::changed::{ChangeSource, ChangedItem, ValueFormat, changed_items};
use goodgood_core::alerts::AlertMetric;
use goodgood_core::thresholds::UsageResource;

/// The section's name in the category column; the components page is not a
/// settings section.
fn section_label(section: &str) -> String {
    if section == "components" {
        label("shell.page.components")
    } else {
        section_title(section)
    }
}

fn item_name(item: &ChangedItem, name: &str) -> String {
    if item.label.contains("{name}") || item.label.contains("{resource}") {
        let arg = item
            .label_arg
            .as_deref()
            .map(label)
            .unwrap_or_else(|| name.to_owned());
        goodgood_core::i18n::format(&item.label, &[("name", &arg), ("resource", &arg)])
    } else {
        label(&item.label)
    }
}

fn profile_name(profile: &goodgood_app::settings::changed::ProfileRef) -> String {
    if !profile.name.is_empty() {
        return profile.name.clone();
    }
    if !profile.preset.is_empty() {
        let key = format!("settings.profiles.presets.{}.name", profile.preset);
        let text = label(&key);
        if text != key {
            return text;
        }
    }
    label("settings.profiles.unnamed")
}

fn bool_text(on: bool) -> String {
    label(if on {
        "settings.toggle.on"
    } else {
        "settings.toggle.off"
    })
}

fn known_label(key: String) -> Option<String> {
    let text = label(&key);
    (text != key).then_some(text)
}

fn number_text(value: &Value) -> Option<String> {
    if let Some(number) = value.as_u64() {
        return Some(crate::regional::digits(&number.to_string()));
    }
    if let Some(number) = value.as_i64() {
        return Some(crate::regional::digits(&number.to_string()));
    }
    value
        .as_f64()
        .filter(|number| number.is_finite())
        .map(|number| crate::regional::numeric(format!("{number}")))
}

fn readings_text(value: &Value) -> String {
    let Some(items) = value.as_array() else {
        return generic_text(value);
    };
    if items.is_empty() {
        return label("common.none");
    }
    items
        .iter()
        .map(|item| {
            let Some(text) = item.as_str() else {
                return generic_text(item);
            };
            let metric = text.split('@').next().unwrap_or(text);
            let key = format!("components.metric.{metric}.name");
            known_label(key).unwrap_or_else(|| text.to_owned())
        })
        .collect::<Vec<_>>()
        .join(", ")
}

fn generic_text(value: &Value) -> String {
    match value {
        Value::Null => label("settings.changed.none"),
        Value::Bool(on) => bool_text(*on),
        Value::Number(_) => number_text(value).unwrap_or_else(|| value.to_string()),
        Value::String(text) if text.is_empty() => label("settings.changed.none"),
        Value::String(text) => text.clone(),
        Value::Array(items) => {
            if items.iter().all(Value::is_string) && !items.is_empty() {
                items
                    .iter()
                    .filter_map(Value::as_str)
                    .collect::<Vec<_>>()
                    .join(", ")
            } else if items.is_empty() {
                label("settings.changed.none")
            } else {
                goodgood_core::i18n::format(
                    "settings.changed.itemsCount",
                    &[("count", &items.len())],
                )
            }
        }
        Value::Object(map) => {
            if map.is_empty() {
                label("settings.changed.none")
            } else {
                goodgood_core::i18n::format("settings.changed.itemsCount", &[("count", &map.len())])
            }
        }
    }
}

/// Words one value of a changed item in the current interface language.
pub(super) fn format_value(item: &ChangedItem, value: &Value) -> String {
    match item.format {
        ValueFormat::Bool => match value.as_bool() {
            Some(on) => bool_text(on),
            None => generic_text(value),
        },
        ValueFormat::Choice(template) => {
            let Some(text) = value.as_str() else {
                return generic_text(value);
            };
            if item.id == "language" {
                if text == "system" {
                    return label("common.languageSystem");
                }
                let tag = text.replace('-', "");
                let key = format!("common.languageName.{tag}");
                return known_label(key).unwrap_or_else(|| text.to_owned());
            }
            if item.id == "fontFamily" {
                let mut chars = text.chars();
                let capitalized = chars
                    .next()
                    .map(|first| first.to_uppercase().collect::<String>() + chars.as_str())
                    .unwrap_or_default();
                let key = format!("settings.appearance.fontFamily{capitalized}");
                return known_label(key).unwrap_or_else(|| text.to_owned());
            }
            if let Some((prefix, suffix)) = template.split_once("{}") {
                let key = format!("{prefix}{text}{suffix}");
                return known_label(key).unwrap_or_else(|| text.to_owned());
            }
            known_label(template.to_owned()).unwrap_or_else(|| text.to_owned())
        }
        ValueFormat::Thresholds(resource) => {
            let limits = value
                .as_object()
                .map(|map| {
                    (
                        map.get("caution").and_then(Value::as_f64),
                        map.get("danger").and_then(Value::as_f64),
                    )
                })
                .unwrap_or((None, None));
            match (UsageResource::from_key(resource), limits) {
                (Some(resource), (Some(caution), Some(danger))) => {
                    let caution = crate::frontend::thresholds::format_limit(resource, caution);
                    let danger = crate::frontend::thresholds::format_limit(resource, danger);
                    goodgood_core::i18n::format(
                        "settings.changed.limits",
                        &[("caution", &caution), ("danger", &danger)],
                    )
                }
                _ => generic_text(value),
            }
        }
        ValueFormat::AlertThreshold(metric) => {
            match (AlertMetric::from_key(metric), value.as_f64()) {
                (Some(metric), Some(number)) => {
                    crate::frontend::alerts::format_value(metric, number)
                }
                _ => generic_text(value),
            }
        }
        ValueFormat::Seconds => match value.as_u64() {
            Some(seconds) => crate::frontend::alerts::format_duration(seconds),
            None => generic_text(value),
        },
        ValueFormat::Readings => readings_text(value),
        ValueFormat::Rules => {
            let count = value.as_array().map_or(0, Vec::len);
            if count == 0 {
                label("common.none")
            } else {
                goodgood_core::i18n::format("settings.changed.rulesCount", &[("count", &count)])
            }
        }
        ValueFormat::OptionalText(null_label) => match value {
            Value::Null => label(null_label),
            Value::String(text) if text.is_empty() => label(null_label),
            Value::String(text) => text.clone(),
            _ => generic_text(value),
        },
        ValueFormat::OptionalBool(null_label) => match value {
            Value::Null => label(null_label),
            Value::Bool(on) => bool_text(*on),
            _ => generic_text(value),
        },
        ValueFormat::StartPage => match value {
            Value::Null => label("shell.page.processes"),
            Value::String(page) => {
                let key = format!("shell.page.{page}");
                known_label(key).unwrap_or_else(|| page.clone())
            }
            _ => generic_text(value),
        },
        ValueFormat::Interval => match value.as_u64() {
            Some(ms) => tr!(
                "shell.interval.option",
                seconds = crate::regional::seconds(ms)
            ),
            None => generic_text(value),
        },
        ValueFormat::Display => match value {
            Value::String(text) if text.is_empty() => label("components.taskbar.monitor.primary"),
            Value::String(text) => text.clone(),
            _ => generic_text(value),
        },
        ValueFormat::Auto => generic_text(value),
    }
}

impl Desktop {
    /// The changed-settings section: a summary, a reset-all button and one row
    /// per item, or the empty state when nothing differs from its default.
    pub(super) fn changed_cards(
        &mut self,
        settings: &Value,
        cards: &mut Vec<(CardWidth, AnyElement)>,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let p = self.palette;
        let parsed: goodgood_app::settings::Settings =
            serde_json::from_value(settings.clone()).unwrap_or_default();
        let preferences = self.prefs.values();
        let items = changed_items(&parsed, &preferences);
        let busy = self.ui.busy.contains("settingsReset");
        let mut controls = div().flex().flex_col().gap(px(8.)).w_full();
        if items.is_empty() {
            controls = controls.child(
                div()
                    .text_size(theme::font(12.5))
                    .text_color(p.muted)
                    .child(label("settings.changed.empty")),
            );
        } else {
            let reset_all = self
                .btn_small(
                    "changed-reset-all",
                    label("settings.changed.resetAll"),
                    Some("ResetIcon"),
                    Tone::Plain,
                )
                .inert(busy)
                .on_click(cx.listener(|this, _, window, cx| this.confirm_reset_all(window, cx)))
                .into_any_element();
            let header = div()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(12.))
                .w_full()
                .child(
                    div()
                        .text_size(theme::font(12.))
                        .text_color(p.muted)
                        .child(tr!("settings.changed.count", count = items.len())),
                )
                .child(reset_all);
            let rows = items
                .iter()
                .map(|item| self.changed_row(item, busy, cx))
                .collect::<Vec<_>>();
            controls = controls.child(header).children(rows);
        }
        cards.push((
            CardWidth::Full,
            self.setting_wrapping(
                "changed",
                self.glyph("ResetIcon"),
                label("settings.changed.title"),
                Some(label("settings.changed.desc").into_any_element()),
                None,
                vec![controls.into_any_element()],
            ),
        ));
    }

    fn changed_row(&self, item: &ChangedItem, busy: bool, cx: &mut Context<Self>) -> AnyElement {
        let p = self.palette;
        let raw_name = item_name(item, &item.id);
        let name = raw_name.clone();
        let current = format_value(item, &item.value);
        let default = format_value(item, &item.default);
        let category = section_label(item.section);
        let mut details = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_x(px(12.))
            .gap_y(px(2.));
        details = details
            .child(
                div()
                    .text_size(theme::font(12.))
                    .text_color(p.ink)
                    .child(tr!("settings.changed.currentValue", value = current)),
            )
            .child(
                div()
                    .text_size(theme::font(12.))
                    .text_color(p.muted)
                    .child(tr!("settings.changed.defaultValue", value = default)),
            );
        if item.from_profile {
            let profile = item.profile.as_ref().map(profile_name).unwrap_or_default();
            details = details.child(
                div()
                    .text_size(theme::font(12.))
                    .text_color(p.accent)
                    .child(tr!("settings.changed.profileNote", profile = profile)),
            );
        }
        let target = item.clone();
        let open = div()
            .id(SharedString::from(format!(
                "changed-{}-{}",
                match item.source {
                    ChangeSource::Settings => "setting",
                    ChangeSource::Preference => "preference",
                },
                item.id
            )))
            .role(Role::Button)
            .aria_label(name.clone())
            .aria_description(tr!(
                "settings.changed.openLabel",
                name = name,
                current = format_value(item, &item.value),
                default = format_value(item, &item.default),
                category = category
            ))
            .flex()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .gap(px(4.))
            .cursor_pointer()
            .on_click(cx.listener(move |this, _, window, cx| {
                this.locate_setting(target.section, &target.card, window, cx);
            }))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .flex_wrap()
                    .child(
                        div()
                            .font_weight(theme::LABEL_WEIGHT)
                            .text_color(p.ink)
                            .child(name.clone()),
                    )
                    .child(
                        div()
                            .px(px(6.))
                            .py(px(1.))
                            .rounded(px(4.))
                            .bg(p.hover)
                            .text_size(theme::font(11.))
                            .text_color(p.muted)
                            .child(category),
                    ),
            )
            .child(details);
        let reset_target = item.clone();
        let reset = self
            .btn_small(
                format!("changed-reset-{}", item.id),
                label("settings.changed.reset"),
                Some("ResetIcon"),
                Tone::Ghost,
            )
            .accessibility_label(tr!("settings.changed.resetLabel", name = raw_name))
            .inert(busy)
            .on_click(cx.listener(move |this, _, window, cx| {
                this.confirm_reset_item(reset_target.clone(), window, cx)
            }))
            .into_any_element();
        div()
            .flex()
            .items_center()
            .justify_between()
            .gap(px(12.))
            .w_full()
            .p(px(10.))
            .rounded(px(6.))
            .border_1()
            .border_color(p.stroke)
            .hover(move |style| style.bg(p.hover))
            .child(open)
            .child(reset)
            .into_any_element()
    }

    fn request_reset(
        &mut self,
        item: Option<ChangedItem>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.ui.busy.contains("settingsReset") {
            return;
        }
        let mut items = match item {
            Some(item) => vec![item],
            None => {
                let parsed: goodgood_app::settings::Settings =
                    serde_json::from_value(self.data["settings"].clone()).unwrap_or_default();
                changed_items(&parsed, &self.prefs.values())
            }
        };
        if items.is_empty() {
            return;
        }
        let mut settings_keys = Vec::new();
        let mut preference_keys = Vec::new();
        for item in items.drain(..) {
            match item.source {
                ChangeSource::Settings => settings_keys.push(item.id),
                ChangeSource::Preference => preference_keys.push(item.id),
            }
        }
        self.ui.busy.insert("settingsReset".into());
        self.request(
            "reset_settings",
            json!({
                "preferences": self.settings_preferences_json(),
                "keys": settings_keys,
                "preferenceKeys": preference_keys,
            }),
            None,
            window,
            cx,
        );
        cx.notify();
    }

    fn confirm_reset_all(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let parsed: goodgood_app::settings::Settings =
            serde_json::from_value(self.data["settings"].clone()).unwrap_or_default();
        let items = changed_items(&parsed, &self.prefs.values());
        if items.is_empty() {
            return;
        }
        let profile = items
            .iter()
            .find_map(|item| item.profile.as_ref().map(profile_name));
        let mut body = tr!("settings.changed.resetAllBody", count = items.len());
        if let Some(profile) = profile {
            body.push('\n');
            body.push_str(&tr!("settings.changed.resetAllProfile", profile = profile));
        }
        self.ask(
            label("settings.changed.resetAllTitle"),
            body,
            label("settings.changed.resetAll"),
            false,
            |this, window, cx| this.request_reset(None, window, cx),
            window,
            cx,
        );
    }

    fn confirm_reset_item(
        &mut self,
        item: ChangedItem,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let name = item_name(&item, &item.id);
        let mut body = tr!("settings.changed.resetBody", name = name);
        if item.from_profile
            && let Some(profile) = &item.profile
        {
            body.push('\n');
            body.push_str(&tr!(
                "settings.changed.profileResetNote",
                profile = profile_name(profile)
            ));
        }
        self.ask(
            label("settings.changed.resetTitle"),
            body,
            label("settings.changed.reset"),
            false,
            move |this, window, cx| this.request_reset(Some(item.clone()), window, cx),
            window,
            cx,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::format_value;
    use goodgood_app::settings::changed::{ChangeSource, ChangedItem, ValueFormat};
    use serde_json::json;

    fn item(id: &str, format: ValueFormat) -> ChangedItem {
        ChangedItem {
            source: ChangeSource::Settings,
            id: id.into(),
            section: "language",
            card: "card".into(),
            label: "settings.theme.title".into(),
            label_arg: None,
            value: json!(null),
            default: json!(null),
            format,
            profile_managed: false,
            from_profile: false,
            profile: None,
        }
    }

    #[test]
    fn values_are_worded_for_their_kind() {
        assert_ne!(
            format_value(&item("x", ValueFormat::Bool), &json!(true)),
            format_value(&item("x", ValueFormat::Bool), &json!(false))
        );
        assert_eq!(
            format_value(
                &item(
                    "x",
                    ValueFormat::OptionalText("settings.changed.followSystem")
                ),
                &json!(null)
            ),
            crate::frontend::theme::label("settings.changed.followSystem")
        );
        assert_eq!(
            format_value(&item("x", ValueFormat::Seconds), &json!(30)),
            crate::frontend::alerts::format_duration(30)
        );
        assert_eq!(
            format_value(&item("x", ValueFormat::Rules), &json!([])),
            crate::frontend::theme::label("common.none")
        );
        // An unknown choice or a malformed value falls back to its text; the
        // default start page is named even when unset.
        let default_page = format_value(&item("startPage", ValueFormat::StartPage), &json!(null));
        let history_page = format_value(
            &item("startPage", ValueFormat::StartPage),
            &json!("history"),
        );
        assert!(!default_page.is_empty());
        assert_ne!(default_page, history_page);
        let readings = format_value(&item("x", ValueFormat::Readings), &json!(["cpu", "gpu@d"]));
        assert!(!readings.is_empty());
        assert_eq!(readings.matches(',').count(), 1);
        let thresholds = item("thresholds.cpu", ValueFormat::Thresholds("cpu"));
        assert!(!format_value(&thresholds, &json!({"caution": 80., "danger": 90.})).is_empty());
        let alert = item(
            "alerts.rules.1.threshold",
            ValueFormat::AlertThreshold("cpuTemperature"),
        );
        assert!(!format_value(&alert, &json!(70.)).is_empty());
    }

    #[test]
    fn generic_values_are_summarized() {
        assert_eq!(
            format_value(&item("x", ValueFormat::Auto), &json!(null)),
            crate::frontend::theme::label("settings.changed.none")
        );
        assert_eq!(
            format_value(&item("x", ValueFormat::Auto), &json!(["a", "b"])),
            "a, b"
        );
        assert_eq!(
            format_value(&item("x", ValueFormat::Auto), &json!({"a": 1, "b": 2})),
            goodgood_core::i18n::format("settings.changed.itemsCount", &[("count", &2usize)])
        );
    }
}
