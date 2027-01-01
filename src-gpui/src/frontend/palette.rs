//! Global command palette (Ctrl+K): finds pages, settings, running processes,
//! services, listening ports and common commands from anywhere, and runs the
//! chosen item with the keyboard alone.
use super::*;
use gpui_kit::component::dialog::Dialog;
use widgets::Field;

/// The largest result list the palette draws at once.
const MAX_RESULTS: usize = 40;

/// What choosing a palette item does. `Page` and the preferences reuse the
/// desktop's ordinary navigation paths.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum PaletteAction {
    Page(String),
    Show(String, String),
    Preference(&'static str, Value),
    Dialog(&'static str),
    Pause,
}

/// One searchable entry. Dynamic entries (processes, services and ports) are
/// kept out of the list shown for an empty query.
#[derive(Clone, Debug)]
pub(super) struct Item {
    pub group: String,
    pub title: String,
    pub subtitle: String,
    pub icon: &'static str,
    pub keywords: String,
    pub action: PaletteAction,
    pub dynamic: bool,
}

impl Item {
    fn haystack(&self) -> String {
        format!(
            "{} {} {} {}",
            self.title, self.subtitle, self.keywords, self.group
        )
        .to_lowercase()
    }
}

/// Ranks `items` for `query`, returning indexes into `items`. With no query
/// only the fixed entries are shown; otherwise every entry whose fields hold
/// all the query's words matches, with title hits ranked first.
pub(super) fn search(items: &[Item], query: &str) -> Vec<usize> {
    let query = query.trim().to_lowercase();
    if query.is_empty() {
        return items
            .iter()
            .enumerate()
            .filter(|(_, item)| !item.dynamic)
            .map(|(index, _)| index)
            .take(MAX_RESULTS)
            .collect();
    }
    let tokens: Vec<&str> = query.split_whitespace().collect();
    let mut scored: Vec<(u8, usize)> = Vec::new();
    for (index, item) in items.iter().enumerate() {
        let haystack = item.haystack();
        if !tokens.iter().all(|token| haystack.contains(token)) {
            continue;
        }
        let title = item.title.to_lowercase();
        let score = if title == query {
            4
        } else if title.starts_with(&query) {
            3
        } else if title.contains(&query) {
            2
        } else if tokens.iter().all(|token| title.contains(token)) {
            1
        } else {
            0
        };
        scored.push((score, index));
    }
    scored.sort_by(|(left_score, left), (right_score, right)| {
        right_score.cmp(left_score).then_with(|| left.cmp(right))
    });
    scored
        .into_iter()
        .take(MAX_RESULTS)
        .map(|(_, index)| index)
        .collect()
}

/// The submenu title for a page's palette entry.
fn page_icon(page: &str) -> &'static str {
    PAGES
        .iter()
        .find(|(name, _)| *name == page)
        .map_or(PAGES[0].1, |(_, glyph)| *glyph)
}

