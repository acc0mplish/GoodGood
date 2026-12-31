//! Components: the parts of GoodGood that stay on the desktop outside its
//! window: the tray, the desktop monitor, the taskbar monitor and, as it
//! arrives, the island. Each available component has a section of its
//! settings; a planned one is listed with what it will be.
use super::*;
use crate::frontend::monitors::{
    absent_name, arrange, device_kind, devices, main_gpu_key, metric_color, metric_key,
    top_processes_label,
};
use crate::frontend::widgets::Tone;
use crate::settings::{
    DesktopMonitor, MONITOR_OPACITIES, Metric, Reading, ReadingAlign, ReadingColor, ReadingStyle,
    TaskbarMonitor, TopProcessMetric, TopProcesses, parse_hex_color,
};

/// A style as command argument: none when empty.
fn style_value(style: &ReadingStyle) -> Value {
    if style.is_empty() {
        Value::Null
    } else {
        serde_json::to_value(style).unwrap_or(Value::Null)
    }
}

/// A component of the page: its key (`components.*` texts), its icon and
/// whether it is available yet. Settings of a component that ships go in a
/// section of its own, before the planned ones.
pub(in crate::frontend) struct Component {
    pub key: &'static str,
    pub glyph: &'static str,
    pub available: bool,
}

pub(in crate::frontend) const COMPONENTS: [Component; 4] = [
    Component {
        key: "tray",
        glyph: "TrayIcon",
        available: true,
    },
    Component {
        key: "desktop",
        glyph: "ComputerIcon",
        available: true,
    },
    Component {
        key: "taskbar",
        glyph: "GaugeIcon",
        available: true,
    },
    Component {
        key: "island",
        glyph: "NavTopIcon",
        available: false,
    },
];

/// The width of the device names beside the options.
const NAME_COLUMN: f32 = 240.;

/// A row of options: a device, the default one of its kind, or the CPU, the
/// memory and the rest.
struct OptionRow {
    /// Its place in the card's element ids and test anchors.
    id: String,
    title: String,
    detail: String,
    /// The device its readings name; none for the default.
    device: Option<String>,
    /// The device's own key, when the row holds the readings without one
    /// (the main GPU): readings that name it are checked here too.
    alias: Option<String>,
    /// The GPU engine the row's `GpuEngine` reading follows.
    engine: Option<String>,
    metrics: Vec<Metric>,
}

/// The metrics on offer, a section of rows per kind of device, in the order of
/// `Metric::ALL`.
const METRIC_GROUPS: [(&str, &[Metric]); 6] = [
    (
        "cpu",
        &[
            Metric::Cpu,
            Metric::CpuTemperature,
            Metric::CpuClock,
            Metric::CpuPower,
            Metric::CpuPerformance,
            Metric::CpuPerformanceClock,
            Metric::CpuEfficiency,
            Metric::CpuEfficiencyClock,
            Metric::CpuLowPower,
            Metric::CpuLowPowerClock,
        ],
    ),
    ("memory", &[Metric::Memory, Metric::MemoryUsed]),
    (
        "gpu",
        &[
            Metric::Gpu,
            Metric::GpuTemperature,
            Metric::GpuMemory,
            Metric::GpuClock,
            Metric::GpuPower,
            Metric::GpuFan,
            Metric::GpuEngine,
        ],
    ),
    (
        "disk",
        &[
            Metric::Disk,
            Metric::DiskActive,
            Metric::DiskTemperature,
            Metric::VolumeUsage,
        ],
    ),
    ("network", &[Metric::Network]),
    ("other", &[Metric::Battery, Metric::Uptime]),
];

/// The column of cards, as wide as the settings' cards.
const CONTENT: f32 = 780.;

/// The taskbar monitor's styles, as saved, in the order offered.
pub(in crate::frontend) const TASKBAR_STYLES: [&str; 4] =
    ["labels", "curves", "capsules", "figures"];

/// What a control of the taskbar monitor's panel does.
#[derive(Clone, Debug, PartialEq)]
pub(in crate::frontend) enum TaskbarChoice {
    Style(&'static str),
    /// The readings with one added or taken away, as saved.
    Readings(Vec<String>),
    /// The components page in the window.
    Settings,
    Hide,
}

/// A kind of reading in the taskbar monitor's panel: the CPU, the memory,
/// the GPUs, the disks, the network adapters or the rest.
#[derive(Clone, Debug, PartialEq)]
pub(in crate::frontend) struct PanelKind {
    pub key: &'static str,
    pub title: String,
    /// What tells its only device apart, for its tip.
    pub tip: String,
    pub tone: Hsla,
    /// One with no tab, or a tab per device of several.
    pub devices: Vec<PanelDevice>,
}

/// A device's options, or all of a kind's when it has no tabs.
#[derive(Clone, Debug, PartialEq)]
pub(in crate::frontend) struct PanelDevice {
    pub tab: String,
    pub tip: String,
    /// Some of its readings are chosen: its tab carries a dot.
    pub chosen: bool,
    pub options: Vec<PanelOption>,
}

/// A reading to check: its key (`Reading::text`), its name and tip,
/// whether it shows, and the readings with it added or taken away.
#[derive(Clone, Debug, PartialEq)]
pub(in crate::frontend) struct PanelOption {
    pub key: String,
    pub text: String,
    pub tip: String,
    pub on: bool,
    pub readings: Vec<String>,
}

impl Desktop {
    pub(in crate::frontend) fn components_view(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if self.ui.located.is_some() {
            window.request_animation_frame();
        }
        let p = self.palette;
        let settings = self.data["settings"].clone();
        let tray = self.tray_cards(&settings, window, cx);
        let desktop = self.desktop_cards(&settings, window, cx);
        let taskbar = self.taskbar_cards(&settings, window, cx);
        let planned = COMPONENTS
            .iter()
            .filter(|component| !component.available)
            .map(|component| {
                self.setting(
                    component.key,
                    self.glyph(component.glyph),
                    label(&format!("components.planned.{}.title", component.key)),
                    Some(
                        label(&format!("components.planned.{}.desc", component.key))
                            .into_any_element(),
                    ),
                    None,
                    vec![self.state_pill(label("components.planned.state"), "off")],
                    false,
                )
            })
            .collect::<Vec<_>>();
        let section = |first: bool, key: &str, cards: Vec<AnyElement>| {
            div()
                .id(SharedString::from(format!("components-{key}")))
                .w_full()
                .flex()
                .flex_col()
                .flex_shrink_0()
                .gap(px(4.))
                .child(
                    div()
                        .mt(px(if first { 6. } else { 28. }))
                        .mb(px(6.))
                        .text_size(theme::font(14.))
                        .font_weight(theme::LABEL_WEIGHT)
                        .text_color(p.ink)
                        .child(label(&format!("components.sections.{key}"))),
                )
                .children(cards)
        };
        let body = div()
            .id("components-content")
            .size_full()
            .overflow_y_scroll()
            .track_scroll(&self.components_scroll)
            .flex()
            .flex_col()
            .items_center()
            .pl(px(4.))
            .pr(px(4. + scrollbar::SIZE))
            .pt(px(4.))
            .pb(px(32.))
            .child(
                div()
                    .w_full()
                    .max_w(px(CONTENT))
                    .flex()
                    .flex_col()
                    .child(section(true, "tray", tray))
                    .child(section(false, "desktop", desktop))
                    .child(section(false, "taskbar", taskbar))
                    .child(section(false, "planned", planned)),
            )
            .child(scrollbar::scrollbar(
                "components-scrollbar",
                &self.components_scroll,
                p.dark,
            ));
        div()
            .size_full()
            .min_h_0()
            .px(px(12.))
            .child(body)
            .into_any_element()
    }

