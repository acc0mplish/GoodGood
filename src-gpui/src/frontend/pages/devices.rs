//! The devices page's views: the read states, summary figures, filters, the
//! table with its right-hand details pane, and the footer with the last read
//! time and the refresh button.
use super::super::devices::{
    BUSES, CATEGORIES, DeviceFilter, DeviceGroup, DevicesAction, PortsSummary, STATUS_FILTERS,
    SaveFormat, bus_key, category_icon, category_key, device_log_related, hardware_id_copy,
    link_speed_text, performance_target, port_speed_text, ports_in_display_order, ports_summary,
    problem_code_text, status_look, system_summary,
};
use super::*;
use crate::commands::devices::{DeviceEntry, DropoutListView, MemoryModuleView, ProblemView};
use goodgood_core::devices::judge::Outcome;
use widgets::ButtonExt;
use widgets::Tone;

const PANE_MIN: f32 = 240.;
const PANE_SHARE: f32 = 0.32;

fn status_pill(status: &str, problem_code: Option<u32>, p: &Palette) -> Div {
    let (name, color) = status_look(status, p);
    let text = if status == "problem"
        && let Some(code) = problem_code
    {
        problem_code_text(code)
    } else {
        label(&format!("devicesPage.status.{status}"))
    };
    div()
        .flex()
        .flex_shrink_0()
        .items_center()
        .gap(px(4.))
        .px(px(7.))
        .border_1()
        .border_color(color.opacity(0.35))
        .bg(color.opacity(0.12))
        .rounded_full()
        .whitespace_nowrap()
        .child(icon(name, color).size(px(13.)))
        .child(text)
}

fn with_icon(name: &str, color: Hsla, text: String) -> Div {
    div()
        .flex()
        .items_center()
        .gap(px(6.))
        .min_w_0()
        .child(icon(name, color).size(px(14.)).flex_shrink_0())
        .child(div().min_w_0().truncate().child(text))
}

fn icon_tile(name: &str, color: Hsla, side: f32) -> Div {
    div()
        .size(px(side))
        .flex_shrink_0()
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(side / 4.))
        .bg(color.opacity(0.14))
        .child(icon(name, color).size(px((side * 0.55).round())))
}

fn member_status(member: &DeviceEntry) -> &'static str {
    if let Some(problem) = &member.problem {
        if problem.is_error {
            "problem"
        } else if problem.is_disabled {
            "disabled"
        } else {
            "normal"
        }
    } else {
        match member.device.problem_code {
            Some(0) => "normal",
            _ => "unknown",
        }
    }
}

fn member_name(member: &DeviceEntry) -> String {
    let device = &member.device;
    device
        .display_name
        .clone()
        .filter(|value| !value.trim().is_empty())
        .or_else(|| {
            device
                .description
                .clone()
                .filter(|value| !value.trim().is_empty())
        })
        .unwrap_or_else(|| label("devicesPage.unnamed"))
}

fn problem_card(problem: &ProblemView, p: &Palette) -> Div {
    div()
        .flex()
        .flex_col()
        .gap(px(2.))
        .child(
            div()
                .text_color(p.danger)
                .font_weight(theme::LABEL_WEIGHT)
                .child(problem_code_text(problem.code)),
        )
        .child(label(&problem.meaning_key))
        .child(div().text_color(p.muted).child(label(&problem.check_key)))
}

fn missing_text() -> String {
    label("devicesReport.notReported")
}

fn optional_text(value: Option<&String>) -> String {
    value
        .map(|value| value.trim())
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
        .unwrap_or_else(missing_text)
}

fn memory_size(value: u64) -> String {
    if value == 0 {
        missing_text()
    } else if value >= 1024 && value.is_multiple_of(1024) {
        format!("{} GB", value / 1024)
    } else {
        format!("{value} MB")
    }
}

fn memory_speed(value: u32) -> String {
    if value == 0 {
        missing_text()
    } else {
        format!("{value} MT/s")
    }
}

fn memory_module_card(module: &MemoryModuleView, p: &Palette) -> Div {
    let row = |name_key: &str, value: String| {
        tr!(
            "devicesPage.detail.field",
            name = label(name_key),
            value = value
        )
    };
    let mut card = div()
        .border_1()
        .border_color(p.stroke)
        .rounded(px(6.))
        .p(px(8.))
        .flex()
        .flex_col()
        .gap(px(2.))
        .child(row(
            "devicesReport.memory.slot",
            optional_text(module.slot.as_ref()),
        ))
        .child(row(
            "devicesReport.memory.size",
            memory_size(module.size_mb),
        ))
        .child(row(
            "devicesReport.memory.kind",
            optional_text(module.kind.as_ref()),
        ))
        .child(row(
            "devicesReport.memory.manufacturer",
            optional_text(module.manufacturer.as_ref()),
        ))
        .child(row(
            "devicesReport.memory.partNumber",
            optional_text(module.part_number.as_ref()),
        ))
        .child(row(
            "devicesReport.memory.configuredSpeed",
            memory_speed(module.configured_mts),
        ))
        .child(row(
            "devicesReport.memory.ratedSpeed",
            memory_speed(module.rated_mts),
        ));
    if let Some(note) = &module.speed_note {
        let kind = optional_text(module.kind.as_ref());
        let rated = module.rated_mts.to_string();
        let configured = module.configured_mts.to_string();
        let args: [(&str, &dyn std::fmt::Display); 4] = [
            ("kind", &kind),
            ("speed", &rated),
            ("configured", &configured),
            ("rated", &rated),
        ];
        let meaning = goodgood_core::i18n::format(&note.meaning_key, &args);
        card = card
            .child(div().mt(px(4.)).text_color(p.caution).child(meaning))
            .child(div().text_color(p.muted).child(label(&note.check_key)));
    }
    card
}

fn filter_name(prefix: &str, choice: &str) -> String {
    if choice == "all" {
        label("devicesPage.filter.all")
    } else if choice == "slow" {
        label("devicesPage.filter.slow")
    } else {
        label(&format!("{prefix}.{choice}"))
    }
}

impl Desktop {
    pub(in crate::frontend) fn devices_pane_width(&self, window: &Window) -> f32 {
        let side = if self.nav_top {
            0.
        } else {
            self.side_nav_width()
        };
        let content = f32::from(window.viewport_size().width) - side;
        (content * PANE_SHARE).clamp(PANE_MIN, f32::from(theme::dimension("detailsWidth")))
    }

