//! Profiles section: the built-in work, gaming, power-saving and server
//! presets, user profiles and switching them without restarting.

use super::*;

fn preset_of(profile: &Value) -> &str {
    profile["preset"].as_str().unwrap_or_default()
}

fn display_name(profile: &Value) -> String {
    let custom = profile["name"].as_str().unwrap_or_default();
    if !custom.is_empty() {
        return custom.to_owned();
    }
    let preset = preset_of(profile);
    if !preset.is_empty() {
        return label(&format!("settings.profiles.presets.{preset}.name"));
    }
    label("settings.profiles.unnamed")
}

fn description(profile: &Value) -> String {
    let preset = preset_of(profile);
    if !preset.is_empty() {
        label(&format!("settings.profiles.presets.{preset}.desc"))
    } else {
        label("settings.profiles.userDesc")
    }
}

impl Desktop {
    pub(super) fn profile_cards(
        &mut self,
        settings: &Value,
        cards: &mut Vec<(CardWidth, AnyElement)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let p = self.palette;
        let profiles = values(&settings["profiles"]).to_vec();
        let active = text(settings, "activeProfile").to_owned();
        let active_name = profiles
            .iter()
            .find(|profile| text(profile, "id") == active)
            .map(display_name)
            .unwrap_or_default();
        let input_key = format!("profileName:{active}");
        let input = self.inline_input(
            &input_key,
            &active_name,
            Self::profile_rename_submit,
            window,
            cx,
        );
        let rows = profiles
            .iter()
            .map(|profile| self.profile_row(profile, &active, cx))
            .collect::<Vec<_>>();
        let list = div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .w_full()
            .children(rows)
            .into_any_element();
        let name_field = div().w(px(260.)).child(self.text_field(
            &input,
            widgets::input(&input),
            widgets::Field::Boxed,
            label("settings.profiles.namePlaceholder").into(),
            true,
            window,
            cx,
        ));
        let rename = self
            .btn(
                "profile-rename",
                label("settings.profiles.rename"),
                None,
                Tone::Plain,
            )
            .on_click(cx.listener(|this, _, window, cx| this.profile_rename_commit(window, cx)))
            .into_any_element();
        let create_name = label("settings.profiles.defaultName");
        let create = self
            .btn(
                "profile-new",
                label("settings.profiles.new"),
                Some("PlusIcon"),
                Tone::Plain,
            )
            .on_click(cx.listener(move |this, _, window, cx| {
                this.ui.errors.remove("profiles");
                this.request(
                    "set_profile_create",
                    json!({ "name": create_name }),
                    Some("settings"),
                    window,
                    cx,
                );
            }))
            .into_any_element();
        let rename_row = div()
            .flex()
            .items_center()
            .gap(px(8.))
            .flex_wrap()
            .w_full()
            .child(div().flex().flex_col().gap(px(4.)).child(name_field))
            .child(rename)
            .child(create)
            .into_any_element();
        let controls = div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .w_full()
            .child(list)
            .child(rename_row)
            .into_any_element();
        cards.push((
            CardWidth::Full,
            self.setting_wrapping(
                "profiles",
                self.glyph("UserIcon"),
                label("settings.profiles.title"),
                Some(
                    div()
                        .text_color(p.muted)
                        .child(label("settings.profiles.desc"))
                        .into_any_element(),
                ),
                self.ui.errors.get("profiles").cloned(),
                vec![controls],
            ),
        ));
    }