impl Desktop {
    fn palette_static_items(&self) -> Vec<Item> {
        let mut items = Vec::new();
        let group = label("shell.palette.groups.pages");
        for (page, _) in navigation_pages(self.optional_pages()) {
            items.push(Item {
                group: group.clone(),
                title: label(&format!("shell.page.{page}")),
                subtitle: String::new(),
                icon: page_icon(page),
                keywords: format!("page {page}"),
                action: PaletteAction::Page(page.into()),
                dynamic: false,
            });
        }
        let group = label("shell.palette.groups.commands");
        let mut command = |title_key: &str, icon: &'static str, action: PaletteAction| {
            items.push(Item {
                group: group.clone(),
                title: label(title_key),
                subtitle: String::new(),
                icon,
                keywords: String::new(),
                action,
                dynamic: false,
            });
        };
        command(
            "shell.palette.commands.runTask",
            "RunTaskIcon",
            PaletteAction::Dialog("task"),
        );
        command(
            "shell.palette.commands.fileLock",
            "LockIcon",
            PaletteAction::Dialog("filelock"),
        );
        command(
            if self.paused {
                "shell.palette.commands.resume"
            } else {
                "shell.palette.commands.pause"
            },
            if self.paused { "PlayIcon" } else { "PauseIcon" },
            PaletteAction::Pause,
        );
        command(
            "shell.palette.commands.shortcuts",
            "KeyboardIcon",
            PaletteAction::Dialog("shortcuts"),
        );
        command(
            "shell.palette.commands.snapshot",
            "CameraIcon",
            PaletteAction::Dialog("snapshot"),
        );
        let group = label("shell.palette.groups.settings");
        for (section, title) in [
            ("language", "settings.language.title"),
            ("language", "settings.theme.title"),
            ("language", "settings.navigation.title"),
            ("startup", "settings.startup.closeToTray.title"),
            ("startup", "settings.startup.startPage.title"),
            ("hotkey", "settings.hotkey.title"),
            ("hotkey", "settings.shortcuts.title"),
            ("motion", "settings.motion.window.title"),
            ("motion", "settings.motion.ui.title"),
            ("data", "settings.data.history.title"),
            ("rules", "settings.rules.title"),
            ("notifications", "shell.alerts.title"),
            ("update", "settings.update.auto.title"),
            ("privilege", "settings.sections.privilege"),
        ] {
            items.push(Item {
                group: group.clone(),
                title: label(title),
                subtitle: label(&format!("settings.sections.{section}")),
                icon: "SettingsIcon",
                keywords: format!("setting settings {section}"),
                action: PaletteAction::Preference("settingsSection", json!(section)),
                dynamic: false,
            });
        }
        items
    }

    fn palette_dynamic_items(&self) -> Vec<Item> {
        let mut items = Vec::new();
        let group = label("shell.palette.groups.processes");
        for process in values(&self.snapshot["processes"]) {
            let pid = process["pid"].as_u64().unwrap_or(0);
            if pid == 0 {
                continue;
            }
            let name = text(process, "name");
            if name.is_empty() {
                continue;
            }
            let description = text(process, "description");
            let path = text(process, "path");
            let subtitle = if !description.is_empty() {
                format!("PID {pid} · {description}")
            } else {
                format!("PID {pid}")
            };
            items.push(Item {
                group: group.clone(),
                title: name.to_owned(),
                subtitle,
                icon: "AppIcon",
                keywords: format!("process pid {pid} {description} {path}"),
                action: PaletteAction::Preference(
                    "revealProcess",
                    json!({"pid": process["pid"], "createTime": process["createTime"]}),
                ),
                dynamic: true,
            });
        }
        let group = label("shell.palette.groups.services");
        for service in self.data.get("services").map(values).unwrap_or_default() {
            let name = text(service, "name");
            if name.is_empty() {
                continue;
            }
            let display = text(service, "displayName");
            let description = text(service, "description");
            let title = if display.is_empty() { name } else { display };
            items.push(Item {
                group: group.clone(),
                title: title.to_owned(),
                subtitle: format!("{} · {}", name, text(service, "state")),
                icon: "ServicesIcon",
                keywords: format!("service {name} {display} {description}"),
                action: PaletteAction::Show("services".into(), name.to_owned()),
                dynamic: true,
            });
        }
        let group = label("shell.palette.groups.ports");
        let connections = self.connections.as_deref().cloned().unwrap_or(Value::Null);
        for connection in values(&connections) {
            let Some(port) = connection["localPort"].as_u64() else {
                continue;
            };
            let listening = text(connection, "state") == "listen"
                || (connection["state"].is_null()
                    && connection["remoteAddress"].is_null()
                    && connection["direction"].as_str() == Some("bound"));
            if !listening {
                continue;
            }
            let protocol = text(connection, "protocol").to_uppercase();
            let address = text(connection, "localAddress");
            let service = text(connection, "service");
            items.push(Item {
                group: group.clone(),
                title: format!("{protocol} :{port}"),
                subtitle: if service.is_empty() {
                    address.to_owned()
                } else {
                    format!("{address} · {service}")
                },
                icon: "NetworkIcon",
                keywords: format!("port listen {protocol} {address} {port} {service}"),
                action: PaletteAction::Show("network".into(), port.to_string()),
                dynamic: true,
            });
        }
        items
    }

    fn palette_items(&self) -> Vec<Item> {
        let mut items = self.palette_static_items();
        items.extend(self.palette_dynamic_items());
        items
    }

    fn palette_query(&self, cx: &App) -> String {
        self.forms
            .get("paletteSearch")
            .map(|input| input.read(cx).value().to_string())
            .unwrap_or_default()
    }

    fn palette_ranked(&self, cx: &App) -> (Vec<Item>, Vec<usize>) {
        let items = self.palette_items();
        let ranked = search(&items, &self.palette_query(cx));
        (items, ranked)
    }

    pub(in crate::frontend) fn open_palette(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.palette_selected = 0;
        self.open_dialog("palette", json!({}), window, cx);
    }

    /// Moves the palette's selection by `delta`, wrapping at both ends.
    fn palette_move(&mut self, delta: isize, cx: &App) {
        let (_, ranked) = self.palette_ranked(cx);
        if ranked.is_empty() {
            self.palette_selected = 0;
            return;
        }
        let count = ranked.len() as isize;
        let next = (self.palette_selected as isize + delta).rem_euclid(count);
        self.palette_selected = next as usize;
    }

    /// Runs the item at `index` in `items` and closes the palette.
    fn palette_activate(
        &mut self,
        action: PaletteAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.close_overlay(window, cx);
        match action {
            PaletteAction::Page(page) => self.act(Action::Page(page), window, cx),
            PaletteAction::Show(page, query) => self.act(Action::Show(page, query), window, cx),
            PaletteAction::Preference(key, value) => self.preference(key, value, window, cx),
            PaletteAction::Dialog(kind) => {
                self.open_dialog(kind, json!({}), window, cx);
            }
            PaletteAction::Pause => self.act(Action::Pause, window, cx),
        }
        cx.notify();
    }

    fn palette_enter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let query = self.palette_query(cx);
        let items = self.palette_items();
        let ranked = search(&items, &query);
        if let Some(index) = ranked.get(self.palette_selected)
            && let Some(item) = items.get(*index)
        {
            let action = item.action.clone();
            self.palette_activate(action, window, cx);
        }
    }

    pub(in crate::frontend) fn palette_dialog(
        &mut self,
        dialog: Dialog,
        id: u64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Dialog {
        let p = self.palette;
        let query = self.palette_query(cx);
        let items = self.palette_items();
        let ranked = search(&items, &query);
        if ranked.is_empty() {
            self.palette_selected = 0;
        } else if self.palette_selected >= ranked.len() {
            self.palette_selected = ranked.len() - 1;
        }
        let selected = self.palette_selected;
        let input = self.forms.get("paletteSearch").cloned();
        let rows = if ranked.is_empty() {
            div()
                .flex()
                .items_center()
                .justify_center()
                .h(px(64.))
                .text_size(theme::font(13.))
                .text_color(p.muted)
                .child(label("shell.palette.empty"))
                .into_any_element()
        } else {
            div()
                .id(("palette-list", id))
                .flex()
                .flex_col()
                .gap(px(2.))
                .max_h(px(360.))
                .overflow_y_scroll()
                .children(ranked.iter().enumerate().map(|(position, index)| {
                    let item = &items[*index];
                    let action = item.action.clone();
                    let active = position == selected;
                    let second = if item.subtitle.is_empty() {
                        item.group.clone()
                    } else {
                        format!("{} · {}", item.group, item.subtitle)
                    };
                    div()
                        .id(("palette-row", id as usize * 64 + position))
                        .role(Role::Button)
                        .aria_label(item.title.clone())
                        .flex()
                        .items_center()
                        .gap(px(10.))
                        .h(px(44.))
                        .px(px(10.))
                        .rounded(px(6.))
                        .when(active, |d| d.bg(p.accent.opacity(0.14)))
                        .when(!active, |d| d.hover(move |s| s.bg(p.hover)))
                        .child(
                            icon(item.icon, if active { p.accent } else { p.muted }).size(px(16.)),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .child(
                                    div()
                                        .truncate()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .child(item.title.clone()),
                                )
                                .child(
                                    div()
                                        .truncate()
                                        .text_size(theme::font(11.))
                                        .text_color(p.muted)
                                        .child(second),
                                ),
                        )
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.palette_activate(action.clone(), window, cx)
                        }))
                        .into_any_element()
                }))
                .into_any_element()
        };
        let content = div()
            .flex()
            .flex_col()
            .gap(px(10.))
            .pt(px(18.))
            .px(px(18.))
            .pb(px(14.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .text_size(theme::font(12.))
                    .text_color(p.muted)
                    .child(icon("SearchIcon", p.accent).size(px(14.)))
                    .child(label("shell.palette.label")),
            )
            .when_some(input, |d, input| {
                d.child(self.text_field(
                    &input,
                    widgets::input(&input),
                    Field::Boxed,
                    label("shell.palette.placeholder").into(),
                    true,
                    window,
                    cx,
                ))
            })
            .child(rows)
            .capture_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                let key = event.keystroke.key.as_str();
                let m = event.keystroke.modifiers;
                if m.control && !m.alt && !m.shift && !m.platform && key == "k" {
                    this.close_overlay(window, cx);
                    cx.stop_propagation();
                    return;
                }
                match key {
                    "up" => {
                        this.palette_move(-1, cx);
                        cx.stop_propagation();
                        cx.notify();
                    }
                    "down" => {
                        this.palette_move(1, cx);
                        cx.stop_propagation();
                        cx.notify();
                    }
                    "enter" => {
                        this.palette_enter(window, cx);
                        cx.stop_propagation();
                    }
                    "escape" => {
                        this.close_overlay(window, cx);
                        cx.stop_propagation();
                    }
                    _ => {}
                }
            }));
        dialog.child(self.dialog_body(id).child(content)).footer(
            self.measure(id, 1).child(
                self.dialog_footer()
                    .justify_between()
                    .text_size(theme::font(11.))
                    .text_color(p.muted)
                    .child(label("shell.palette.hint")),
            ),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::{Item, PaletteAction, search};
    use serde_json::json;

    fn item(title: &str, subtitle: &str, keywords: &str, dynamic: bool) -> Item {
        Item {
            group: "g".into(),
            title: title.into(),
            subtitle: subtitle.into(),
            icon: "SearchIcon",
            keywords: keywords.into(),
            action: PaletteAction::Page("processes".into()),
            dynamic,
        }
    }

    #[test]
    fn empty_query_shows_only_fixed_entries() {
        let items = vec![
            item("Processes", "", "page processes", false),
            item("notepad.exe", "PID 4", "process", true),
        ];
        assert_eq!(search(&items, ""), [0]);
        assert_eq!(search(&items, "   "), [0]);
    }

    #[test]
    fn all_words_must_match_any_field() {
        let items = vec![
            item(
                "Spooler",
                "Spooler · running",
                "service print spooler",
                true,
            ),
            item("explorer.exe", "PID 100", "process shell", true),
        ];
        assert_eq!(search(&items, "print"), [0]);
        assert_eq!(search(&items, "pid 100"), [1]);
        assert!(search(&items, "print explorer").is_empty());
        assert!(search(&items, "missing").is_empty());
    }

    #[test]
    fn title_prefix_and_exact_matches_rank_first() {
        let items = vec![
            item("Network settings", "settings", "", false),
            item("Network", "", "", false),
            item("network adapter", "", "", false),
            item("Settings", "network", "", false),
        ];
        // Exact title first, then titles starting with the query in menu order.
        assert_eq!(search(&items, "network"), [1, 0, 2, 3]);
        assert_eq!(search(&items, "SETTINGS"), [3, 0]);
    }

    #[test]
    fn actions_keep_their_values() {
        let reveal = Item {
            action: PaletteAction::Preference("revealProcess", json!({"pid": 42, "createTime": 7})),
            ..item("a.exe", "", "", true)
        };
        assert_eq!(
            reveal.action.clone(),
            PaletteAction::Preference("revealProcess", json!({"pid": 42, "createTime": 7}))
        );
    }
}