    /// Every reading the tray icon can show, as saved text and a label.
    fn tray_reading_options(&self) -> Vec<(String, String)> {
        let mut options: Vec<(String, String)> = Vec::new();
        for section in 0..METRIC_GROUPS.len() {
            for row in self.option_rows(section, &[]) {
                for metric in &row.metrics {
                    let reading = Reading {
                        metric: *metric,
                        device: row.device.clone(),
                        engine: row.engine.clone(),
                    };
                    let key = reading.text();
                    if options.iter().any(|(existing, _)| *existing == key) {
                        continue;
                    }
                    let metric_name =
                        label(&format!("components.metric.{}.option", metric_key(*metric)));
                    let name =
                        if row.device.is_some() || row.engine.is_some() || row.alias.is_some() {
                            tr!(
                                "components.metric.onDevice",
                                device = row.title.clone(),
                                metric = metric_name
                            )
                        } else {
                            label(&format!("components.metric.{}.name", metric_key(*metric)))
                        };
                    options.push((key, name));
                }
            }
        }
        options
    }

    /// The tray's look, its hover card, what a right click opens, and how
    /// GoodGood stays in the tray.
    fn tray_cards(
        &mut self,
        settings: &Value,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let looks = ["logo", "load", "share", "number"];
        let look = text(settings, "trayIcon");
        let icon = self.segments(
            "setting-trayIcon",
            looks
                .iter()
                .map(|value| {
                    (
                        label(&format!("components.tray.icon.{value}")),
                        None,
                        Action::Invoke("set_tray".into(), json!({ "icon": value })),
                        look == *value || (look.is_empty() && *value == "load"),
                    )
                })
                .collect(),
            cx,
        );
        let metric_value = text(settings, "trayMetric");
        let metric_value = if metric_value.is_empty() {
            "cpu".to_owned()
        } else {
            metric_value.to_owned()
        };
        let readings = self.tray_reading_options();
        let keys = readings
            .iter()
            .map(|(key, _)| key.clone())
            .collect::<Vec<_>>();
        let options = readings.iter().map(|(_, name)| name.clone()).collect();
        let selected = keys.iter().position(|key| *key == metric_value);
        let metric = self.select(
            "setting-trayMetric",
            label("components.tray.metric.title"),
            options,
            selected,
            false,
            move |this, index, window, cx| {
                let key = keys[index].clone();
                this.request(
                    "set_tray",
                    json!({ "metric": key }),
                    Some("settings"),
                    window,
                    cx,
                );
            },
            cx,
        );
        let menus = ["panel", "menu"];
        let menu = text(settings, "trayMenu");
        let menu = self.segments(
            "setting-trayMenu",
            menus
                .iter()
                .map(|value| {
                    (
                        label(&format!("components.tray.menu.{value}")),
                        None,
                        Action::Invoke("set_tray".into(), json!({ "menu": value })),
                        menu == *value || (menu.is_empty() && *value == "panel"),
                    )
                })
                .collect(),
            cx,
        );
        let card = self.setting_toggle(
            "trayCard",
            settings["trayCard"].as_bool().unwrap_or(true),
            "set_tray",
            "card",
            window,
            cx,
        );
        let card_processes = self.setting_toggle(
            "trayCardProcesses",
            settings["topProcesses"]["trayCard"]
                .as_bool()
                .unwrap_or(false),
            "set_top_processes",
            "trayCard",
            window,
            cx,
        );
        let close = self.setting_toggle(
            "closeToTray",
            boolean(settings, "closeToTray"),
            "set_close_to_tray",
            "value",
            window,
            cx,
        );
        let interval = self.background_select("components", "tray", cx);
        vec![
            self.setting_text(
                "trayIcon",
                "TrayIcon",
                "components.tray.icon.title",
                "components.tray.icon.desc",
                vec![icon],
                false,
            ),
            self.setting_text(
                "trayMetric",
                "GaugeIcon",
                "components.tray.metric.title",
                "components.tray.metric.desc",
                vec![metric],
                false,
            ),
            self.setting_text(
                "trayCard",
                "PointerIcon",
                "components.tray.card.title",
                "components.tray.card.desc",
                vec![card],
                false,
            ),
            self.setting_text(
                "trayCardProcesses",
                "ListIcon",
                "components.tray.card.processes.title",
                "components.tray.card.processes.desc",
                vec![card_processes],
                false,
            ),
            self.setting_text(
                "trayMenu",
                "DashboardIcon",
                "components.tray.menu.title",
                "components.tray.menu.desc",
                vec![menu],
                false,
            ),
            self.setting_text(
                "closeToTray",
                "CloseIcon",
                "settings.startup.closeToTray.title",
                "settings.startup.closeToTray.desc",
                vec![close],
                false,
            ),
            self.tray_page_setting(cx),
            self.setting_text(
                "trayInterval",
                "TimerIcon",
                "settings.data.tray.title",
                "settings.data.tray.desc",
                vec![interval],
                false,
            ),
        ]
    }