    fn devices_card(&self) -> Div {
        div()
            .border_1()
            .border_color(self.palette.stroke)
            .rounded(px(8.))
            .bg(self.palette.layer)
    }

    pub(in crate::frontend) fn devices_view(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if !self.devices.loaded {
            return self.devices_read_state(cx);
        }
        if self.devices.view == "driverStore" {
            return self.driver_store_page(window, cx);
        }
        let banner = self.devices_banner(cx);
        let card = self
            .devices_card()
            .flex_1()
            .min_h_0()
            .mx(px(12.))
            .flex()
            .flex_col()
            .overflow_hidden()
            .child(self.devices_head(window, cx))
            .child(self.devices_main(window, cx));
        let page = div()
            .size_full()
            .min_h_0()
            .flex()
            .flex_col()
            .gap(px(8.))
            .children(banner)
            .child(
                div()
                    .flex_shrink_0()
                    .mx(px(12.))
                    .child(self.devices_figures(window, cx)),
            )
            .children(self.devices_links_notice())
            .child(card)
            .child(self.devices_footer(window, cx));
        page.into_any_element()
    }

    fn devices_view_segments(&self, cx: &mut Context<Self>) -> AnyElement {
        self.segments(
            "devices-view",
            vec![
                (
                    label("devicesPage.view.category"),
                    Some("ListIcon"),
                    Action::Devices(DevicesAction::SetView("category".into())),
                    self.devices.view == "category",
                ),
                (
                    label("devicesPage.view.tree"),
                    Some("TreeIcon"),
                    Action::Devices(DevicesAction::SetView("tree".into())),
                    self.devices.view == "tree",
                ),
                (
                    label("devicesPage.view.driverStore"),
                    Some("StorageIcon"),
                    Action::Devices(DevicesAction::SetView("driverStore".into())),
                    self.devices.view == "driverStore",
                ),
            ],
            cx,
        )
    }