    fn profile_row(&mut self, profile: &Value, active: &str, cx: &mut Context<Self>) -> AnyElement {
        let p = self.palette;
        let id = text(profile, "id").to_owned();
        let preset = preset_of(profile).to_owned();
        let name = display_name(profile);
        let desc = description(profile);
        let is_active = id == active;
        let mut buttons: Vec<AnyElement> = Vec::new();
        if is_active {
            buttons.push(
                div()
                    .px(px(8.))
                    .py(px(2.))
                    .rounded(px(4.))
                    .bg(p.accent.opacity(0.16))
                    .text_color(p.accent)
                    .text_size(theme::font(11.5))
                    .child(label("settings.profiles.active"))
                    .into_any_element(),
            );
        } else {
            let switch_id = id.clone();
            buttons.push(
                self.btn_small(
                    format!("profile-use-{id}"),
                    label("settings.profiles.use"),
                    None,
                    Tone::Plain,
                )
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.ui.errors.remove("profiles");
                    this.request(
                        "set_profile_active",
                        json!({
                            "profile": switch_id,
                            "preferences": this.settings_preferences_json(),
                        }),
                        Some("settings"),
                        window,
                        cx,
                    );
                }))
                .into_any_element(),
            );
        }
        let duplicate_id = id.clone();
        let duplicate_name = format!("{} {}", name, label("settings.profiles.copySuffix"));
        buttons.push(
            self.btn_small(
                format!("profile-copy-{id}"),
                "",
                Some("CopyIcon"),
                Tone::Ghost,
            )
            .accessibility_label(tr!("settings.profiles.copyLabel", name = name))
            .tooltip(|window, cx| {
                widgets::tooltip(label("settings.profiles.duplicate"), window, cx)
            })
            .on_click(cx.listener(move |this, _, window, cx| {
                this.ui.errors.remove("profiles");
                this.request(
                    "set_profile_duplicate",
                    json!({ "profile": duplicate_id, "name": duplicate_name }),
                    Some("settings"),
                    window,
                    cx,
                );
            }))
            .into_any_element(),
        );
        let reset_id = id.clone();
        let reset_name = name.clone();
        buttons.push(
            self.btn_small(
                format!("profile-reset-{id}"),
                "",
                Some("ResetIcon"),
                Tone::Ghost,
            )
            .accessibility_label(tr!("settings.profiles.resetLabel", name = name))
            .tooltip(|window, cx| widgets::tooltip(label("settings.profiles.reset"), window, cx))
            .on_click(cx.listener(move |this, _, window, cx| {
                let id = reset_id.clone();
                let name = reset_name.clone();
                this.ask(
                    label("settings.profiles.resetDialog.title"),
                    tr!("settings.profiles.resetDialog.body", name = name),
                    label("settings.profiles.resetDialog.confirm"),
                    false,
                    move |this, window, cx| {
                        this.ui.errors.remove("profiles");
                        this.request(
                            "set_profile_reset",
                            json!({
                                "profile": id,
                                "preferences": this.settings_preferences_json(),
                            }),
                            Some("settings"),
                            window,
                            cx,
                        );
                    },
                    window,
                    cx,
                );
            }))
            .into_any_element(),
        );
        if preset.is_empty() {
            let delete_id = id.clone();
            let delete_name = name.clone();
            buttons.push(
                self.btn_small(
                    format!("profile-delete-{id}"),
                    "",
                    Some("TrashIcon"),
                    Tone::Ghost,
                )
                .accessibility_label(tr!("settings.profiles.deleteLabel", name = name))
                .tooltip(|window, cx| {
                    widgets::tooltip(label("settings.profiles.delete"), window, cx)
                })
                .on_click(cx.listener(move |this, _, window, cx| {
                    let id = delete_id.clone();
                    let name = delete_name.clone();
                    this.ask(
                        label("settings.profiles.deleteDialog.title"),
                        tr!("settings.profiles.deleteDialog.body", name = name),
                        label("settings.profiles.deleteDialog.confirm"),
                        true,
                        move |this, window, cx| {
                            this.ui.errors.remove("profiles");
                            this.request(
                                "set_profile_delete",
                                json!({
                                    "profile": id,
                                    "preferences": this.settings_preferences_json(),
                                }),
                                Some("settings"),
                                window,
                                cx,
                            );
                        },
                        window,
                        cx,
                    );
                }))
                .into_any_element(),
            );
        }
        div()
            .flex()
            .items_center()
            .justify_between()
            .gap(px(12.))
            .w_full()
            .p(px(10.))
            .rounded(px(6.))
            .border_1()
            .border_color(if is_active { p.accent } else { p.stroke })
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .min_w_0()
                    .child(
                        div()
                            .font_weight(theme::LABEL_WEIGHT)
                            .text_color(p.ink)
                            .child(name),
                    )
                    .child(
                        div()
                            .text_size(theme::font(12.))
                            .text_color(p.muted)
                            .child(desc),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .flex_wrap()
                    .children(buttons),
            )
            .into_any_element()
    }

    fn profile_rename_submit(this: &mut Desktop, window: &mut Window, cx: &mut Context<Desktop>) {
        this.profile_rename_commit(window, cx);
    }

    fn profile_rename_commit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let active = text(&self.data["settings"], "activeProfile").to_owned();
        let Some(input) = self
            .ui
            .inputs
            .get(&format!("profileName:{active}"))
            .cloned()
        else {
            return;
        };
        let name = input.read(cx).value().trim().to_owned();
        self.ui.errors.remove("profiles");
        self.request(
            "set_profile_rename",
            json!({ "name": name }),
            Some("settings"),
            window,
            cx,
        );
    }
}
