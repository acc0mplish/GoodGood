//! Page composition keeps domain queries separate from native widgets.
mod about;
mod audit;
pub(in crate::frontend) mod components;
pub(in crate::frontend) mod debug;
mod details;
mod devices;
mod history;
mod logs;
pub(in crate::frontend) mod performance;
mod process_watch;
mod settings;
pub(in crate::frontend) mod traffic;
pub(in crate::frontend) mod traffic_kind;
pub(in crate::frontend) mod traffic_timing;
mod vitals;
use super::*;
pub(super) use details::{cpu_time, date_time, date_time_samples};
use gpui_kit::component::ActiveTheme;
impl Desktop {
    /// A list's card with its optional right-hand inspector. While the pane
    /// opens or closes the list keeps the card's width and is drawn narrower,
    /// while the pane is drawn moved; both replay their last paint instead of
    /// laying out every row again on each frame.
    fn list_card(
        &mut self,
        table: AnyElement,
        footer: Option<AnyElement>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let dragging = self.drag.as_ref().is_some_and(|drag| drag.0 == "details");
        let target = if self.details_shown() {
            px(self.details_display_width(window))
        } else {
            px(0.)
        };
        let width = gpui_kit::base::motion::transition(
            "details-width",
            target,
            if dragging {
                gpui_kit::base::motion::Transition::new(Duration::ZERO)
            } else {
                theme::transition()
            },
            window,
            cx,
        );
        let sliding = (width - target).abs() > px(0.01);
        let (reserved, hidden) = if sliding {
            (px(0.), width)
        } else {
            (width, px(0.))
        };
        let details = (width > px(0.5)).then(|| {
            (
                div().w(width).h_full().flex_shrink_0(),
                self.details_pane(width, window, cx),
            )
        });
        let (spacer, pane) = details.unzip();
        let list = super::shift::clipped(
            div()
                .absolute()
                .top_0()
                .left_0()
                .bottom_0()
                .right(reserved)
                .child(table),
            px(0.),
            hidden,
        );
        // Drawn here rather than in the table, at the edge the list shows.
        let bar = self
            .table_scrollbar(cx)
            .map(|bar| super::shift::shifted(bar, point(-hidden, px(0.)), 1.));
        let filtered = !self.query.trim().is_empty();
        let accent = self.palette.accent;
        let processes = self.page == "processes";
        let inspect_panel = if processes {
            self.inspect_panel_ui(window, cx)
        } else {
            None
        };
        div()
            .flex_1()
            .min_h_0()
            .mx(px(12.))
            .flex()
            .relative()
            // The interface's 3 px ring (a spread box shadow) as a border just
            // outside the card: GPUI paints a shadow under the whole box, where
            // it would tint the translucent card itself.
            .when(filtered, |d| {
                d.child(
                    div()
                        .absolute()
                        .top(px(-3.))
                        .left(px(-3.))
                        .right(px(-3.))
                        .bottom(px(-3.))
                        .rounded(px(11.))
                        .border(px(3.))
                        .border_color(accent.opacity(0.16)),
                )
            })
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .border_1()
                    .border_color(if filtered {
                        accent.opacity(0.7)
                    } else {
                        self.palette.stroke
                    })
                    .rounded(px(8.))
                    .overflow_hidden()
                    .bg(self.palette.layer)
                    .child(
                        div()
                            .relative()
                            .flex_1()
                            .min_h_0()
                            .flex()
                            .child(list)
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .min_h_0()
                                    .relative()
                                    // The accent header separator, over the table's
                                    // own (its component colour).
                                    .when(filtered && processes, |d| {
                                        d.child(
                                            div()
                                                .absolute()
                                                .top(tables::process_header_height() - px(1.))
                                                .left_0()
                                                .right_0()
                                                .h(px(1.))
                                                .bg(accent.opacity(0.4)),
                                        )
                                    }),
                            )
                            .children(spacer)
                            .children(pane)
                            .children(bar),
                    )
                    .children(inspect_panel)
                    .when_some(footer, |d, footer| d.child(footer)),
            )
            .into_any_element()
    }

    pub(in crate::frontend) fn page_content(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        match self.page.as_str() {
            "processes" => {
                if self.snapshot.is_null() {
                    return div()
                        .flex_1()
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(tr!("shell.loadingProcesses"))
                        .into_any_element();
                }
                let vitals = self.vitals_band(window, cx);
                let table = self.table_view(window, cx);
                let card = self.list_card(table, None, window, cx);
                let pins = self.pins_controls(cx);
                let conditions = self.conditions_controls(cx);
                div()
                    .relative()
                    .size_full()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .child(vitals)
                    .child(
                        div()
                            .flex_shrink_0()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap(px(8.))
                            .px(px(12.))
                            .pb(px(6.))
                            .child(conditions)
                            .child(div().w(px(1.)).h(px(18.)).bg(self.palette.stroke))
                            .child(pins),
                    )
                    .when_some(self.process_batch_bar(cx), |d, bar| d.child(bar))
                    .child(card)
                    .into_any_element()
            }
            "performance" => self.performance_view(window, cx),
            "history" => self.history_view(window, cx),
            "components" => self.components_view(window, cx),
            "settings" => self.settings_view(window, cx),
            "about" => self.about_view(window, cx),
            "audit" => self.audit_view(window, cx),
            "devices" => self.devices_view(window, cx),
            "logs" => self.logs_view(window, cx),
            "network" if self.network_view == "traffic" => self.traffic_view(window, cx),
            "network" if self.network_view == "debug" => self.debug_view(window, cx),
            "containers" => {
                let table = self.table_view(window, cx);
                let footer = self.containers_footer().map(|(summary, note)| {
                    div()
                        .flex_shrink_0()
                        .px_3()
                        .py_1p5()
                        .border_t_1()
                        .border_color(self.palette.stroke)
                        .flex()
                        .justify_between()
                        .items_center()
                        .gap_3()
                        .text_size(theme::font(12.))
                        .text_color(self.palette.muted)
                        .child(summary)
                        .child(div().truncate().child(note))
                        .into_any_element()
                });
                self.list_card(table, footer, window, cx)
            }
            "services" | "startup" | "network" => {
                let table = self.table_view(window, cx);
                if self.page == "network" {
                    let closed = self.connection_tab == "closed";
                    let items = self.connections.as_deref().map(values).unwrap_or_default();
                    let count = |predicate: &dyn Fn(&Value) -> bool| {
                        items.iter().filter(|item| predicate(item)).count()
                    };
                    let summary = if closed {
                        tr!(
                            "connections.closedSummary",
                            count = self.connection_history.len()
                        )
                    } else {
                        let tcp = count(&|c| text(c, "protocol") == "tcp");
                        let udp = count(&|c| text(c, "protocol") == "udp");
                        let listen = count(&|c| text(c, "state") == "listen");
                        let established = count(&|c| text(c, "state") == "established");
                        let closing = count(&|c| {
                            matches!(
                                text(c, "state"),
                                "finWait1" | "finWait2" | "closeWait" | "closing" | "lastAck"
                            )
                        });
                        format!(
                            "TCP {tcp} · {} {udp} · {} {listen} · {} {established} · {} {closing}",
                            label("connections.protocolFilter.udp"),
                            label("connections.filter.listen.label"),
                            label("connections.filter.established.label"),
                            label("connections.filter.closing.label"),
                        )
                    };
                    let tab_button =
                        |id: &'static str, key: &'static str, tab: &'static str, active: bool| {
                            self.btn_small(
                                id,
                                label(key),
                                None,
                                if active {
                                    widgets::Tone::Accent
                                } else {
                                    widgets::Tone::Ghost
                                },
                            )
                            .on_click(cx.listener(
                                move |this, _, window, cx| {
                                    this.act(Action::Connections(tab.to_owned()), window, cx);
                                },
                            ))
                        };
                    let action = if closed {
                        self.btn_small(
                            "connections-clear-closed",
                            label("connections.clearClosed"),
                            None,
                            widgets::Tone::Plain,
                        )
                        .disabled(self.connection_history.len() == 0)
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.act(Action::Connections("clearClosed".into()), window, cx);
                        }))
                    } else {
                        self.btn_small(
                            "connections-close-all",
                            label("connections.menu.closeAll"),
                            None,
                            widgets::Tone::Plain,
                        )
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.act(Action::Connections("closeAll".into()), window, cx);
                        }))
                    };
                    let footer = div()
                        .flex_shrink_0()
                        .px_3()
                        .py_1p5()
                        .border_t_1()
                        .border_color(self.palette.stroke)
                        .flex()
                        .justify_between()
                        .items_center()
                        .gap_3()
                        .text_size(theme::font(12.))
                        .text_color(self.palette.muted)
                        .child(
                            div()
                                .flex()
                                .min_w_0()
                                .items_center()
                                .gap_2()
                                .child(tab_button(
                                    "connections-tab-active",
                                    "connections.tab.active",
                                    "active",
                                    !closed,
                                ))
                                .child(tab_button(
                                    "connections-tab-closed",
                                    "connections.tab.closed",
                                    "closed",
                                    closed,
                                ))
                                .child(div().min_w_0().truncate().child(summary)),
                        )
                        .child(
                            div()
                                .flex()
                                .min_w_0()
                                .items_center()
                                .gap_2()
                                .child(div().min_w_0().truncate().child(label(if closed {
                                    "connections.closedNote"
                                } else {
                                    "connections.note"
                                })))
                                .child(action),
                        )
                        .into_any_element();
                    return self.list_card(table, Some(footer), window, cx);
                }
                let footer = match self.page.as_str() {
                    "containers" => self.containers_footer(),
                    "services" => {
                        let items: Vec<&Value> = self
                            .rows
                            .iter()
                            .filter(|row| row.section.is_none())
                            .map(|row| &row.raw)
                            .collect();
                        let running = items
                            .iter()
                            .filter(|s| text(s, "state") == "running")
                            .count();
                        Some((
                            tr!("services.summary", running = running, total = items.len()),
                            label("services.manageHint"),
                        ))
                    }
                    "startup" => {
                        let items: Vec<&Value> = self
                            .rows
                            .iter()
                            .filter(|row| row.section.is_none())
                            .map(|row| &row.raw)
                            .collect();
                        if self
                            .filters
                            .get("startup.locationFilter")
                            .is_some_and(|choice| choice == "advanced")
                        {
                            let changed = items
                                .iter()
                                .filter(|s| s["isDefault"].as_bool() == Some(false))
                                .count();
                            Some((
                                tr!(
                                    "startup.advancedSummary",
                                    changed = changed,
                                    total = items.len()
                                ),
                                label("startup.advancedNote"),
                            ))
                        } else {
                            let enabled = items.iter().filter(|s| boolean(s, "enabled")).count();
                            Some((
                                tr!("startup.summary", enabled = enabled, total = items.len()),
                                label("startup.note"),
                            ))
                        }
                    }
                    _ => None,
                };
                // Stretched in the page's column: a full width plus the margins
                // would push the card's right edge and its scrollbar out of the window.
                div()
                    .flex_1()
                    .min_h_0()
                    .mx(px(12.))
                    .flex()
                    .flex_col()
                    .border_1()
                    .border_color(self.palette.stroke)
                    .rounded(px(8.))
                    .overflow_hidden()
                    .bg(self.palette.layer)
                    .when(self.page == "services", |d| {
                        d.child(self.service_dependencies_panel(cx))
                    })
                    .child(div().flex_1().min_h_0().child(table))
                    .when_some(footer, |d, (summary, note)| {
                        d.child(
                            div()
                                .flex_shrink_0()
                                .px_3()
                                .py_1p5()
                                .border_t_1()
                                .border_color(self.palette.stroke)
                                .flex()
                                .justify_between()
                                .items_center()
                                .gap_3()
                                .text_size(theme::font(12.))
                                .text_color(self.palette.muted)
                                .child(summary)
                                .child(div().truncate().child(note)),
                        )
                    })
                    .into_any_element()
            }
            _ => div().into_any_element(),
        }
    }
    /// The selected service's dependencies, above its table: what it needs
    /// and the services that would stop with it. Unreadable relations show
    /// as unknown rather than as an error.
    fn service_dependencies_panel(&self, cx: &mut Context<Self>) -> AnyElement {
        let p = self.palette;
        let Some(name) = self.selected.get("services").cloned() else {
            return div().into_any_element();
        };
        let services = self.data.get("services").map(values).unwrap_or_default();
        let service = services
            .iter()
            .find(|service| text(service, "name").eq_ignore_ascii_case(&name));
        let display = service
            .map(|service| text(service, "displayName").to_owned())
            .filter(|display| !display.is_empty())
            .unwrap_or_else(|| name.clone());
        let dependencies = self
            .data
            .get("serviceDependencies")
            .filter(|value| text(value, "name").eq_ignore_ascii_case(&name));
        let dependency_chip = |name: &str, group: bool, state: &str| {
            let resolved = if group {
                None
            } else {
                services
                    .iter()
                    .find(|service| text(service, "name").eq_ignore_ascii_case(name))
            };
            let title = if group {
                tr!("services.dependencies.group", name = name)
            } else {
                resolved
                    .map(|service| {
                        let display = text(service, "displayName");
                        if display.is_empty() {
                            text(service, "name").to_owned()
                        } else {
                            display.to_owned()
                        }
                    })
                    .unwrap_or_else(|| name.to_owned())
            };
            let state_text = resolved
                .map(|service| text(service, "state"))
                .filter(|state| !state.is_empty())
                .map(|state| label(&format!("services.state.{state}")))
                .unwrap_or_default();
            let _ = state;
            div()
                .px(px(8.))
                .py(px(3.))
                .rounded(px(4.))
                .border_1()
                .border_color(p.stroke)
                .bg(p.control)
                .text_size(theme::font(12.))
                .child(if state_text.is_empty() {
                    title
                } else {
                    format!("{title} · {state_text}")
                })
                .into_any_element()
        };
        let section = |title: String, state: &str, entries: Vec<AnyElement>| {
            div()
                .flex_1()
                .min_w(px(220.))
                .flex()
                .flex_col()
                .gap(px(6.))
                .child(
                    div()
                        .text_size(theme::font(12.))
                        .text_color(p.muted)
                        .child(title),
                )
                .child(if state != "ok" {
                    div()
                        .text_size(theme::font(12.))
                        .child(label(&format!("services.dependencies.state.{state}")))
                        .into_any_element()
                } else if entries.is_empty() {
                    div()
                        .text_size(theme::font(12.))
                        .text_color(p.muted)
                        .child(label("services.dependencies.none"))
                        .into_any_element()
                } else {
                    div()
                        .flex()
                        .flex_wrap()
                        .gap(px(6.))
                        .children(entries)
                        .into_any_element()
                })
                .into_any_element()
        };
        let body = match dependencies {
            None => div()
                .text_size(theme::font(12.))
                .text_color(p.muted)
                .child(label("services.dependencies.loading"))
                .into_any_element(),
            Some(value) => {
                let required: Vec<AnyElement> = values(&value["required"])
                    .iter()
                    .map(|item| dependency_chip(text(item, "name"), boolean(item, "group"), ""))
                    .collect();
                let dependents: Vec<AnyElement> = values(&value["dependents"])
                    .iter()
                    .filter_map(|item| item.as_str())
                    .map(|name| dependency_chip(name, false, ""))
                    .collect();
                div()
                    .flex()
                    .flex_wrap()
                    .gap(px(16.))
                    .child(section(
                        label("services.dependencies.required"),
                        text(value, "requiredState"),
                        required,
                    ))
                    .child(section(
                        label("services.dependencies.dependents"),
                        text(value, "dependentsState"),
                        dependents,
                    ))
                    .into_any_element()
            }
        };
        let _ = cx;
        div()
            .flex_shrink_0()
            .flex()
            .flex_col()
            .gap(px(8.))
            .px(px(14.))
            .py(px(10.))
            .border_b_1()
            .border_color(p.stroke)
            .bg(p.layer)
            .child(
                div()
                    .text_size(theme::font(13.))
                    .font_weight(theme::LABEL_WEIGHT)
                    .child(tr!("services.dependencies.title", name = display)),
            )
            .child(body)
            .into_any_element()
    }

    /// A column filter of the page's list as its header menu offers it: each
    /// choice, checked when it is the one in force.
    pub(in crate::frontend) fn filter_menu(&self, filter: &tables::ColumnFilter) -> Vec<MenuItem> {
        let selected = self
            .filters
            .get(filter.preference)
            .map(String::as_str)
            .unwrap_or(filter.default_choice);
        filter
            .choices
            .iter()
            .map(|&(choice, text)| {
                MenuItem::new(
                    label(text),
                    Action::Preference(format!("filter.{}", filter.preference), json!(choice)),
                )
                .checked(selected == choice)
            })
            .collect()
    }
    /// The history page's time range in the page bar (`compact`: as a
    /// drop-down), and its "Latest".
    pub(in crate::frontend) fn page_controls(
        &self,
        compact: bool,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let mut row = div().flex().items_center().gap_2();
        if self.page == "history" {
            row = row.child(
                self.choice(
                    "history-range",
                    history::RANGES
                        .into_iter()
                        .map(|(key, _)| {
                            (
                                history::range_label(key),
                                None,
                                Action::Preference("historyRange".into(), json!(key)),
                                self.history_range == key,
                            )
                        })
                        .collect(),
                    compact,
                    cx,
                ),
            );
            if let Some((from, to)) = self.history_zoom {
                row = row
                    .child(
                        div()
                            .h(px(28.))
                            .px(px(8.))
                            .flex()
                            .items_center()
                            .rounded(px(4.))
                            .border_1()
                            .border_color(self.palette.stroke)
                            .bg(self.palette.layer)
                            .text_size(theme::font(12.))
                            .text_color(self.palette.muted)
                            .font_features(theme::tabular())
                            .child(history::zoom_label(from, to)),
                    )
                    .child(
                        self.btn(
                            "history-reset-zoom",
                            label("history.zoom.reset"),
                            Some("ResetIcon"),
                            widgets::Tone::Plain,
                        )
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.history_reset_zoom(window, cx);
                        })),
                    );
            }
            let can_export = !self.history_exporting
                && self
                    .data
                    .get("historySeries")
                    .is_some_and(|series| !values(series).is_empty());
            row = row.child(
                self.btn(
                    "history-export",
                    label("history.export.button"),
                    Some("DownloadIcon"),
                    widgets::Tone::Plain,
                )
                .disabled(!can_export)
                .when(!can_export, |button| button.opacity(0.6))
                .on_click(cx.listener(|this, _, window, cx| {
                    this.act(
                        Action::Preference("historyExport".into(), Value::Null),
                        window,
                        cx,
                    )
                }))
                .tooltip(|window, cx| widgets::tooltip(label("history.export.button"), window, cx)),
            );
            if self.history_cursor.is_some() {
                // A plain `.btn` whose text is not a `.btn-text`: it keeps its
                // label at every compact level of the page bar.
                row = row.child(
                    self.btn(
                        "history-latest",
                        label("history.latest.label"),
                        None,
                        widgets::Tone::Plain,
                    )
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.act(
                            Action::Preference("historyLatest".into(), Value::Null),
                            window,
                            cx,
                        )
                    }))
                    .tooltip(|window, cx| {
                        widgets::tooltip(label("history.latest.title"), window, cx)
                    }),
                );
            }
        }
        row.into_any_element()
    }
    /// The bar above the process list when several rows are selected.
    pub(in crate::frontend) fn process_batch_bar(&self, cx: &Context<Self>) -> Option<Div> {
        if self.page != "processes" {
            return None;
        }
        let count = self
            .rows
            .iter()
            .filter(|row| row.section.is_none() && self.process_multi.contains(&row.key))
            .count();
        if count < 2 {
            return None;
        }
        let members = self.process_multi_members();
        if members.is_empty() {
            return None;
        }
        let p = self.palette;
        let name = label("processes.multi.name");
        let args = |extra: Value| {
            let mut value =
                json!({"members": members.clone(), "name": name.clone(), "multi": true});
            if let (Some(target), Some(source)) = (value.as_object_mut(), extra.as_object()) {
                for (key, item) in source {
                    target.insert(key.clone(), item.clone());
                }
            }
            value
        };
        let efficient = members.iter().all(|member| boolean(member, "efficiency"));
        let mut suspend_items = Vec::new();
        let running: Vec<Value> = members
            .iter()
            .filter(|member| !boolean(member, "frozen") && !boolean(member, "suspended"))
            .cloned()
            .collect();
        let suspended: Vec<Value> = members
            .iter()
            .filter(|member| !boolean(member, "frozen") && boolean(member, "suspended"))
            .cloned()
            .collect();
        for (list, on, key) in [
            (running, true, "processes.menu.suspend"),
            (suspended, false, "processes.menu.resume"),
        ] {
            if list.is_empty() {
                continue;
            }
            suspend_items.push(MenuItem::new(
                label(key),
                Action::Dialog(
                    "suspend".into(),
                    json!({"members": list, "name": name.clone(), "on": on, "multi": true}),
                ),
            ));
        }
        let priority_items = [
            "realtime",
            "high",
            "aboveNormal",
            "normal",
            "belowNormal",
            "idle",
        ]
        .into_iter()
        .map(|priority| {
            MenuItem::new(
                label(&format!("processes.priority.{priority}")),
                Action::Dialog("priority".into(), args(json!({"priority": priority}))),
            )
        })
        .collect::<Vec<_>>();
        let chip = |id: &str, key: &str, glyph: Option<&str>, action: Action| {
            self.filter_chip(id, label(key), glyph, false, action, cx)
        };
        let mut bar = div()
            .flex_shrink_0()
            .flex()
            .items_center()
            .flex_wrap()
            .gap(px(6.))
            .px(px(12.))
            .pb(px(6.))
            .child(
                div()
                    .mr(px(4.))
                    .text_size(theme::font(12.))
                    .text_color(p.muted)
                    .child(tr!("processes.multi.selected", count = count)),
            )
            .child(chip(
                "batch-end",
                "actions.endAll",
                Some("EndIcon"),
                Action::Dialog("end".into(), args(json!({}))),
            ))
            .child(chip(
                "batch-efficiency",
                "common.efficiencyMode",
                Some("LeafIcon"),
                Action::Dialog("efficiency".into(), args(json!({"on": !efficient}))),
            ))
            .child(chip(
                "batch-priority",
                "processes.menu.setPriority",
                Some("GaugeIcon"),
                Action::Popup(priority_items),
            ));
        if !suspend_items.is_empty() {
            bar = bar.child(chip(
                "batch-suspend",
                "processes.menu.suspend",
                Some("PauseIcon"),
                Action::Popup(suspend_items),
            ));
        }
        bar = bar.child(chip(
            "batch-clear",
            "processes.multi.clear",
            Some("DismissIcon"),
            Action::ClearMulti,
        ));
        Some(bar)
    }

    pub(in crate::frontend) fn preference(
        &mut self,
        key: &str,
        value: Value,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match key {
            // Opening and closing the pipe on the interface thread keeps the
            // status read asked for right after the switch seeing the new state.
            "aiAccess" => {
                let on = value.as_bool().unwrap_or(false);
                crate::automation::apply(&self.host, on);
                self.prefs.set(key, json!(on));
                cx.notify();
                return;
            }
            "diskUnit" => {
                let unit = match value.as_str() {
                    Some("MB") => "MB",
                    Some("MiB") => "MiB",
                    Some("GB") => "GB",
                    Some("GiB") => "GiB",
                    _ => "auto",
                };
                crate::frontend::theme::set_disk_unit(unit);
                self.prefs.set(key, unit);
                cx.notify();
                return;
            }
            "aiAccessProcessSettings" | "aiAccessTerminate" => {
                let on = value.as_bool().unwrap_or(false);
                self.ai_action_preference(key, on, cx);
                return;
            }
            "containersPage" => {
                self.set_containers_page(value.as_bool().unwrap_or(false), window, cx);
                return;
            }
            "auditPage" => {
                self.set_audit_page(value.as_bool().unwrap_or(false), window, cx);
                return;
            }
            "devicesPage" => {
                self.set_devices_page(value.as_bool().unwrap_or(true), window, cx);
                return;
            }
            "devices.dropout" => {
                self.act(
                    Action::Devices(super::devices::DevicesAction::SetDropout(
                        value.as_bool().unwrap_or(false),
                    )),
                    window,
                    cx,
                );
                return;
            }
            "logsPage" => {
                self.set_logs_page(value.as_bool().unwrap_or(false), window, cx);
                return;
            }
            "hideSystem.processes" | "hideSystem.network" => {
                self.prefs.set(key, value.as_bool().unwrap_or(false));
                self.rebuild_rows(false, cx);
                cx.notify();
                return;
            }
            tables::HOLD_ORDER => {
                self.prefs.set(key, value.as_bool().unwrap_or(true));
                // Turned off under the pointer: the rows re-sort at once.
                if self.page == "processes" {
                    self.rebuild_rows(self.holds_order(), cx);
                }
                cx.notify();
                return;
            }
            model::USER_GROUPING => {
                self.prefs
                    .set(key, model::UserGrouping::parse(&value).key());
                self.rebuild_rows(false, cx);
                cx.notify();
                return;
            }
            model::TREE_SUBTREE_SUM => {
                self.prefs.set(key, value.as_bool().unwrap_or(true));
                self.rebuild_rows(false, cx);
                cx.notify();
                return;
            }
            model::TREE_DEPTH => {
                let depth = match value.as_str() {
                    Some("1") => "1",
                    Some("2") => "2",
                    Some("3") => "3",
                    _ => "off",
                };
                self.prefs.set(key, depth);
                // Changing the initial depth discards the manual folds so the
                // new starting shape is visible at once.
                self.tree_expanded.clear();
                self.tree_folded.clear();
                self.rebuild_rows(false, cx);
                cx.notify();
                return;
            }
            "processColumnsAutoWidth" => {
                let mut preferences = columns::Preferences::load(&self.prefs);
                preferences.auto_width = value.as_bool().unwrap_or(true);
                if !preferences.auto_width && preferences.widths.is_empty() {
                    self.capture_process_widths(&mut preferences, cx);
                }
                // Turned on again: every column follows its contents.
                if preferences.auto_width {
                    preferences.overrides.clear();
                }
                self.set_process_columns(preferences, cx);
                return;
            }
            "processColumnsFullWidth" => {
                let mut preferences = columns::Preferences::load(&self.prefs);
                preferences.full_width = value.as_bool().unwrap_or(false);
                self.set_process_columns(preferences, cx);
                return;
            }
            "fitProcessColumn" => {
                if let Some(key) = value.as_str() {
                    self.fit_process_column_now(key, cx);
                }
                return;
            }
            "processColumnsReset" => {
                self.set_process_columns(columns::Preferences::default(), cx);
                return;
            }
            "applyColumnPreset" => {
                if let Some(name) = value.as_str() {
                    self.apply_column_preset(name, cx);
                }
                return;
            }
            "deleteColumnPreset" => {
                if let Some(name) = value.as_str() {
                    self.delete_column_preset(name, cx);
                }
                return;
            }
            "pinProcess" => {
                self.pin_processes(&value, cx);
                return;
            }
            "unpinAllProcesses" => {
                self.unpin_all_processes(cx);
                return;
            }
            "processPinnedOnly" => {
                self.prefs
                    .set(pins::PINNED_ONLY, value.as_bool().unwrap_or(false));
                self.rebuild_rows(false, cx);
                cx.notify();
                return;
            }
            "processCondition" => {
                if let Some(condition) = value["condition"]
                    .as_str()
                    .and_then(conditions::Condition::parse)
                {
                    self.toggle_process_condition(
                        condition,
                        value["on"].as_bool().unwrap_or(true),
                        cx,
                    );
                }
                return;
            }
            "processConditionMode" => {
                if let Some(mode) = value.as_str() {
                    self.set_process_condition_mode(conditions::ConditionMode::parse(mode), cx);
                }
                return;
            }
            "clearProcessConditions" => {
                self.clear_process_conditions(cx);
                return;
            }
            "applySearchPreset" => {
                if let Some(name) = value.as_str() {
                    self.apply_search_preset(name, window, cx);
                }
                return;
            }
            "deleteSearchPreset" => {
                if let Some(name) = value.as_str() {
                    self.delete_search_preset(name, cx);
                }
                return;
            }
            "processSort" => {
                if let Some(key) = value["key"].as_str() {
                    self.sort_processes(key, value["desc"].as_bool().unwrap_or(false), cx);
                }
                return;
            }
            "toggleProcessColumn" => {
                if let Some(key) = value.as_str() {
                    self.toggle_process_column(key, cx);
                }
                return;
            }
            "inspectTab" | "inspectSort" | "inspectOpen" | "inspectClose" => {
                self.inspect_preference(key, &value, window, cx);
                return;
            }
            "audioSetMuted" => {
                let pids: Vec<u32> = values(value.get("pids").unwrap_or(&Value::Null))
                    .iter()
                    .filter_map(|pid| pid.as_u64())
                    .filter_map(|pid| u32::try_from(pid).ok())
                    .collect();
                let muted = boolean(&value, "muted");
                self.audio_set_muted(pids, muted, window, cx);
                return;
            }
            "audioSetVolume" => {
                let pids: Vec<u32> = values(value.get("pids").unwrap_or(&Value::Null))
                    .iter()
                    .filter_map(|pid| pid.as_u64())
                    .filter_map(|pid| u32::try_from(pid).ok())
                    .collect();
                let volume = number(&value, "volume") as f32;
                self.audio_set_volume(pids, volume, window, cx);
                return;
            }
            "columnsCategory" => {
                self.column_category(value.as_str().unwrap_or("all"), window, cx);
                return;
            }
            "finishOnboarding" => {
                self.finish_onboarding(window, cx);
                return;
            }
            "configurePrivilege" => {
                self.request(
                    "complete_onboarding",
                    json!({"version":welcome::configuration()["onboardingVersion"]}),
                    Some("settings"),
                    window,
                    cx,
                );
                self.act(Action::CloseOverlay, window, cx);
                self.preference("settingsSection", json!("privilege"), window, cx);
                return;
            }
            "uiMotion" => {
                self.prefs.set(
                    "motion.ui",
                    match value.as_str() {
                        Some("on") => Some(true),
                        Some("off") => Some(false),
                        _ => None,
                    },
                );
                self.apply_motion(cx);
                cx.notify();
                return;
            }
            "windowMotion" => {
                self.prefs.set(
                    "motion.window",
                    match value.as_str() {
                        Some("on") => Some(true),
                        Some("off") => Some(false),
                        _ => None,
                    },
                );
                self.apply_motion(cx);
                cx.notify();
                return;
            }
            "motion.chartMode" => {
                self.prefs.set(key, value);
                self.apply_motion(cx);
                cx.notify();
                return;
            }
            "uiScale" => {
                let scale = appearance::SCALE.parse(&value.to_string());
                self.ui_scale = scale;
                self.prefs.set(key, scale);
                // Once this update is over: the new scale resizes the viewport at
                // once, and the window's bounds observers update the desktop,
                // which may not be updated twice at a time.
                window.defer(cx, move |window, cx| {
                    appearance::apply_scale(scale, window, cx)
                });
                cx.notify();
                return;
            }
            "fontSize" => {
                let size = appearance::FONT_SIZE.parse(&value.to_string());
                self.font_size = size;
                self.prefs.set(key, size);
                appearance::apply_font_size(size);
                // Applying the theme again carries the size to the components;
                // every view draws its text again.
                self.set_theme(self.palette.dark, window, cx);
                window.refresh();
                return;
            }
            "fontFamily" => {
                let family = appearance::FontFamily::parse(value.as_str().unwrap_or_default());
                self.font_family = family;
                self.prefs.set(key, family.id());
                // Clear the family caches, register a bundled family once,
                // then apply the theme again and redraw.
                appearance::apply_font_family(family, cx);
                self.set_theme(self.palette.dark, window, cx);
                window.refresh();
                return;
            }
            performance::rail::HIDE => {
                self.set_device_hidden(&value, window);
                cx.notify();
                return;
            }
            performance::rail::RESTORE => {
                self.restore_devices();
                cx.notify();
                return;
            }
            performance::rail::DISK_ORDER => {
                self.set_disk_order(performance::rail::DiskOrder::parse(
                    value.as_str().unwrap_or_default(),
                ));
                cx.notify();
                return;
            }
            performance::rail::RESET_ORDER => {
                self.reset_device_order();
                cx.notify();
                return;
            }
            "diskPage" => self.disk_page = value.as_str().unwrap_or("overview").into(),
            "refreshDiskDetails" => {
                if let Some(index) = value.as_u64() {
                    self.read_disk_details(index, true, window, cx);
                }
                return;
            }
            star::REMIND => {
                // Turned off while its card shows: the card leaves.
                if value.as_bool() == Some(false) {
                    self.dismiss_star();
                }
            }
            "navPosition" => self.nav_top = value.as_str() != Some("side"),
            "navExpanded" => self.nav_expanded = value.as_bool().unwrap_or(false),
            "historyRange" => {
                self.history_range = value.as_str().unwrap_or("1h").into();
                self.history_hover = None;
                self.history_zoom = None;
                self.history_zoom_base = None;
                self.history_brush = None;
                self.history_selection = None;
                self.load_history(window, cx);
            }
            "historyResetZoom" | "historyZoomIn" | "historyZoomOut" => {
                if !self.history_preference(key, &value, window, cx) {
                    self.prefs.set(key, value);
                }
                return;
            }
            "historyMetric" => self.history_metric = value.as_str().unwrap_or("cpu").into(),
            "watchProcess" => {
                if self.pending.values().any(|pending| {
                    pending.command == "watch_process" && pending.args["action"]["op"] != "status"
                }) {
                    return;
                }
                let generation = self
                    .data
                    .get("watchGeneration")
                    .and_then(Value::as_u64)
                    .unwrap_or(0)
                    + 1;
                self.data
                    .insert("watchGeneration".into(), json!(generation));
                if self.options.fixture.is_some() {
                    self.data.insert("watchLastAction".into(), value.clone());
                }
                self.request(
                    "watch_process",
                    json!({"action":value,"generation":generation}),
                    None,
                    window,
                    cx,
                );
                return;
            }
            "historyPeak" => {
                self.data.remove("historySelection");
                self.history_selection = None;
                if let Some(at) = value.as_i64() {
                    self.history_hover = None;
                    self.history_cursor = Some(at);
                    self.data.insert("historyPeakAt".into(), json!(at));
                    self.load_history(window, cx);
                    cx.notify();
                }
                return;
            }
            "historyLatest" => {
                self.data.remove("historyPeakAt");
                self.history_cursor = None;
                self.history_hover = None;
                self.history_zoom = None;
                self.history_zoom_base = None;
                self.history_brush = None;
                self.history_selection = None;
                self.load_history(window, cx);
            }
            "goToService" => {
                if let Some(name) = value.as_str() {
                    self.act(Action::Page("services".into()), window, cx);
                    // Like showService: a remembered search or filter must not
                    // hide the service being shown.
                    self.preference("clearSearch", Value::Null, window, cx);
                    self.set_filter("services", "all", cx);
                    self.selected.insert("services".into(), name.into());
                }
                return;
            }
            "awake" => {
                self.awake_choice(value.as_str().unwrap_or("off"), window, cx);
                return;
            }
            "awakeDisplay" => {
                self.awake_choice("display", window, cx);
                return;
            }
            "clearSearch" => {
                self.query.clear();
                self.search.update(cx, |s, cx| s.set_value("", window, cx));
                self.rebuild_rows(false, cx);
                return;
            }
            "copyMoment" => {
                if let Some(text) = self.moment_text() {
                    self.act(
                        Action::Copy(text, "history.export.copiedMoment"),
                        window,
                        cx,
                    );
                }
                return;
            }
            "copyHistory" => {
                if let Some(text) = self.history_text() {
                    self.act(Action::Copy(text, "history.export.copied"), window, cx);
                }
                return;
            }
            "historyExport" => {
                self.history_export(window, cx);
                return;
            }
            "copyList" => {
                if let Some(text) = self.list_text() {
                    self.act(Action::Copy(text, "shell.more.listCopied"), window, cx);
                }
                return;
            }
            "revealProcess" => {
                let found = values(&self.snapshot["processes"])
                    .iter()
                    .find(|p| {
                        p["pid"] == value["pid"]
                            && (value["createTime"].is_null()
                                || p["createTime"] == value["createTime"])
                            && (value["historyFrame"].is_null()
                                || history::recorded_target(
                                    &value,
                                    value["historyFrame"].as_i64(),
                                    std::slice::from_ref(*p),
                                )
                                .is_some())
                    })
                    .cloned();
                if let Some(process) = found {
                    self.act(Action::CloseOverlay, window, cx);
                    self.act(Action::Page("processes".into()), window, cx);
                    self.reveal(&process, window, cx);
                } else {
                    self.notify_toast(
                        widgets::ToastKind::Info,
                        tr!("processes.pidExited", pid = value["pid"]),
                    );
                }
                return;
            }
            "ruleToggle" | "ruleDelete" => {
                let mut rules = values(&self.data["settings"]["rules"]).to_vec();
                if key == "ruleDelete" {
                    rules.retain(|r| r["id"] != value);
                } else {
                    for rule in &mut rules {
                        if rule["id"] == value {
                            rule["enabled"] = json!(!boolean(rule, "enabled"));
                        }
                    }
                }
                self.request(
                    "set_rules",
                    json!({"rules":rules}),
                    Some("settings"),
                    window,
                    cx,
                );
                return;
            }
            "updateCheck" | "updateAutoInstall" | "updateChannel" => {
                let mut settings = self.data["settings"].clone();
                settings[key] = value;
                self.request(
                    "set_update_settings",
                    json!({"check":settings["updateCheck"],"autoInstall":settings["updateAutoInstall"],"channel":settings["updateChannel"]}),
                    Some("settings"),
                    window,
                    cx,
                );
                return;
            }
            "updateDismissed" => {
                let dismissed = value.as_str().unwrap_or_default().to_owned();
                self.prefs.set(key, json!(dismissed));
                crate::shell::set_update_dismissed(&self.host, &dismissed);
                cx.notify();
                return;
            }
            "openDetails" => {
                self.reveal_details();
                if let Some(key) = value.as_str()
                    && self.selected.get(&self.page).map(String::as_str) != Some(key)
                {
                    self.act(Action::Select(key.into()), window, cx);
                }
                cx.notify();
                return;
            }
            "deleteNote" => {
                if let Some(id) = value.as_str() {
                    self.set_mark(id, "note", Value::Null, cx);
                }
                return;
            }
            "pin" => {
                let id = value.as_str().unwrap_or_default();
                self.set_mark(
                    id,
                    "pinned",
                    json!(!boolean(&self.marks()[id], "pinned")),
                    cx,
                );
                return;
            }
            _ if key.starts_with("dialog.") => {
                if let Some(modal) = &mut self.modal {
                    if !modal.args.is_object() {
                        modal.args = json!({});
                    }
                    modal.args[&key[7..]] = value;
                }
                cx.notify();
                return;
            }
            "settingsSection" => {
                self.settings_section = value.as_str().unwrap_or("language").into();
                self.settings_target = settings::SECTIONS
                    .iter()
                    .position(|section| *section == self.settings_section);
                if self.page != "settings" {
                    self.act(Action::Page("settings".into()), window, cx);
                }
            }
            _ if key.starts_with("filter.") => {
                self.set_filter(&key[7..], value.as_str().unwrap_or("all"), cx);
                if key == "filter.services.kindFilter" {
                    let drivers = self.services_show_drivers();
                    self.request(
                        "list_services",
                        json!({"drivers": drivers}),
                        Some("services"),
                        window,
                        cx,
                    );
                }
                cx.notify();
                return;
            }
            _ => {}
        }
        self.prefs.set(key, value);
        cx.notify();
    }
    /// Shows a process in the list: clears the search, unfolds its category, group
    /// and ancestors, selects it, opens the details and scrolls to it.
    pub(in crate::frontend) fn reveal(
        &mut self,
        process: &Value,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self
            .visibility_rules("processes")
            .is_some_and(|rules| rules.hides_process(process))
        {
            self.prefs.set(visibility::preference("processes"), false);
        }
        if self.pinned_only() {
            self.prefs.set(pins::PINNED_ONLY, false);
        }
        let mut active_conditions = conditions::Conditions::load(&self.prefs);
        if !active_conditions.active.is_empty() {
            active_conditions.active.clear();
            self.prefs
                .set(conditions::CONDITIONS_PREFERENCE, active_conditions);
        }
        self.query.clear();
        self.search.update(cx, |s, cx| s.set_value("", window, cx));
        if let Some(users) = self.user_groups() {
            let group = users.id_of(process).to_owned();
            self.fold_user(&group, false);
        }
        let app = self.app_row_key(process);
        let processes = values(&self.snapshot["processes"]);
        if self.view == "apps" {
            self.expanded.insert(app);
        } else if self.view == "tree" {
            let mut child = process;
            let mut visited = HashSet::from([model::identity(process)]);
            for _ in 0..processes.len() {
                let Some(parent_pid) = child["ppid"].as_u64().filter(|pid| *pid != 0) else {
                    break;
                };
                let Some(next) = processes.iter().find(|p| {
                    p["pid"].as_u64() == Some(parent_pid)
                        && number(p, "createTime") <= number(child, "createTime")
                }) else {
                    break;
                };
                if !visited.insert(model::identity(next)) {
                    break;
                }
                self.tree_expanded.insert(model::identity(next));
                child = next;
            }
        }
        let section = if boolean(process, "appWindow") {
            "apps"
        } else if boolean(process, "windowsProcess") {
            "windows"
        } else {
            "background"
        };
        self.sections.remove(section);
        self.prefs.set(
            "collapsedSections",
            self.sections.iter().collect::<Vec<_>>(),
        );
        self.rebuild_rows(false, cx);
        self.reveal_details();
        let identity = model::identity(process);
        self.last_select = None;
        self.act(Action::Select(identity.clone()), window, cx);
        if let Some(index) = self.rows.iter().position(|row| row.key == identity)
            && let Some(table) = &self.table
        {
            table.update(cx, |state, cx| state.scroll_to_row(index, cx));
        }
    }
}