    /// The read-only DriverStore secondary view: published third-party packages,
    /// their use by present devices and the space older or duplicate unused ones take.
    fn driver_store_page(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let p = self.palette;
        let banner = self.devices_banner(cx);
        let pending = self
            .pending
            .values()
            .any(|pending| pending.command == "list_driver_store");
        let refresh_text = label("devicesPage.refresh");
        let head = div()
            .flex_shrink_0()
            .px(px(12.))
            .py(px(8.))
            .flex()
            .items_center()
            .gap(px(8.))
            .border_b_1()
            .border_color(p.stroke)
            .child(
                div()
                    .font_weight(theme::LABEL_WEIGHT)
                    .child(label("devicesPage.driverStore.title")),
            )
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .text_size(theme::font(12.))
                    .text_color(p.muted)
                    .child(label("devicesPage.driverStore.readOnly")),
            )
            .child(div().flex_1())
            .child(self.devices_view_segments(cx))
            .child(
                self.btn(
                    "devices-driver-store-refresh",
                    refresh_text.clone(),
                    Some("RefreshIcon"),
                    Tone::Plain,
                )
                .inert_dimmed(pending)
                .accessibility_label(refresh_text)
                .on_click(cx.listener(|this, _, window, cx| {
                    this.act(Action::Devices(DevicesAction::Refresh), window, cx)
                })),
            );
        let card = self
            .devices_card()
            .flex_1()
            .min_h_0()
            .mx(px(12.))
            .flex()
            .flex_col()
            .overflow_hidden()
            .child(head)
            .child(self.driver_store_content(pending));
        div()
            .size_full()
            .min_h_0()
            .flex()
            .flex_col()
            .gap(px(8.))
            .children(banner)
            .child(card)
            .into_any_element()
    }

    fn driver_store_content(&self, pending: bool) -> AnyElement {
        let p = self.palette;
        let Some(view) = self.data.get("driverStore") else {
            return if pending {
                div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .gap(px(10.))
                    .flex_1()
                    .child(self.spinner(20., p.accent))
                    .child(label("devicesPage.driverStore.loading"))
                    .into_any_element()
            } else {
                div()
                    .flex()
                    .items_center()
                    .justify_center()
                    .gap(px(10.))
                    .flex_1()
                    .text_color(p.muted)
                    .child(label("devicesPage.driverStore.unavailable"))
                    .into_any_element()
            };
        };
        if !boolean(view, "available") {
            return div()
                .flex()
                .items_center()
                .justify_center()
                .gap(px(10.))
                .flex_1()
                .text_color(p.muted)
                .child(label("devicesPage.driverStore.unavailable"))
                .into_any_element();
        }
        let packages = values(&view["packages"]);
        if packages.is_empty() {
            return div()
                .flex()
                .items_center()
                .justify_center()
                .gap(px(10.))
                .flex_1()
                .text_color(p.muted)
                .child(label("devicesPage.driverStore.empty"))
                .into_any_element();
        }
        let size_text = |value: &Value| {
            value
                .as_f64()
                .map(|bytes| theme::bytes(bytes, false))
                .unwrap_or_else(|| label("format.missing"))
        };
        let summary = div()
            .flex_shrink_0()
            .px(px(12.))
            .py(px(10.))
            .flex()
            .flex_wrap()
            .gap(px(12.))
            .child(
                div()
                    .px(px(12.))
                    .py(px(8.))
                    .rounded(px(8.))
                    .border_1()
                    .border_color(p.stroke)
                    .bg(p.layer)
                    .text_size(theme::font(12.))
                    .child(tr!(
                        "devicesPage.driverStore.total",
                        count = view["packages"].as_array().map_or(0, Vec::len),
                        size = size_text(&view["totalBytes"])
                    )),
            )
            .child(
                div()
                    .px(px(12.))
                    .py(px(8.))
                    .rounded(px(8.))
                    .border_1()
                    .border_color(p.caution.opacity(0.35))
                    .bg(p.caution.opacity(0.08))
                    .text_size(theme::font(12.))
                    .text_color(p.caution)
                    .child(tr!(
                        "devicesPage.driverStore.olderUnused",
                        count = view["olderUnusedCount"].as_u64().unwrap_or(0),
                        size = size_text(&view["olderUnusedBytes"])
                    )),
            )
            .child(
                div()
                    .px(px(12.))
                    .py(px(8.))
                    .rounded(px(8.))
                    .border_1()
                    .border_color(p.caution.opacity(0.35))
                    .bg(p.caution.opacity(0.08))
                    .text_size(theme::font(12.))
                    .text_color(p.caution)
                    .child(tr!(
                        "devicesPage.driverStore.duplicateUnused",
                        count = view["duplicateUnusedCount"].as_u64().unwrap_or(0),
                        size = size_text(&view["duplicateUnusedBytes"])
                    )),
            );
        let badge = |text: String, color: Hsla| {
            div()
                .px(px(6.))
                .py(px(1.))
                .rounded(px(4.))
                .border_1()
                .border_color(color.opacity(0.35))
                .bg(color.opacity(0.12))
                .text_color(color)
                .text_size(theme::font(11.))
                .whitespace_nowrap()
                .child(text)
        };
        let field = |name_key: &str, value: Option<String>| {
            tr!(
                "devicesPage.detail.field",
                name = label(name_key),
                value = value.unwrap_or_else(|| label("format.missing"))
            )
        };
        let scroll = scrollbar::fresh_handle("devices-driver-store", 3);
        let mut list = div()
            .id("devices-driver-store")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .track_scroll(&scroll)
            .px(px(12.))
            .pb(px(12.))
            .flex()
            .flex_col()
            .gap(px(6.));
        for package in packages {
            let in_use = boolean(package, "inUse");
            let older = boolean(package, "olderUnused");
            let duplicate = boolean(package, "duplicateUnused");
            let inf = text(package, "inf");
            let metadata = div()
                .flex()
                .flex_wrap()
                .gap_x(px(12.))
                .gap_y(px(2.))
                .text_size(theme::font(12.))
                .text_color(p.muted)
                .child(field(
                    "devicesPage.driverStore.provider",
                    Some(text(package, "provider"))
                        .filter(|v| !v.is_empty())
                        .map(String::from),
                ))
                .child(field(
                    "devicesPage.driverStore.class",
                    Some(text(package, "class"))
                        .filter(|v| !v.is_empty())
                        .map(String::from),
                ))
                .child(field(
                    "devicesPage.driverStore.version",
                    Some(text(package, "version"))
                        .filter(|v| !v.is_empty())
                        .map(String::from),
                ))
                .child(field(
                    "devicesPage.driverStore.date",
                    Some(text(package, "date"))
                        .filter(|v| !v.is_empty())
                        .map(String::from),
                ));
            list = list.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .px(px(10.))
                    .py(px(8.))
                    .rounded(px(6.))
                    .border_1()
                    .border_color(if older || duplicate {
                        p.caution.opacity(0.35)
                    } else {
                        p.stroke
                    })
                    .bg(p.layer)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .flex_wrap()
                            .gap(px(6.))
                            .child(div().font_weight(theme::LABEL_WEIGHT).child(inf.to_owned()))
                            .when(in_use, |d| {
                                d.child(badge(label("devicesPage.driverStore.inUse"), p.good))
                            })
                            .when(!in_use, |d| {
                                d.child(badge(label("devicesPage.driverStore.unused"), p.muted))
                            })
                            .when(older, |d| {
                                d.child(badge(label("devicesPage.driverStore.olderTag"), p.caution))
                            })
                            .when(duplicate, |d| {
                                d.child(badge(
                                    label("devicesPage.driverStore.duplicateTag"),
                                    p.caution,
                                ))
                            })
                            .child(div().flex_1())
                            .child(
                                div()
                                    .text_size(theme::font(12.))
                                    .child(size_text(&package["sizeBytes"])),
                            ),
                    )
                    .child(metadata),
            );
        }
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .child(summary)
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .child(list)
                    .child(scrollbar::scrollbar(
                        "devices-driver-store-scrollbar",
                        &scroll,
                        p.dark,
                    )),
            )
            .into_any_element()
    }

    /// The first read, a read failure and a read that did not finish within
    /// the timeout, each with its own state.
    fn devices_read_state(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let p = self.palette;
        let mut column = div()
            .flex()
            .flex_col()
            .items_center()
            .gap(px(12.))
            .max_w(px(520.))
            .text_center();
        if self.devices.failed && !self.devices.unresponsive {
            column = column
                .child(icon_tile("WarningIcon", p.danger, 64.))
                .child(
                    div()
                        .text_color(p.danger)
                        .child(label("devicesPage.failed")),
                )
                .child(
                    self.btn(
                        "devices-retry-state",
                        label("devicesPage.refresh"),
                        Some("RefreshIcon"),
                        Tone::Plain,
                    )
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.act(Action::Devices(DevicesAction::Refresh), window, cx)
                    })),
                );
        } else if self.devices.unresponsive {
            let pending = self
                .pending
                .values()
                .any(|pending| pending.command == "list_devices");
            column = column
                .child(icon_tile("TimerIcon", p.caution, 64.))
                .child(self.spinner(20., p.caution))
                .child(label("devicesPage.unresponsive"))
                .child(
                    self.btn(
                        "devices-retry-unresponsive",
                        label("devicesPage.refresh"),
                        Some("RefreshIcon"),
                        Tone::Plain,
                    )
                    .inert_dimmed(pending)
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.act(Action::Devices(DevicesAction::Refresh), window, cx)
                    })),
                );
        } else {
            column = column
                .child(self.spinner(20., p.accent))
                .child(label("devicesPage.loading"));
        }
        div()
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .px(px(24.))
            .child(column)
            .into_any_element()
    }

    /// The notice above the table when link speeds were only partly read or
    /// not read at all; the two states have distinct wording and tone.
    fn devices_links_notice(&self) -> Option<AnyElement> {
        let key = self.devices.links_notice_key()?;
        let p = self.palette;
        let unavailable = key == "devicesPage.linksUnavailable";
        let (glyph, color) = if unavailable {
            ("WarningIcon", p.danger)
        } else {
            ("InfoIcon", p.caution)
        };
        Some(
            div()
                .flex_shrink_0()
                .mx(px(12.))
                .px(px(12.))
                .py(px(7.))
                .flex()
                .items_center()
                .gap(px(8.))
                .border_1()
                .border_color(color.opacity(0.5))
                .rounded(px(6.))
                .bg(color.opacity(0.08))
                .child(icon(glyph, color).size(px(16.)))
                .child(div().flex_1().min_w_0().child(label(key)))
                .into_any_element(),
        )
    }

    fn devices_banner(&mut self, _cx: &mut Context<Self>) -> Option<AnyElement> {
        let p = self.palette;
        let (name, color, message) = if self.devices.unresponsive {
            ("TimerIcon", p.caution, label("devicesPage.unresponsive"))
        } else if self.devices.failed {
            ("WarningIcon", p.danger, label("devicesPage.failed"))
        } else {
            return None;
        };
        let pending = self
            .pending
            .values()
            .any(|pending| pending.command == "list_devices");
        Some(
            div()
                .flex_shrink_0()
                .mx(px(12.))
                .px(px(12.))
                .py(px(7.))
                .flex()
                .items_center()
                .gap(px(8.))
                .border_1()
                .border_color(color.opacity(0.5))
                .rounded(px(6.))
                .bg(color.opacity(0.08))
                .child(icon(name, color).size(px(16.)))
                .child(div().flex_1().min_w_0().child(message))
                .when(pending, |d| d.child(self.spinner(12., color)))
                .into_any_element(),
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn devices_figure(
        &mut self,
        id: &'static str,
        glyph: &str,
        color: Hsla,
        title: String,
        figure: String,
        note: String,
        action: Option<DevicesAction>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let p = self.palette;
        let body = div()
            .w_full()
            .min_w(px(0.))
            .px(px(16.))
            .py(px(12.))
            .flex()
            .flex_col()
            .gap(px(2.))
            .line_height(theme::line_height())
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(8.))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .line_height(theme::line_height())
                            .text_color(p.muted)
                            .child(title.clone()),
                    )
                    .child(icon_tile(glyph, color, 28.)),
            )
            .child(
                div()
                    .text_size(theme::font(30.))
                    .font_weight(theme::LABEL_WEIGHT)
                    .line_height(theme::line_height())
                    .whitespace_normal()
                    .child(figure),
            )
            .child(
                div()
                    .text_size(theme::font(12.))
                    .line_height(theme::line_height())
                    .text_color(p.muted)
                    .whitespace_normal()
                    .child(note),
            );
        match action {
            Some(action) => Button::new(id)
                .relative()
                .w_full()
                .min_w(px(0.))
                .flex()
                .flex_col()
                .items_stretch()
                .justify_start()
                .line_height(theme::line_height())
                .rounded(px(8.))
                .border_1()
                .border_color(p.stroke)
                .bg(p.layer)
                .hover(move |s| s.bg(p.hover))
                .accessibility_label(title.clone())
                .child(body)
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.act(Action::Devices(action.clone()), window, cx)
                }))
                .into_any_element(),
            None => self
                .devices_card()
                .w_full()
                .min_w(px(0.))
                .line_height(theme::line_height())
                .child(body)
                .into_any_element(),
        }
    }

    fn devices_figures(&mut self, window: &Window, cx: &mut Context<Self>) -> Div {
        let p = self.palette;
        let count = |value: usize| theme::count(value as f64);
        let side = if self.nav_top {
            0.
        } else {
            self.side_nav_width()
        };
        let content = f32::from(window.viewport_size().width) - side - 24.;
        // Narrow windows put the four figures on two rows of two instead of
        // squeezing or cutting their labels.
        let columns = if content >= 840. { 4 } else { 2 };
        let (ports_figure, ports_note) =
            match ports_summary(&self.devices.ports, self.devices.links) {
                PortsSummary::Unread => (
                    label("devicesPage.ports.unread"),
                    label("devicesPage.ports.unreadNote"),
                ),
                PortsSummary::Known { empty, unconfirmed } => (
                    count(empty),
                    if unconfirmed > 0 {
                        tr!("devicesPage.figure.portsUnconfirmed", count = unconfirmed)
                    } else {
                        label("devicesPage.figure.portsNote")
                    },
                ),
            };
        div()
            .grid()
            .grid_cols(columns)
            .gap(px(12.))
            .child(self.devices_figure(
                "devices-figure-all",
                "KernelIcon",
                p.accent,
                label("devicesPage.figure.devices"),
                count(self.devices.device_count()),
                tr!(
                    "devicesPage.figure.devnodeNote",
                    count = self.devices.devnode_count()
                ),
                None,
                cx,
            ))
            .child(self.devices_figure(
                "devices-figure-problem",
                "WarningIcon",
                p.danger,
                label("devicesPage.figure.problems"),
                count(self.devices.problem_count()),
                label("devicesPage.figure.problemNote"),
                Some(DevicesAction::OnlyStatus("problem")),
                cx,
            ))
            .child(self.devices_figure(
                "devices-figure-slow",
                "TimerIcon",
                p.caution,
                label("devicesPage.figure.slow"),
                count(self.devices.slow_count()),
                label("devicesPage.figure.slowNote"),
                Some(DevicesAction::OnlyStatus("slow")),
                cx,
            ))
            .child(self.devices_figure(
                "devices-figure-ports",
                "UsbIcon",
                p.good,
                label("devicesPage.figure.ports"),
                ports_figure,
                ports_note,
                Some(DevicesAction::ShowPorts(true)),
                cx,
            ))
    }

    fn devices_head(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let p = self.palette;
        let filters = [
            (
                "devices-filter-kind",
                DeviceFilter::Kind,
                self.devices.kind.as_str(),
                &CATEGORIES[..],
                "devicesPage.filter.kind",
                "devicesPage.category",
                "devicesPage.category.all",
            ),
            (
                "devices-filter-bus",
                DeviceFilter::Bus,
                self.devices.bus.as_str(),
                &BUSES[..],
                "devicesPage.filter.connection",
                "devicesPage.connection",
                "devicesPage.connection.all",
            ),
            (
                "devices-filter-status",
                DeviceFilter::Status,
                self.devices.status.as_str(),
                &STATUS_FILTERS[..],
                "devicesPage.filter.status",
                "devicesPage.status",
                "devicesPage.status.all",
            ),
        ];
        let mut row = div()
            .flex_shrink_0()
            .px(px(12.))
            .py(px(8.))
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(8.))
            .border_b_1()
            .border_color(p.stroke)
            .child(div().font_weight(theme::LABEL_WEIGHT).child(tr!(
                "devicesPage.itemCount",
                shown = self.rows.len(),
                total = self.devices.total_items()
            )))
            .child(div().flex_1());
        row = row.child(self.devices_view_segments(cx));
        for (id, kind, chosen, choices, title_key, prefix, all_prefix) in filters {
            let items = choices
                .iter()
                .map(|choice| {
                    let name = if *choice == "all" {
                        label(all_prefix)
                    } else {
                        filter_name(prefix, choice)
                    };
                    MenuItem::new(name, Action::Devices(DevicesAction::Filter(kind, choice)))
                        .checked(*choice == chosen)
                })
                .collect();
            let current = if chosen == "all" {
                label(all_prefix)
            } else if chosen == "slow" {
                label("devicesPage.filter.slow")
            } else {
                label(&format!("{prefix}.{chosen}"))
            };
            let text = tr!(
                "devicesPage.filter.button",
                name = label(title_key),
                value = current
            );
            row = row.child(self.drop_down(id, text, items, cx));
        }
        let hidden = self.devices.hidden_software();
        let toggle_name = if !self.devices.show_software && hidden > 0 {
            tr!("devicesPage.showSoftwareCount", count = hidden)
        } else {
            label("devicesPage.showSoftware")
        };
        let toggle = self.toggle(
            "devices-show-software",
            toggle_name.clone(),
            self.devices.show_software,
            false,
            |this, on, window, cx| {
                this.act(
                    Action::Devices(DevicesAction::ToggleSoftware(on)),
                    window,
                    cx,
                );
            },
            window,
            cx,
        );
        row.child(
            div()
                .flex()
                .items_center()
                .gap(px(6.))
                .child(div().text_color(p.muted).child(toggle_name))
                .child(toggle),
        )
    }

    fn devices_main(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let p = self.palette;
        let table = self.table_view(window, cx);
        let width = self.devices_pane_width(window);
        let details = self.devices_details(cx);
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .child(div().flex_1().min_h_0().child(table)),
            )
            .child(
                div()
                    .w(px(width))
                    .flex_shrink_0()
                    .h_full()
                    .min_h_0()
                    .border_l_1()
                    .border_color(p.stroke)
                    .child(details),
            )
    }

    fn devices_details(&self, cx: &mut Context<Self>) -> AnyElement {
        let selected = self
            .selected
            .get("devices")
            .filter(|key| self.rows.iter().any(|row| &row.key == *key));
        if let Some(group) = selected.and_then(|key| self.devices.group_for_key(key)) {
            return self.device_details(group, cx);
        }
        if self.devices.ports_open {
            return self.ports_details(cx);
        }
        self.computer_details(cx)
    }

    /// The USB connector list shown in place of the details pane when the
    /// empty ports figure is chosen.
    fn ports_details(&self, cx: &mut Context<Self>) -> AnyElement {
        let p = self.palette;
        let field = |name_key: &str, value: String| {
            tr!(
                "devicesPage.detail.field",
                name = label(name_key),
                value = value
            )
        };
        let close = self
            .btn_small(
                "devices-ports-close",
                String::new(),
                Some("CloseIcon"),
                Tone::Plain,
            )
            .accessibility_label(label("devicesPage.detail.close"))
            .on_click(cx.listener(|this, _, window, cx| {
                this.act(Action::Devices(DevicesAction::ShowPorts(false)), window, cx)
            }));
        let mut column = div().p(px(16.)).flex().flex_col().gap(px(14.)).child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(8.))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .min_w_0()
                        .text_size(theme::font(16.))
                        .font_weight(theme::LABEL_WEIGHT)
                        .child(icon("UsbIcon", p.muted).size(px(18.)))
                        .child(div().min_w_0().child(label("devicesPage.ports.title"))),
                )
                .child(close),
        );
        match ports_summary(&self.devices.ports, self.devices.links) {
            PortsSummary::Unread => {
                column = column.child(label("devicesPage.ports.description")).child(
                    div()
                        .text_color(p.muted)
                        .child(label("devicesPage.ports.unread")),
                );
            }
            PortsSummary::Known { empty, unconfirmed } => {
                column = column
                    .child(
                        div()
                            .text_size(theme::font(12.))
                            .text_color(p.muted)
                            .child(label("devicesPage.ports.description")),
                    )
                    .child(field(
                        "devicesPage.ports.emptyCount",
                        theme::count(empty as f64),
                    ));
                if unconfirmed > 0 {
                    column = column.child(
                        div()
                            .text_size(theme::font(12.))
                            .text_color(p.caution)
                            .child(tr!("devicesPage.ports.unconfirmed", count = unconfirmed)),
                    );
                }
                let mut list = div().flex().flex_col().gap(px(8.));
                for (position, connector) in ports_in_display_order(&self.devices.ports.connectors)
                    .into_iter()
                    .enumerate()
                {
                    let state_key = if connector.in_use {
                        "devicesPage.ports.inUse"
                    } else if connector.user_connectable {
                        "devicesPage.ports.emptyState"
                    } else {
                        "devicesPage.ports.internal"
                    };
                    let mut card = div()
                        .border_1()
                        .border_color(p.stroke)
                        .rounded(px(6.))
                        .p(px(10.))
                        .flex()
                        .flex_col()
                        .gap(px(2.))
                        .child(div().font_weight(theme::LABEL_WEIGHT).child(tr!(
                            "devicesPage.ports.location",
                            hub = connector.hub + 1,
                            port = connector.port
                        )))
                        .child(field(
                            "devicesPage.ports.supported",
                            port_speed_text(connector.maximum),
                        ));
                    if connector.type_c {
                        card = card.child(field(
                            "devicesPage.ports.typeC",
                            label("devicesPage.ports.yes"),
                        ));
                    }
                    card = card.child(field("devicesPage.ports.state", label(state_key)));
                    if !connector.confirmed {
                        card = card.child(
                            div()
                                .text_size(theme::font(12.))
                                .text_color(p.caution)
                                .child(label("devicesPage.ports.unconfirmedTag")),
                        );
                    }
                    let device_line =
                        match connector.device {
                            Some(index) => {
                                let name = self
                                    .devices
                                    .entries
                                    .get(index)
                                    .map(member_name)
                                    .unwrap_or_else(|| label("devicesPage.ports.unknownDevice"));
                                let button = Button::new(SharedString::from(format!(
                                    "devices-port-device-{position}-{index}"
                                )))
                                .flex()
                                .items_center()
                                .justify_start()
                                .gap(px(4.))
                                .min_w_0()
                                .rounded(px(4.))
                                .px(px(4.))
                                .py(px(2.))
                                .hover(move |s| s.bg(p.hover))
                                .child(icon("GoToIcon", p.accent).size(px(13.)).flex_shrink_0())
                                .child(div().min_w_0().truncate().text_color(p.accent).child(name))
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.act(
                                        Action::Devices(DevicesAction::SelectEntry(index)),
                                        window,
                                        cx,
                                    )
                                }));
                                Some(
                                    div()
                                        .flex()
                                        .flex_col()
                                        .items_start()
                                        .gap(px(2.))
                                        .child(
                                            div()
                                                .text_size(theme::font(12.))
                                                .text_color(p.muted)
                                                .child(label("devicesPage.ports.device")),
                                        )
                                        .child(button)
                                        .into_any_element(),
                                )
                            }
                            None if connector.in_use => Some(
                                field(
                                    "devicesPage.ports.device",
                                    label("devicesPage.ports.unknownDevice"),
                                )
                                .into_any_element(),
                            ),
                            None => None,
                        };
                    if let Some(line) = device_line {
                        card = card.child(line);
                    }
                    list = list.child(card);
                }
                column = column.child(list);
            }
        }
        let scroll = scrollbar::fresh_handle("devices-details", 3);
        div()
            .id("devices-details")
            .size_full()
            .overflow_y_scroll()
            .track_scroll(&scroll)
            .child(column)
            .child(scrollbar::scrollbar(
                "devices-details-scrollbar",
                &scroll,
                p.dark,
            ))
            .into_any_element()
    }

    fn device_details(&self, group: &DeviceGroup, cx: &mut Context<Self>) -> AnyElement {
        let p = self.palette;
        let category = label(&format!(
            "devicesPage.category.{}",
            category_key(group.category)
        ));
        let section = |name: &str, title: &str, body: AnyElement| {
            div()
                .flex()
                .flex_col()
                .gap(px(3.))
                .child(
                    with_icon(name, p.muted, label(title))
                        .text_size(theme::font(12.))
                        .text_color(p.muted),
                )
                .child(body)
        };
        let paragraph = |value: String| div().child(value).into_any_element();
        let close = self
            .btn_small(
                "devices-detail-close",
                String::new(),
                Some("CloseIcon"),
                Tone::Plain,
            )
            .accessibility_label(label("devicesPage.detail.close"))
            .on_click(cx.listener(|this, _, window, cx| {
                this.act(Action::Select(String::new()), window, cx)
            }));
        let mut column = div().p(px(16.)).flex().flex_col().gap(px(14.)).child(
            div()
                .flex()
                .flex_col()
                .gap(px(4.))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(8.))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(6.))
                                .min_w_0()
                                .text_size(theme::font(12.))
                                .text_color(p.muted)
                                .child(
                                    icon(category_icon(category_key(group.category)), p.muted)
                                        .size(px(14.))
                                        .flex_shrink_0(),
                                )
                                .child(div().min_w_0().truncate().child(category)),
                        )
                        .child(close),
                )
                .child(
                    div()
                        .text_size(theme::font(16.))
                        .font_weight(theme::LABEL_WEIGHT)
                        .child(group.name.clone()),
                )
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap(px(7.))
                        .child(status_pill(
                            group.status.key(),
                            group.problems.first().map(|problem| problem.code),
                            &p,
                        ))
                        .when(group.slow && group.status.key() != "slow", |d| {
                            d.child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(4.))
                                    .text_color(p.caution)
                                    .child(icon("TimerIcon", p.caution).size(px(13.)))
                                    .child(label("devicesPage.detail.slowTitle")),
                            )
                        }),
                ),
        );
        if !group.problems.is_empty() {
            let mut list = div().flex().flex_col().gap(px(6.));
            for problem in &group.problems {
                list = list.child(problem_card(problem, &p));
            }
            column = column.child(section(
                "WarningIcon",
                "devicesPage.detail.problem",
                list.into_any_element(),
            ));
        } else if let Some(problem) = &group.disabled_problem {
            column = column.child(section(
                "InfoIcon",
                "devicesPage.status.disabled",
                problem_card(problem, &p).into_any_element(),
            ));
        } else if group.disabled {
            column = column.child(section(
                "InfoIcon",
                "devicesPage.detail.problem",
                paragraph(label("devicesPage.detail.disabled")),
            ));
        }
        if let Some(judgment) = &group.judgment {
            let (outcome_key, outcome_color) = match judgment.outcome {
                Outcome::Problem => ("devicesPage.detail.judge.problem", p.danger),
                Outcome::Note => ("devicesPage.detail.judge.note", p.caution),
                Outcome::NotJudged => ("devicesPage.detail.judge.notJudged", p.muted),
            };
            let body = div()
                .flex()
                .flex_col()
                .gap(px(2.))
                .child(
                    div()
                        .text_color(outcome_color)
                        .font_weight(theme::LABEL_WEIGHT)
                        .child(label(outcome_key)),
                )
                .child(label(&judgment.meaning_key))
                .child(div().text_color(p.muted).child(label(&judgment.check_key)));
            column = column.child(section(
                "TimerIcon",
                "devicesPage.detail.judgment",
                body.into_any_element(),
            ));
        }
        let link = group.link;
        let pcie_link = link.is_some_and(|link| {
            matches!(
                link.current,
                Some(goodgood_core::devices::LinkSpeed::Pcie { .. })
            ) || matches!(
                link.maximum,
                Some(goodgood_core::devices::LinkSpeed::Pcie { .. })
            )
        });
        let connection = div()
            .flex()
            .flex_col()
            .gap(px(2.))
            .child(tr!(
                "devicesPage.detail.bus",
                value = label(&format!("devicesPage.connection.{}", bus_key(group.bus)))
            ))
            .child(tr!(
                "devicesPage.detail.current",
                value = link_speed_text(link.and_then(|link| link.current))
            ))
            .child(tr!(
                "devicesPage.detail.maximum",
                value = link_speed_text(link.and_then(|link| link.maximum))
            ))
            .when(pcie_link && self.devices.read_at.is_some(), |d| {
                let time = self.devices.read_at.unwrap_or_default();
                d.child(
                    div()
                        .text_size(theme::font(12.))
                        .text_color(p.muted)
                        .child(tr!(
                            "devicesPage.detail.pcieReadAt",
                            time = date_time(time as f64)
                        )),
                )
            })
            .when(group.software, |d| {
                d.child(label("devicesPage.detail.software"))
            });
        column = column.child(section(
            "NetworkIcon",
            "devicesPage.detail.connection",
            connection.into_any_element(),
        ));
        if group.members.len() > 1 {
            let mut members = div().flex().flex_col().gap(px(4.));
            for member in &group.members {
                let status = member_status(member);
                let (name, color) = status_look(status, &p);
                let status_text = if status == "problem"
                    && let Some(problem) = &member.problem
                {
                    problem_code_text(problem.code)
                } else {
                    label(&format!("devicesPage.status.{status}"))
                };
                members = members.child(
                    div()
                        .flex()
                        .items_start()
                        .gap(px(6.))
                        .child(icon(name, color).size(px(14.)).flex_shrink_0())
                        .child(
                            div()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .child(member_name(member))
                                .child(
                                    div()
                                        .text_size(theme::font(12.))
                                        .text_color(p.muted)
                                        .child(status_text),
                                ),
                        ),
                );
            }
            column = column.child(section(
                "ListIcon",
                "devicesPage.detail.grouped",
                members.into_any_element(),
            ));
        }
        let driver = group
            .members
            .get(group.representative)
            .and_then(|member| member.device.driver.as_ref())
            .or_else(|| {
                group
                    .members
                    .iter()
                    .find_map(|member| member.device.driver.as_ref())
            });
        let missing = label("format.missing");
        let driver_body = if let Some(driver) = driver {
            let mut body = div().flex().flex_col().gap(px(2.));
            for (title, value) in [
                ("devicesPage.detail.driverName", driver.service.clone()),
                ("devicesPage.detail.driverVersion", driver.version.clone()),
                ("devicesPage.detail.driverDate", driver.date.clone()),
                ("devicesPage.detail.driverProvider", driver.provider.clone()),
                ("devicesPage.detail.driverInf", driver.inf.clone()),
            ] {
                body = body.child(tr!(
                    "devicesPage.detail.field",
                    name = label(title),
                    value = value.unwrap_or_else(|| missing.clone())
                ));
            }
            body.into_any_element()
        } else {
            paragraph(label("devicesPage.detail.noDriver"))
        };
        column = column.child(section(
            "ComponentsIcon",
            "devicesPage.detail.driver",
            driver_body,
        ));
        let hardware_id = hardware_id_copy(group);
        let hardware_body = div().flex().flex_col().gap(px(6.)).child(
            div().font_family(theme::mono_font(cx)).child(
                hardware_id
                    .clone()
                    .unwrap_or_else(|| label("devicesPage.detail.noHardwareId")),
            ),
        );
        column = column.child(section(
            "ChipIcon",
            "devicesPage.detail.hardwareId",
            hardware_body.into_any_element(),
        ));
        let mut actions = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(8.))
            .child(
                self.btn(
                    "devices-copy-hardware-id",
                    label("devicesPage.detail.copyHardwareId"),
                    Some("CopyIcon"),
                    Tone::Plain,
                )
                .inert_dimmed(hardware_id.is_none())
                .on_click(cx.listener(move |this, _, window, cx| {
                    if let Some(text) = hardware_id.clone() {
                        this.act(
                            Action::Copy(text, "devicesPage.copyWhat.hardwareId"),
                            window,
                            cx,
                        );
                    }
                })),
            )
            .child(
                self.btn(
                    "devices-open-manager",
                    label("devicesPage.detail.openDeviceManager"),
                    Some("ExternalLinkIcon"),
                    Tone::Plain,
                )
                .on_click(cx.listener(|this, _, window, cx| {
                    this.act(
                        Action::Invoke("open_device_manager".into(), json!({})),
                        window,
                        cx,
                    );
                })),
            );
        if let Some(target) = performance_target(group, &self.snapshot["hardware"]) {
            actions = actions.child(
                self.btn(
                    "devices-view-performance",
                    label("devicesPage.detail.viewInPerformance"),
                    Some("GaugeIcon"),
                    Tone::Plain,
                )
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.act(Action::Device(target.clone()), window, cx);
                })),
            );
        }
        if group.problem && self.logs_enabled() {
            actions = actions.child(
                self.btn(
                    "devices-view-logs",
                    label("devicesPage.detail.viewInLogs"),
                    Some("NotesIcon"),
                    Tone::Plain,
                )
                .on_click(cx.listener(|this, _, window, cx| {
                    this.act(
                        Action::Logs(super::super::logs::LogsAction::Related(
                            label("devicesPage.log.relatedName"),
                            device_log_related(),
                        )),
                        window,
                        cx,
                    );
                })),
            );
        }
        column = column.child(actions);
        let scroll = scrollbar::fresh_handle("devices-details", group.group as u64);
        div()
            .id("devices-details")
            .size_full()
            .overflow_y_scroll()
            .track_scroll(&scroll)
            .child(column)
            .child(scrollbar::scrollbar(
                "devices-details-scrollbar",
                &scroll,
                p.dark,
            ))
            .into_any_element()
    }

    /// The "This computer" summary shown in the details pane when no device is
    /// selected: motherboard, BIOS, processor, memory modules and dropouts.
    fn computer_details(&self, cx: &mut Context<Self>) -> AnyElement {
        let p = self.palette;
        let system = &self.devices.system;
        let section = |name: &str, title: String, body: AnyElement| {
            div()
                .flex()
                .flex_col()
                .gap(px(3.))
                .child(
                    with_icon(name, p.muted, title)
                        .text_size(theme::font(12.))
                        .text_color(p.muted),
                )
                .child(body)
        };
        let mut column = div().p(px(16.)).flex().flex_col().gap(px(14.)).child(
            div()
                .flex()
                .items_center()
                .gap(px(6.))
                .text_size(theme::font(16.))
                .font_weight(theme::LABEL_WEIGHT)
                .child(icon("ComputerIcon", p.muted).size(px(18.)))
                .child(label("devicesPage.system.title")),
        );
        if let Some(vm) = &system.virtual_machine {
            let body = div()
                .flex()
                .flex_col()
                .gap(px(2.))
                .child(
                    div()
                        .font_weight(theme::LABEL_WEIGHT)
                        .child(label(&vm.name_key)),
                )
                .child(label(&vm.meaning_key))
                .child(div().text_color(p.muted).child(label(&vm.check_key)));
            column = column.child(section(
                "InfoIcon",
                label("devicesReport.virtualMachine"),
                body.into_any_element(),
            ));
        }
        for summary in system_summary(system) {
            let mut body = div().flex().flex_col().gap(px(2.));
            for (name_key, value) in summary.fields {
                body = body.child(tr!(
                    "devicesPage.detail.field",
                    name = label(name_key),
                    value = value.unwrap_or_else(missing_text)
                ));
            }
            column = column.child(section(
                "ComponentsIcon",
                label(summary.title_key),
                body.into_any_element(),
            ));
        }
        let mut memory = div().flex().flex_col().gap(px(8.));
        if system.memory_modules.is_empty() {
            memory = memory.child(div().text_color(p.muted).child(missing_text()));
        } else {
            for module in &system.memory_modules {
                memory = memory.child(memory_module_card(module, &p));
            }
        }
        column = column.child(section(
            "MemoryIcon",
            label("devicesReport.memory.heading"),
            memory.into_any_element(),
        ));
        let dropouts: DropoutListView = self
            .data
            .get("deviceDropouts")
            .cloned()
            .and_then(|value| serde_json::from_value(value).ok())
            .unwrap_or_default();
        let mut dropout_body = div().flex().flex_col().gap(px(8.)).child(
            div()
                .text_size(theme::font(12.))
                .text_color(p.muted)
                .child(label("devicesPage.dropout.replugNote")),
        );
        if !self.device_dropout_target() {
            let settings_button = self
                .btn_small(
                    "devices-dropout-open-settings",
                    label("devicesPage.dropout.openSettings"),
                    Some("SettingsIcon"),
                    Tone::Plain,
                )
                .on_click(cx.listener(|this, _, window, cx| {
                    this.act(
                        Action::Preference("settingsSection".into(), json!("language")),
                        window,
                        cx,
                    )
                }));
            dropout_body = dropout_body.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .child(
                        div()
                            .text_color(p.muted)
                            .child(label("devicesPage.dropout.off")),
                    )
                    .child(div().flex().child(settings_button)),
            );
        }
        if dropouts.records.is_empty() {
            dropout_body = dropout_body.child(
                div()
                    .text_color(p.muted)
                    .child(label("devicesPage.dropout.empty")),
            );
        } else {
            for record in dropouts.records.iter().take(50) {
                let model = record
                    .model
                    .clone()
                    .filter(|value| !value.trim().is_empty())
                    .unwrap_or_else(|| label("devicesPage.dropout.unknownModel"));
                let gap_ms = record.returned_at.saturating_sub(record.disappeared_at);
                let gap = tr!(
                    "devicesPage.dropout.gap",
                    seconds = format!("{:.1}", gap_ms as f64 / 1000.0)
                );
                dropout_body = dropout_body.child(
                    div()
                        .border_1()
                        .border_color(p.stroke)
                        .rounded(px(6.))
                        .p(px(8.))
                        .flex()
                        .flex_col()
                        .gap(px(2.))
                        .child(div().font_weight(theme::LABEL_WEIGHT).child(model))
                        .child(
                            div()
                                .text_size(theme::font(12.))
                                .text_color(p.muted)
                                .child(date_time(record.disappeared_at as f64)),
                        )
                        .child(
                            div()
                                .text_size(theme::font(12.))
                                .text_color(p.muted)
                                .child(gap),
                        ),
                );
            }
        }
        column = column.child(section(
            "HistoryIcon",
            tr!("devicesPage.dropout.heading", total = dropouts.total),
            dropout_body.into_any_element(),
        ));
        let scroll = scrollbar::fresh_handle("devices-details", 0);
        div()
            .id("devices-details")
            .size_full()
            .overflow_y_scroll()
            .track_scroll(&scroll)
            .child(column)
            .child(scrollbar::scrollbar(
                "devices-details-scrollbar",
                &scroll,
                p.dark,
            ))
            .into_any_element()
    }

    fn devices_footer(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> Div {
        let p = self.palette;
        let pending = self
            .pending
            .values()
            .any(|pending| pending.command == "list_devices");
        let summary = tr!(
            "devicesPage.footer.summary",
            devices = self.devices.device_count(),
            devnodes = self.devices.devnode_count(),
            hidden = self.devices.hidden_software()
        );
        let read = self
            .devices
            .read_at
            .map(|at| tr!("devicesPage.readAt", time = date_time(at as f64)))
            .unwrap_or_default();
        let refresh_text = label("devicesPage.refresh");
        let save_items = vec![
            MenuItem::new(
                label("devicesPage.save.csv"),
                Action::Devices(DevicesAction::Save(SaveFormat::Csv)),
            )
            .icon("DocumentIcon"),
            MenuItem::new(
                label("devicesPage.save.html"),
                Action::Devices(DevicesAction::Save(SaveFormat::Html)),
            )
            .icon("SaveFolderIcon"),
        ];
        div()
            .flex_shrink_0()
            .px(px(16.))
            .flex()
            .items_center()
            .gap(px(16.))
            .text_size(theme::font(12.))
            .text_color(p.muted)
            .child(div().min_w_0().truncate().child(summary))
            .when(!read.is_empty(), |d| {
                d.child(div().whitespace_nowrap().child(read))
            })
            .child(div().flex_1())
            .when(pending, |d| d.child(self.spinner(12., p.accent)))
            .child(self.drop_down(
                "devices-save",
                label("devicesPage.save.button"),
                save_items,
                cx,
            ))
            .child(
                self.btn(
                    "devices-refresh",
                    refresh_text.clone(),
                    Some("RefreshIcon"),
                    Tone::Plain,
                )
                .inert_dimmed(pending)
                .accessibility_label(refresh_text)
                .on_click(cx.listener(|this, _, window, cx| {
                    this.act(Action::Devices(DevicesAction::Refresh), window, cx)
                })),
            )
    }
}