    /// The rows of options for one kind of reading, from the sample: one row
    /// for the CPU, the memory and the rest; for GPUs, disks and network
    /// adapters one row for the only device, or with several a row for the
    /// default (all of them, or the main GPU) and one for each, and a row
    /// for each device chosen before that is away now.
    fn option_rows(&self, section: usize, chosen: &[Reading]) -> Vec<OptionRow> {
        let (group, metrics) = METRIC_GROUPS[section];
        let snapshot = &self.snapshot;
        let hardware = &snapshot["hardware"];
        let group_title = label(&format!("components.metrics.group.{group}"));
        let row = |id: String, title: String, detail: String, device: Option<String>| OptionRow {
            id,
            title,
            detail,
            device,
            alias: None,
            engine: None,
            metrics: metrics.to_vec(),
        };
        let Some(kind) = metrics.first().and_then(|metric| device_kind(*metric)) else {
            let detail = match group {
                "cpu" => text(&hardware["cpu"], "name").trim().to_owned(),
                "memory" => {
                    let total = number(&snapshot["system"], "memTotal");
                    if total > 0. {
                        theme::bytes(total, false)
                    } else {
                        String::new()
                    }
                }
                _ => String::new(),
            };
            let mut only = row(group.into(), group_title, detail, None);
            // The battery is offered where there is one, or once chosen.
            if group == "other"
                && values(&hardware["batteries"]).is_empty()
                && !chosen
                    .iter()
                    .any(|reading| reading.metric == Metric::Battery)
            {
                only.metrics.retain(|metric| *metric != Metric::Battery);
            }
            return vec![only];
        };
        let devices = devices(snapshot, kind);
        let mut rows = match devices.as_slice() {
            [] => vec![row(group.into(), group_title, String::new(), None)],
            [only] => {
                let detail = if kind == "gpu" {
                    only.title.clone()
                } else {
                    [only.title.as_str(), only.detail.as_str()]
                        .into_iter()
                        .filter(|part| !part.is_empty())
                        .collect::<Vec<_>>()
                        .join(" · ")
                };
                vec![row(group.into(), group_title, detail, None)]
            }
            many if kind == "gpu" => {
                // The main GPU's row holds the readings without a device,
                // which follow it; the others name theirs.
                let main = main_gpu_key(snapshot, many);
                let mut rows = Vec::new();
                for (index, device) in many.iter().enumerate() {
                    let is_main = main.as_deref() == Some(device.key.as_str());
                    let detail = if is_main {
                        tr!("components.metrics.gpuMain", memory = device.detail.clone())
                    } else {
                        device.detail.clone()
                    };
                    let mut gpu = row(
                        format!("gpu-{index}"),
                        device.title.clone(),
                        detail,
                        (!is_main).then(|| device.key.clone()),
                    );
                    if is_main {
                        gpu.alias = Some(device.key.clone());
                        rows.insert(0, gpu);
                    } else {
                        rows.push(gpu);
                    }
                }
                rows
            }
            many => std::iter::once(row(
                group.into(),
                label(&format!("components.metrics.all.{group}")),
                label(&format!("components.metrics.all.{group}Detail")),
                None,
            ))
            .chain(many.iter().enumerate().map(|(index, device)| {
                row(
                    format!("{group}-{index}"),
                    device.title.clone(),
                    device.detail.clone(),
                    Some(device.key.clone()),
                )
            }))
            .collect(),
        };
        if kind == "gpu" {
            for row in &mut rows {
                row.metrics.retain(|metric| *metric != Metric::GpuEngine);
            }
            for (index, device) in devices.iter().enumerate() {
                for (engine_index, engine) in
                    values(&device.sample["info"]["engines"]).iter().enumerate()
                {
                    let Some(name) = engine.as_str().filter(|name| !name.is_empty()) else {
                        continue;
                    };
                    rows.push(OptionRow {
                        id: format!("gpu-engine-{index}-{engine_index}"),
                        title: format!("{} · {name}", device.title),
                        detail: String::new(),
                        device: Some(device.key.clone()),
                        alias: None,
                        engine: Some(name.to_owned()),
                        metrics: vec![Metric::GpuEngine],
                    });
                }
            }
        }
        // Devices chosen before and away now, so that they can be unchosen.
        let mut away: Vec<&str> = Vec::new();
        for reading in chosen {
            if let Some(key) = reading.device.as_deref()
                && device_kind(reading.metric) == Some(kind)
                && !devices.iter().any(|device| device.key == key)
                && !away.contains(&key)
            {
                away.push(key);
            }
        }
        for (index, key) in away.into_iter().enumerate() {
            rows.push(row(
                format!("{group}-away-{index}"),
                absent_name(key),
                label("components.metrics.absent"),
                Some(key.to_owned()),
            ));
        }
        if kind == "gpu" {
            for reading in chosen {
                if reading.metric != Metric::GpuEngine {
                    continue;
                }
                let listed = rows.iter().any(|row| {
                    row.metrics.contains(&Metric::GpuEngine)
                        && row.device == reading.device
                        && row.engine == reading.engine
                });
                if !listed {
                    rows.push(OptionRow {
                        id: format!("gpu-engine-away-{}", rows.len()),
                        title: format!(
                            "{} · {}",
                            absent_name(reading.device.as_deref().unwrap_or_default()),
                            reading.engine.as_deref().unwrap_or_default()
                        ),
                        detail: label("components.metrics.absent"),
                        device: reading.device.clone(),
                        alias: None,
                        engine: reading.engine.clone(),
                        metrics: vec![Metric::GpuEngine],
                    });
                }
            }
        }
        rows
    }

    /// `metric` of `row`: its reading, whether it is among `chosen`, and
    /// the readings with it added or taken away, as saved.
    fn toggled(
        &self,
        chosen: &[Reading],
        row: &OptionRow,
        metric: Metric,
    ) -> (Reading, bool, Vec<String>) {
        let reading = Reading {
            metric,
            device: row.device.clone(),
            engine: row.engine.clone(),
        };
        let alias = row.alias.clone().map(|device| Reading {
            metric,
            device: Some(device),
            engine: row.engine.clone(),
        });
        let on =
            chosen.contains(&reading) || alias.as_ref().is_some_and(|alias| chosen.contains(alias));
        let mut next = chosen
            .iter()
            .filter(|other| **other != reading && Some(*other) != alias.as_ref())
            .cloned()
            .collect::<Vec<_>>();
        if !on {
            next.push(reading.clone());
        }
        let next = arrange(&self.snapshot, next)
            .iter()
            .map(Reading::text)
            .collect::<Vec<_>>();
        (reading, on, next)
    }

    /// The readings the taskbar monitor's panel offers, as the components
    /// page offers them: per kind, one set of options, or with several
    /// devices of a kind a tab per device (the GPUs, the disks); network
    /// adapters, with one reading each, are options of their own.
    pub(in crate::frontend) fn taskbar_panel_kinds(&self) -> Vec<PanelKind> {
        let monitor: TaskbarMonitor =
            serde_json::from_value(self.data["settings"]["taskbarMonitor"].clone())
                .unwrap_or_default();
        let chosen = &monitor.metrics;
        let option = |row: &OptionRow, metric: Metric, text: String, tip: String| {
            let (reading, on, readings) = self.toggled(chosen, row, metric);
            PanelOption {
                key: reading.text(),
                text,
                tip,
                on,
                readings,
            }
        };
        let metric_name =
            |metric: Metric| label(&format!("components.metric.{}.option", metric_key(metric)));
        let mut kinds = Vec::new();
        for (section, (group, metrics)) in METRIC_GROUPS.iter().enumerate() {
            let rows = self.option_rows(section, chosen);
            let devices = match rows.as_slice() {
                [] => continue,
                [row] => vec![PanelDevice {
                    tab: String::new(),
                    tip: String::new(),
                    chosen: false,
                    options: row
                        .metrics
                        .iter()
                        .map(|metric| option(row, *metric, metric_name(*metric), String::new()))
                        .collect(),
                }],
                rows if rows.iter().all(|row| row.metrics.len() == 1) => vec![PanelDevice {
                    tab: String::new(),
                    tip: String::new(),
                    chosen: false,
                    options: rows
                        .iter()
                        .map(|row| {
                            option(row, row.metrics[0], row.title.clone(), row.detail.clone())
                        })
                        .collect(),
                }],
                rows => rows
                    .iter()
                    .map(|row| {
                        let options = row
                            .metrics
                            .iter()
                            .map(|metric| option(row, *metric, metric_name(*metric), String::new()))
                            .collect::<Vec<_>>();
                        PanelDevice {
                            tab: row.title.clone(),
                            tip: row.detail.clone(),
                            chosen: options.iter().any(|option| option.on),
                            options,
                        }
                    })
                    .collect(),
            };
            kinds.push(PanelKind {
                key: group,
                title: label(&format!("components.metrics.group.{group}")),
                tip: match rows.as_slice() {
                    [row] => row.detail.clone(),
                    _ => String::new(),
                },
                tone: metric_color(metrics[0], self.palette),
                devices,
            });
        }
        kinds
    }

    /// What the control the tests name by `key` does: "style:curves",
    /// "reading:<reading>" (as saved), "settings" or "hide".
    pub(in crate::frontend) fn taskbar_panel_choice(&self, key: &str) -> Option<TaskbarChoice> {
        if let Some(style) = key.strip_prefix("style:") {
            return TASKBAR_STYLES
                .iter()
                .find(|value| **value == style)
                .map(|value| TaskbarChoice::Style(value));
        }
        if let Some(reading) = key.strip_prefix("reading:") {
            return self
                .taskbar_panel_kinds()
                .into_iter()
                .flat_map(|kind| kind.devices)
                .flat_map(|device| device.options)
                .find(|option| option.key == reading)
                .map(|option| TaskbarChoice::Readings(option.readings));
        }
        match key {
            "settings" => Some(TaskbarChoice::Settings),
            "hide" => Some(TaskbarChoice::Hide),
            _ => None,
        }
    }

    /// A monitor's readings, checked in a table under its card's
    /// description: a row per device (or for the CPU, the memory and the
    /// rest), its name and what tells it apart on the left, its options in
    /// fixed columns on the right, kinds of device apart. A click adds or
    /// removes one; checking changes only its box.
    fn metric_card(
        &self,
        id: &str,
        settings_key: &'static str,
        command: &'static str,
        chosen: &[Reading],
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let p = self.palette;
        let option = |row: &OptionRow, metric: Metric| {
            let (_, on, next) = self.toggled(chosen, row, metric);
            let key = metric_key(metric);
            let name = label(&format!("components.metric.{key}.option"));
            let anchor = SharedString::from(format!("{id}-{}-{key}", row.id));
            let anchors = self.ui.anchors.clone();
            Button::new(anchor.clone())
                .relative()
                .when(self.options.test, |option| {
                    option.child(
                        canvas(
                            move |bounds, _, _| {
                                anchors.borrow_mut().insert(anchor.clone(), bounds);
                            },
                            |_, _, _, _| {},
                        )
                        .absolute()
                        .inset_0(),
                    )
                })
                .h(px(32.))
                .min_w_0()
                .flex()
                .items_center()
                .justify_start()
                .gap(px(8.))
                .px(px(8.))
                .rounded(px(4.))
                .text_size(theme::font(13.))
                .text_color(p.ink)
                .role(Role::CheckBox)
                .aria_toggled(if on { Toggled::True } else { Toggled::False })
                .accessibility_label(format!("{} {name}", row.title))
                .hover(move |style| style.bg(p.hover))
                .active(move |style| style.bg(p.press))
                .child(self.check_box(on, false))
                .child(div().min_w_0().truncate().child(name))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.choose_metrics(settings_key, command, next.clone(), window, cx);
                }))
                .into_any_element()
        };
        let row_element = |row: &OptionRow| {
            let full = if row.detail.is_empty() {
                row.title.clone()
            } else {
                format!("{}\n{}", row.title, row.detail)
            };
            div()
                .flex()
                .items_start()
                .gap(px(12.))
                .child(
                    div()
                        .id(SharedString::from(format!("{id}-{}-name", row.id)))
                        .w(px(NAME_COLUMN))
                        .flex_shrink_0()
                        .min_h(px(32.))
                        .flex()
                        .flex_col()
                        .justify_center()
                        .child(
                            div()
                                .truncate()
                                .text_size(theme::font(13.))
                                .text_color(p.ink)
                                .child(row.title.clone()),
                        )
                        .when(!row.detail.is_empty(), |cell| {
                            cell.child(
                                div()
                                    .truncate()
                                    .text_size(theme::font(12.))
                                    .text_color(p.muted)
                                    .child(row.detail.clone()),
                            )
                        })
                        .tooltip(move |window, cx| widgets::tooltip(full.clone(), window, cx)),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .grid()
                        .grid_cols(3)
                        .gap_x(px(4.))
                        .gap_y(px(2.))
                        .children(row.metrics.iter().map(|metric| option(row, *metric))),
                )
                .into_any_element()
        };
        let sections = (0..METRIC_GROUPS.len()).map(|section| {
            let rows = self.option_rows(section, chosen);
            div()
                .flex()
                .flex_col()
                .gap(px(6.))
                .when(section > 0, |group| {
                    group
                        .pt(px(8.))
                        .mt(px(8.))
                        .border_t_1()
                        .border_color(p.stroke)
                })
                .children(rows.iter().map(row_element))
        });
        let desc = div()
            .child(label("components.metrics.desc"))
            .child(
                div()
                    .mt(px(10.))
                    .flex()
                    .flex_col()
                    .text_color(p.ink)
                    .children(sections),
            )
            .into_any_element();
        self.setting(
            id,
            self.glyph("ListIcon"),
            label("components.metrics.title"),
            Some(desc),
            None,
            Vec::new(),
            false,
        )
    }

    /// A reading's saved display style from the settings the page holds.
    fn reading_style(&self, monitor_key: &str, reading: &str) -> ReadingStyle {
        serde_json::from_value(
            self.data["settings"][monitor_key]["styles"]
                .get(reading)
                .cloned()
                .unwrap_or(Value::Null),
        )
        .unwrap_or_default()
    }

    /// The extent of the taskbar monitor card, including its per-reading
    /// display format.
    fn style_card(
        &mut self,
        id: &str,
        monitor_key: &'static str,
        chosen: &[Reading],
        styles: &std::collections::BTreeMap<String, ReadingStyle>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let p = self.palette;
        let rows = chosen
            .iter()
            .map(|reading| {
                let key = reading.text();
                let style = styles.get(&key).cloned().unwrap_or_default();
                let reading_key = key.clone();
                let args = move |next: ReadingStyle| {
                    json!({
                        "monitor": monitor_key,
                        "reading": reading_key.clone(),
                        "style": style_value(&next),
                    })
                };
                let metric = label(&format!(
                    "components.metric.{}.name",
                    metric_key(reading.metric)
                ));
                let name = match &style.name {
                    Some(custom) => custom.clone(),
                    None => metric.clone(),
                };
                let input = self.style_name_input(monitor_key, &key, style.name.as_deref(), window, cx);
                let name_field = div().w(px(180.)).child(self.text_field(
                    &input,
                    widgets::input(&input),
                    widgets::Field::Boxed,
                    name.into(),
                    true,
                    window,
                    cx,
                ));
                let color = style.color.unwrap_or_default();
                let colors = [
                    (ReadingColor::Auto, "auto"),
                    (ReadingColor::Cpu, "cpu"),
                    (ReadingColor::Memory, "memory"),
                    (ReadingColor::Gpu, "gpu"),
                    (ReadingColor::Disk, "disk"),
                    (ReadingColor::Network, "network"),
                    (ReadingColor::Battery, "battery"),
                    (ReadingColor::Plain, "plain"),
                ];
                let color_select = self.select(
                    SharedString::from(format!("style-color-{id}-{key}")),
                    label("components.style.color"),
                    colors
                        .iter()
                        .map(|(_, key)| label(&format!("components.style.colors.{key}")))
                        .collect(),
                    colors.iter().position(|(value, _)| *value == color),
                    false,
                    {
                        let args = args.clone();
                        let style = style.clone();
                        move |this, index, window, cx| {
                            let value = colors[index].0;
                            let mut next = style.clone();
                            next.color = (value != ReadingColor::Auto).then_some(value);
                            this.request(
                                "set_monitor_style",
                                args(next),
                                Some("settings"),
                                window,
                                cx,
                            );
                        }
                    },
                    cx,
                );
                let decimals = [
                    (None, label("components.style.default")),
                    (Some(0u8), "0".into()),
                    (Some(1u8), "1".into()),
                    (Some(2u8), "2".into()),
                    (Some(3u8), "3".into()),
                ];
                let decimals_select = self.select(
                    SharedString::from(format!("style-decimals-{id}-{key}")),
                    label("components.style.decimals"),
                    decimals.iter().map(|(_, text)| text.clone()).collect(),
                    decimals
                        .iter()
                        .position(|(value, _)| *value == style.decimals),
                    false,
                    {
                        let args = args.clone();
                        let style = style.clone();
                        move |this, index, window, cx| {
                            let mut next = style.clone();
                            next.decimals = decimals[index].0;
                            this.request(
                                "set_monitor_style",
                                args(next),
                                Some("settings"),
                                window,
                                cx,
                            );
                        }
                    },
                    cx,
                );
                let align = style.align.unwrap_or_default();
                let mut no_align = style.clone();
                no_align.align = None;
                let mut left_align = style.clone();
                left_align.align = Some(ReadingAlign::Left);
                let mut right_align = style.clone();
                right_align.align = Some(ReadingAlign::Right);
                let align_segments = self.segments(
                    SharedString::from(format!("style-align-{id}-{key}")),
                    vec![
                        (
                            label("components.style.alignAuto"),
                            None,
                            Action::Invoke(
                                "set_monitor_style".into(),
                                json!({"monitor": monitor_key, "reading": key.clone(), "style": style_value(&no_align)}),
                            ),
                            align == ReadingAlign::Auto,
                        ),
                        (
                            label("components.style.alignLeft"),
                            None,
                            Action::Invoke(
                                "set_monitor_style".into(),
                                json!({"monitor": monitor_key, "reading": key.clone(), "style": style_value(&left_align)}),
                            ),
                            align == ReadingAlign::Left,
                        ),
                        (
                            label("components.style.alignRight"),
                            None,
                            Action::Invoke(
                                "set_monitor_style".into(),
                                json!({"monitor": monitor_key, "reading": key.clone(), "style": style_value(&right_align)}),
                            ),
                            align == ReadingAlign::Right,
                        ),
                    ],
                    cx,
                );
                let mut controls = vec![
                    name_field.into_any_element(),
                    color_select,
                    decimals_select,
                    align_segments,
                ];
                let combined_eligible = matches!(
                    reading.metric,
                    Metric::MemoryUsed | Metric::GpuMemory | Metric::VolumeUsage
                );
                if combined_eligible {
                    let mut on = style.clone();
                    on.combined = Some(true);
                    let mut off = style.clone();
                    off.combined = Some(false);
                    controls.push(self.segments(
                        SharedString::from(format!("style-combined-{id}-{key}")),
                        vec![
                            (
                                label("components.style.combined"),
                                None,
                                Action::Invoke(
                                    "set_monitor_style".into(),
                                    json!({"monitor": monitor_key, "reading": key.clone(), "style": style_value(&on)}),
                                ),
                                style.combined == Some(true),
                            ),
                            (
                                label("components.style.combinedOff"),
                                None,
                                Action::Invoke(
                                    "set_monitor_style".into(),
                                    json!({"monitor": monitor_key, "reading": key.clone(), "style": style_value(&off)}),
                                ),
                                style.combined != Some(true),
                            ),
                        ],
                        cx,
                    ));
                }
                let mut alert_on = style.clone();
                alert_on.alert = Some(true);
                let mut alert_off = style.clone();
                alert_off.alert = Some(false);
                controls.push(self.segments(
                    SharedString::from(format!("style-alert-{id}-{key}")),
                    vec![
                        (
                            label("components.style.alertOn"),
                            None,
                            Action::Invoke(
                                "set_monitor_style".into(),
                                json!({"monitor": monitor_key, "reading": key.clone(), "style": style_value(&alert_on)}),
                            ),
                            style.alert != Some(false),
                        ),
                        (
                            label("components.style.alertOff"),
                            None,
                            Action::Invoke(
                                "set_monitor_style".into(),
                                json!({"monitor": monitor_key, "reading": key.clone(), "style": style_value(&alert_off)}),
                            ),
                            style.alert == Some(false),
                        ),
                    ],
                    cx,
                ));
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .pb(px(8.))
                    .border_b_1()
                    .border_color(p.stroke)
                    .child(
                        div()
                            .text_size(theme::font(12.))
                            .text_color(p.muted)
                            .child(metric),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap(px(6.))
                            .children(controls),
                    )
                    .into_any_element()
            })
            .collect::<Vec<_>>();
        if rows.is_empty() {
            return div().into_any_element();
        }
        let body = div()
            .flex()
            .flex_col()
            .gap(px(4.))
            .children(rows)
            .into_any_element();
        self.setting(
            id,
            self.glyph("ListIcon"),
            label("components.style.title"),
            Some(body),
            None,
            Vec::new(),
            false,
        )
    }

    /// An inline name box for one reading's style, kept across frames.
    fn style_name_input(
        &mut self,
        monitor_key: &'static str,
        reading: &str,
        initial: Option<&str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<InputState> {
        let key = format!("style-name:{monitor_key}:{reading}");
        if let Some(input) = self.ui.inputs.get(&key).cloned() {
            return input;
        }
        let initial = initial.unwrap_or("").to_owned();
        let input = cx.new(|cx| {
            let mut state = InputState::new(window, cx);
            state.set_value(initial, window, cx);
            state
        });
        let reading = reading.to_owned();
        self.subscriptions.push(cx.subscribe_in(
            &input,
            window,
            move |this, input, event, window, cx| {
                if !matches!(event, InputEvent::PressEnter { .. } | InputEvent::Blur) {
                    return;
                }
                let text = input.read(cx).value().trim().to_owned();
                let mut style = this.reading_style(monitor_key, &reading);
                style.name = (!text.is_empty()).then_some(text);
                let style = style.sanitized();
                let value = if style.is_empty() {
                    Value::Null
                } else {
                    serde_json::to_value(style).unwrap_or(Value::Null)
                };
                this.request(
                    "set_monitor_style",
                    json!({ "monitor": monitor_key, "reading": reading, "style": value }),
                    Some("settings"),
                    window,
                    cx,
                );
            },
        ));
        self.ui.inputs.insert(key, input.clone());
        input
    }

    /// An inline hex colour box for the taskbar monitor, kept across frames.
    fn color_input(
        &mut self,
        key: &'static str,
        initial: Option<&str>,
        field: &'static str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<InputState> {
        if let Some(input) = self.ui.inputs.get(key).cloned() {
            return input;
        }
        let initial = initial.unwrap_or("").to_owned();
        let input = cx.new(|cx| {
            let mut state = InputState::new(window, cx);
            state.set_value(initial, window, cx);
            state
        });
        self.subscriptions.push(cx.subscribe_in(
            &input,
            window,
            move |this, input, event, window, cx| {
                if !matches!(event, InputEvent::PressEnter { .. } | InputEvent::Blur) {
                    return;
                }
                let text = input.read(cx).value().trim().to_owned();
                let value = if text.is_empty() {
                    Value::Null
                } else if parse_hex_color(&text).is_some() {
                    json!(text)
                } else {
                    return;
                };
                this.request(
                    "set_taskbar_monitor",
                    json!({ field: value }),
                    Some("settings"),
                    window,
                    cx,
                );
            },
        ));
        self.ui.inputs.insert(key.into(), input.clone());
        input
    }

    /// The desktop monitor: on or off, its metrics, how it sits among the
    /// other windows and how it answers the pointer.
    fn desktop_cards(
        &mut self,
        settings: &Value,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let monitor: DesktopMonitor =
            serde_json::from_value(settings["desktopMonitor"].clone()).unwrap_or_default();
        let command = "set_desktop_monitor";
        let mut toggle = |id: &str, value: bool, field: &str| {
            self.setting_toggle(id, value, command, field, window, cx)
        };
        let enabled = toggle("desktopMonitor", monitor.enabled, "enabled");
        let topmost = toggle("desktopTopmost", monitor.topmost, "topmost");
        let locked = toggle("desktopLocked", monitor.locked, "locked");
        let through = toggle("desktopClickThrough", monitor.click_through, "clickThrough");
        let auto_hide = toggle(
            "desktopAutoHide",
            monitor.auto_hide_fullscreen,
            "autoHideFullscreen",
        );
        let top: TopProcesses =
            serde_json::from_value(settings["topProcesses"].clone()).unwrap_or_default();
        let top_desktop = self.setting_toggle(
            "desktopTopProcesses",
            top.desktop,
            "set_top_processes",
            "desktop",
            window,
            cx,
        );
        let top_metric = self.select(
            "components-top-process-metric",
            label("components.desktop.top.metric.title"),
            TopProcessMetric::ALL
                .iter()
                .map(|metric| top_processes_label(*metric))
                .collect(),
            TopProcessMetric::ALL
                .iter()
                .position(|metric| *metric == top.metric),
            false,
            move |this, index, window, cx| {
                let metric = TopProcessMetric::ALL[index];
                this.request(
                    "set_top_processes",
                    json!({ "metric": metric.key() }),
                    Some("settings"),
                    window,
                    cx,
                );
            },
            cx,
        );
        let styles = self.style_card(
            "desktopStyles",
            "desktopMonitor",
            &monitor.metrics,
            &monitor.styles,
            window,
            cx,
        );
        let opacity = self.select(
            "components-desktop-opacity",
            label("components.desktop.opacity.title"),
            MONITOR_OPACITIES
                .iter()
                .map(|value| format!("{value}%"))
                .collect(),
            MONITOR_OPACITIES
                .iter()
                .position(|value| *value == monitor.opacity),
            false,
            move |this, index, window, cx| {
                this.request(
                    command,
                    json!({ "opacity": MONITOR_OPACITIES[index] }),
                    Some("settings"),
                    window,
                    cx,
                );
            },
            cx,
        );
        vec![
            self.setting_text(
                "desktopMonitor",
                "ComputerIcon",
                "components.desktop.title",
                "components.desktop.desc",
                vec![enabled],
                false,
            ),
            self.metric_card(
                "desktopMetrics",
                "desktopMonitor",
                command,
                &monitor.metrics,
                cx,
            ),
            styles,
            self.setting_text(
                "desktopTopmost",
                "PinIcon",
                "components.desktop.topmost.title",
                "components.desktop.topmost.desc",
                vec![topmost],
                false,
            ),
            self.setting_text(
                "desktopLocked",
                "LockIcon",
                "components.desktop.locked.title",
                "components.desktop.locked.desc",
                vec![locked],
                false,
            ),
            self.setting_text(
                "desktopClickThrough",
                "PointerIcon",
                "components.desktop.clickThrough.title",
                "components.desktop.clickThrough.desc",
                vec![through],
                false,
            ),
            self.setting_text(
                "desktopOpacity",
                "EyeIcon",
                "components.desktop.opacity.title",
                "components.desktop.opacity.desc",
                vec![opacity],
                false,
            ),
            self.setting_text(
                "desktopAutoHide",
                "EyeOffIcon",
                "components.desktop.autoHide.title",
                "components.desktop.autoHide.desc",
                vec![auto_hide],
                false,
            ),
            self.setting_text(
                "desktopTopProcesses",
                "ListIcon",
                "components.desktop.top.title",
                "components.desktop.top.desc",
                vec![top_desktop],
                false,
            ),
            self.setting_text(
                "desktopTopMetric",
                "GaugeIcon",
                "components.desktop.top.metric.title",
                "components.desktop.top.metric.desc",
                vec![top_metric],
                false,
            ),
        ]
    }

    /// The taskbar monitor: on or off, its metrics and where it sits.
    fn taskbar_cards(
        &mut self,
        settings: &Value,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let monitor: TaskbarMonitor =
            serde_json::from_value(settings["taskbarMonitor"].clone()).unwrap_or_default();
        let command = "set_taskbar_monitor";
        if monitor.enabled && !self.data.contains_key("taskbarMonitors") {
            self.request(
                "taskbar_monitors",
                json!({}),
                Some("taskbarMonitors"),
                window,
                cx,
            );
        }
        if monitor.enabled
            && !monitor.monitor.is_empty()
            && !self.data.contains_key("taskbarStatus")
        {
            self.request(
                "taskbar_monitor_status",
                json!({}),
                Some("taskbarStatus"),
                window,
                cx,
            );
        }
        let enabled = self.setting_toggle(
            "taskbarMonitor",
            monitor.enabled,
            command,
            "enabled",
            window,
            cx,
        );
        let place = text(&settings["taskbarMonitor"], "place");
        let place = self.segments(
            "setting-taskbarPlace",
            ["tray", "start"]
                .iter()
                .map(|value| {
                    (
                        label(&format!("components.taskbar.place.{value}")),
                        None,
                        Action::Invoke(command.into(), json!({ "place": value })),
                        place == *value || (place.is_empty() && *value == "tray"),
                    )
                })
                .collect(),
            cx,
        );
        let style = text(&settings["taskbarMonitor"], "style");
        let style = self.segments(
            "setting-taskbarStyle",
            TASKBAR_STYLES
                .iter()
                .map(|value| {
                    (
                        label(&format!("components.taskbar.style.{value}")),
                        None,
                        Action::Invoke(command.into(), json!({ "style": value })),
                        style == *value || (style.is_empty() && *value == "labels"),
                    )
                })
                .collect(),
            cx,
        );
        let mut displays: Vec<(String, String)> =
            vec![(String::new(), label("components.taskbar.monitor.primary"))];
        let listed = self
            .data
            .get("taskbarMonitors")
            .map(values)
            .unwrap_or_default();
        for (index, display) in listed.iter().enumerate() {
            let device = text(display, "device");
            if device.is_empty() || display["primary"].as_bool() == Some(true) {
                continue;
            }
            displays.push((
                device.to_owned(),
                tr!(
                    "components.taskbar.monitor.display",
                    number = index + 1,
                    width = display["width"].as_i64().unwrap_or(0),
                    height = display["height"].as_i64().unwrap_or(0)
                ),
            ));
        }
        let chosen_monitor = if monitor.monitor.eq_ignore_ascii_case("primary") {
            String::new()
        } else {
            monitor.monitor.clone()
        };
        if !chosen_monitor.is_empty() && !displays.iter().any(|(key, _)| *key == chosen_monitor) {
            displays.push((
                chosen_monitor.clone(),
                tr!(
                    "components.taskbar.monitor.absent",
                    device = chosen_monitor.as_str()
                ),
            ));
        }
        let monitor_keys = displays
            .iter()
            .map(|(key, _)| key.clone())
            .collect::<Vec<_>>();
        let monitor_selected = monitor_keys.iter().position(|key| *key == chosen_monitor);
        let monitor_select = self.select(
            "setting-taskbarMonitorDisplay",
            label("components.taskbar.monitor.title"),
            displays.into_iter().map(|(_, name)| name).collect(),
            monitor_selected,
            false,
            move |this, index, window, cx| {
                let key = monitor_keys[index].clone();
                this.data.remove("taskbarStatus");
                this.request(
                    "set_taskbar_monitor",
                    json!({ "monitor": key }),
                    Some("settings"),
                    window,
                    cx,
                );
            },
            cx,
        );
        let contrast_value = text(&settings["taskbarMonitor"], "contrast");
        let contrast = self.segments(
            "setting-taskbarContrast",
            ["auto", "outline", "shadow", "scrim"]
                .iter()
                .map(|value| {
                    (
                        label(&format!("components.taskbar.contrast.{value}")),
                        None,
                        Action::Invoke(command.into(), json!({ "contrast": value })),
                        contrast_value == *value || (contrast_value.is_empty() && *value == "auto"),
                    )
                })
                .collect(),
            cx,
        );
        let text_input = self.color_input(
            "taskbarTextColor",
            monitor.text_color.as_deref(),
            "textColor",
            window,
            cx,
        );
        let text_field = div().w(px(140.)).child(self.text_field(
            &text_input,
            widgets::input(&text_input),
            widgets::Field::Boxed,
            "#rrggbb".into(),
            true,
            window,
            cx,
        ));
        let background_input = self.color_input(
            "taskbarBackgroundColor",
            monitor.background_color.as_deref(),
            "backgroundColor",
            window,
            cx,
        );
        let background_field = div().w(px(140.)).child(self.text_field(
            &background_input,
            widgets::input(&background_input),
            widgets::Field::Boxed,
            "#rrggbb".into(),
            true,
            window,
            cx,
        ));
        let opacities = [0u8, 20, 40, 60, 80, 100];
        let opacity = self.select(
            "setting-taskbarBackgroundOpacity",
            label("components.taskbar.contrast.opacity"),
            opacities.iter().map(|value| format!("{value}%")).collect(),
            opacities
                .iter()
                .position(|value| *value == monitor.background_opacity),
            false,
            move |this, index, window, cx| {
                this.request(
                    "set_taskbar_monitor",
                    json!({ "backgroundOpacity": opacities[index] }),
                    Some("settings"),
                    window,
                    cx,
                );
            },
            cx,
        );
        let colors_row = div()
            .flex()
            .items_center()
            .gap(px(10.))
            .child(label("components.taskbar.contrast.textColor"))
            .child(text_field)
            .child(label("components.taskbar.contrast.backgroundColor"))
            .child(background_field)
            .child(opacity)
            .into_any_element();
        let fallback = self
            .data
            .get("taskbarStatus")
            .filter(|status| status["fallback"].as_bool() == Some(true))
            .and_then(|status| status["reason"].as_str())
            .map(|reason| match reason {
                "monitorMissing" => "monitorMissing",
                "taskbarMissing" => "taskbarMissing",
                "trayMissing" => "trayMissing",
                _ => "monitorMissing",
            })
            .map(|reason| {
                self.setting_text(
                    "taskbarMonitorFallback",
                    "GaugeIcon",
                    "components.taskbar.monitor.fallbackTitle",
                    &format!("components.taskbar.monitor.fallback.{reason}"),
                    Vec::new(),
                    false,
                )
            });
        let styles = self.style_card(
            "taskbarStyles",
            "taskbarMonitor",
            &monitor.metrics,
            &monitor.styles,
            window,
            cx,
        );
        let mut cards = vec![
            self.setting_text(
                "taskbarMonitor",
                "GaugeIcon",
                "components.taskbar.title",
                "components.taskbar.desc",
                vec![enabled],
                false,
            ),
            self.metric_card(
                "taskbarMetrics",
                "taskbarMonitor",
                command,
                &monitor.metrics,
                cx,
            ),
            styles,
            self.setting_text(
                "taskbarStyle",
                "PulseIcon",
                "components.taskbar.style.title",
                "components.taskbar.style.desc",
                vec![style],
                false,
            ),
            self.setting_text(
                "taskbarPlace",
                "FitWidthIcon",
                "components.taskbar.place.title",
                "components.taskbar.place.desc",
                vec![place],
                false,
            ),
            self.setting_text(
                "taskbarMonitorDisplay",
                "ComputerIcon",
                "components.taskbar.monitor.title",
                "components.taskbar.monitor.desc",
                vec![monitor_select],
                false,
            ),
            self.setting_text(
                "taskbarContrast",
                "EyeIcon",
                "components.taskbar.contrast.title",
                "components.taskbar.contrast.desc",
                vec![contrast],
                false,
            ),
            self.setting_text(
                "taskbarMonitorColors",
                "EyeIcon",
                "components.taskbar.contrast.colorsTitle",
                "components.taskbar.contrast.colorsDesc",
                vec![colors_row],
                false,
            ),
        ];
        cards.extend(fallback);
        cards
    }

    /// Where Settings points to the tray's settings on this page.
    pub(in crate::frontend) fn components_link(&self, cx: &mut Context<Self>) -> AnyElement {
        let open = self
            .btn(
                "open-components",
                label("components.tray.moved.open"),
                None,
                Tone::Plain,
            )
            .on_click(cx.listener(|this, _, window, cx| {
                this.act(Action::Page("components".into()), window, cx)
            }))
            .into_any_element();
        self.setting_text(
            "trayMoved",
            "ComponentsIcon",
            "components.tray.moved.title",
            "components.tray.moved.desc",
            vec![open],
            false,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::{COMPONENTS, METRIC_GROUPS};
    use crate::settings::Metric;

    #[test]
    fn the_metric_rows_offer_every_metric_once_in_order() {
        let offered = METRIC_GROUPS
            .iter()
            .flat_map(|(_, metrics)| metrics.iter().copied())
            .collect::<Vec<_>>();
        assert_eq!(offered, Metric::ALL);
    }

    #[test]
    fn the_tray_and_the_monitors_are_available_and_the_island_is_planned() {
        let keys = COMPONENTS.map(|component| (component.key, component.available));
        assert_eq!(
            keys,
            [
                ("tray", true),
                ("desktop", true),
                ("taskbar", true),
                ("island", false)
            ]
        );
    }
}
