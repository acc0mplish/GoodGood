//! Overview: the machine's state in one screen — the live readings, recent
//! warnings, the processes using the most CPU, and ways into the full pages.
use super::*;
use crate::frontend::alerts::{format_duration, format_value};
use crate::frontend::monitors;
use crate::frontend::theme::tabular;
use crate::frontend::widgets::Tone;
use crate::settings::{Metric, Reading};

/// The metrics the summary lists, in order: the system's main figures and the
/// battery when there is one.
fn summary_readings() -> Vec<Reading> {
    [
        Metric::Cpu,
        Metric::MemoryUsed,
        Metric::Gpu,
        Metric::Disk,
        Metric::Network,
        Metric::CpuTemperature,
        Metric::GpuTemperature,
        Metric::Battery,
    ]
    .into_iter()
    .map(Reading::from)
    .collect()
}

/// The processes with the highest CPU use at this sample, at most `limit`.
fn top_processes(snapshot: &Value, limit: usize) -> Vec<Value> {
    let mut processes: Vec<Value> = values(&snapshot["processes"])
        .iter()
        .filter(|process| number(process, "pid") > 0. && !text(process, "name").is_empty())
        .cloned()
        .collect();
    processes.sort_by(|a, b| {
        number(b, "cpu")
            .total_cmp(&number(a, "cpu"))
            .then_with(|| collation::compare(text(a, "name"), text(b, "name")))
    });
    processes.truncate(limit);
    processes
}

/// A page the overview links to, with the icon it uses in the navigation.
fn shortcut(page: &str) -> Option<(&'static str, &'static str)> {
    match page {
        "performance" => Some(("performance", "PulseIcon")),
        "history" => Some(("history", "HistoryIcon")),
        "audit" => Some(("audit", "ShieldCheckIcon")),
        _ => None,
    }
}

impl Desktop {
    pub(in crate::frontend) fn overview_page(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let p = self.palette;
        let scroll = window
            .use_keyed_state("overview-scroll", cx, |_, _| ScrollHandle::new())
            .read(cx)
            .clone();
        let bits = self.prefs.get::<String>("netUnit", "bytes".into()) == "bits";

        let gauges = monitors::gauges(&self.snapshot, &summary_readings(), bits);
        let mut cards = div().flex().flex_wrap().gap(px(10.));
        for (index, gauge) in gauges.into_iter().enumerate() {
            let target = if gauge.reading.metric == Metric::Network {
                "network"
            } else {
                "performance"
            };
            let value = gauge
                .parts
                .iter()
                .map(|part| {
                    if part.mark.is_empty() {
                        part.text.clone()
                    } else {
                        format!("{} {}", part.mark, part.text)
                    }
                })
                .collect::<Vec<_>>()
                .join("  ");
            let color = if gauge.high {
                p.heat
            } else {
                monitors::metric_color(gauge.reading.metric, p)
            };
            let fraction = gauge.fraction.unwrap_or(0.).clamp(0., 1.) as f32;
            let bar = gauge.bar.then(|| {
                div()
                    .h(px(6.))
                    .w_full()
                    .mt(px(8.))
                    .rounded(px(3.))
                    .bg(p.control)
                    .child(
                        div()
                            .h_full()
                            .w(relative(fraction))
                            .rounded(px(3.))
                            .bg(color),
                    )
            });
            cards = cards.child(
                div()
                    .id(("overview-metric", index))
                    .flex()
                    .flex_col()
                    .min_w(px(180.))
                    .flex_1()
                    .p(px(12.))
                    .rounded(px(8.))
                    .border_1()
                    .border_color(p.stroke)
                    .bg(p.layer)
                    .cursor_pointer()
                    .hover(move |s| s.bg(p.hover))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.act(Action::Page(target.into()), window, cx);
                    }))
                    .child(
                        div()
                            .text_size(theme::font(12.))
                            .text_color(p.muted)
                            .truncate()
                            .child(gauge.name.clone()),
                    )
                    .child(
                        div()
                            .mt(px(4.))
                            .text_size(theme::font(22.))
                            .font_weight(theme::LABEL_WEIGHT)
                            .font_features(tabular())
                            .text_color(if gauge.high { p.heat } else { p.ink })
                            .truncate()
                            .child(value),
                    )
                    .children(bar),
            );
        }

        let alert_body = {
            let mut rows = div().flex().flex_col().gap(px(2.));
            if self.alerts.history.is_empty() {
                rows = rows.child(
                    div()
                        .py(px(8.))
                        .text_size(theme::font(12.))
                        .text_color(p.muted)
                        .child(label("overview.alerts.empty")),
                );
            } else {
                for entry in self.alerts.history.iter().rev().take(5) {
                    rows = rows.child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(10.))
                            .py(px(4.))
                            .text_size(theme::font(12.))
                            .child(
                                div()
                                    .w(px(150.))
                                    .text_color(p.muted)
                                    .truncate()
                                    .child(date_time(entry.at_ms as f64)),
                            )
                            .child(div().flex_1().min_w_0().truncate().child(label(&format!(
                                "shell.alerts.metrics.{}.name",
                                entry.metric.key()
                            ))))
                            .child(
                                div()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(format_value(entry.metric, entry.peak)),
                            )
                            .child(
                                div()
                                    .text_color(p.muted)
                                    .child(format_duration(entry.duration_secs)),
                            ),
                    );
                }
            }
            rows
        };

        let mut processes = div().flex().flex_col().gap(px(2.));
        let top = top_processes(&self.snapshot, 5);
        if top.is_empty() {
            processes = processes.child(
                div()
                    .py(px(8.))
                    .text_size(theme::font(12.))
                    .text_color(p.muted)
                    .child(label("overview.processes.empty")),
            );
        }
        for (index, process) in top.iter().enumerate() {
            let key = model::identity(process);
            let name = model::title(process);
            processes = processes.child(
                div()
                    .id(("overview-process", index))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .py(px(4.))
                    .px(px(4.))
                    .rounded(px(4.))
                    .cursor_pointer()
                    .hover(move |s| s.bg(p.hover))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.act(Action::Page("processes".into()), window, cx);
                        this.act(Action::Select(key.clone()), window, cx);
                    }))
                    .child(self.process_icon(Some(process), 16., cx))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_size(theme::font(12.))
                            .truncate()
                            .child(name),
                    )
                    .child(
                        div()
                            .w(px(64.))
                            .text_right()
                            .text_size(theme::font(12.))
                            .child(theme::cpu(number(process, "cpu"))),
                    )
                    .child(
                        div()
                            .w(px(80.))
                            .text_right()
                            .text_size(theme::font(12.))
                            .text_color(p.muted)
                            .child(theme::memory(number(process, "privateWs"))),
                    ),
            );
        }

        let mut shortcuts = div().flex().flex_wrap().gap(px(8.));
        for page in ["performance", "history", "audit"] {
            if page == "audit" && !self.optional_pages().shows(page) {
                continue;
            }
            let Some((id, glyph)) = shortcut(page) else {
                continue;
            };
            shortcuts = shortcuts.child(
                self.btn(
                    format!("overview-goto-{id}"),
                    label(&format!("shell.page.{id}")),
                    Some(glyph),
                    Tone::Plain,
                )
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.act(Action::Page(id.into()), window, cx);
                })),
            );
        }

        let card = |title: String, body: AnyElement, trailing: Option<AnyElement>| {
            div()
                .flex()
                .flex_col()
                .gap(px(8.))
                .p(px(12.))
                .rounded(px(8.))
                .border_1()
                .border_color(p.stroke)
                .bg(p.layer)
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(8.))
                        .child(
                            div()
                                .text_size(theme::font(13.))
                                .font_weight(theme::LABEL_WEIGHT)
                                .child(title),
                        )
                        .children(trailing),
                )
                .child(body)
        };

        let alerts_trailing = self
            .btn_small(
                "overview-alerts-all",
                label("overview.alerts.all"),
                None,
                Tone::Plain,
            )
            .on_click(cx.listener(|this, _, window, cx| {
                this.open_dialog("alertHistory", json!({}), window, cx)
            }));

        let content = div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .pt(px(12.))
            .pb(px(24.))
            .child(cards)
            .child(card(
                label("overview.alerts.title"),
                alert_body.into_any_element(),
                Some(alerts_trailing.into_any_element()),
            ))
            .child(card(
                label("overview.processes.title"),
                processes.into_any_element(),
                None,
            ))
            .child(card(
                label("overview.shortcuts.title"),
                shortcuts.into_any_element(),
                None,
            ));

        div()
            .size_full()
            .min_h_0()
            .px(px(12.))
            .child(
                div()
                    .id("overview-content")
                    .size_full()
                    .overflow_y_scroll()
                    .track_scroll(&scroll)
                    .pr(px(scrollbar::SIZE))
                    .child(content)
                    .child(scrollbar::scrollbar("overview-scrollbar", &scroll, p.dark)),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::{shortcut, summary_readings, top_processes};
    use crate::settings::Metric;
    use serde_json::json;

    #[test]
    fn the_summary_lists_the_main_figures_and_temperature() {
        let metrics: Vec<Metric> = summary_readings().into_iter().map(|r| r.metric).collect();
        assert_eq!(
            metrics,
            vec![
                Metric::Cpu,
                Metric::MemoryUsed,
                Metric::Gpu,
                Metric::Disk,
                Metric::Network,
                Metric::CpuTemperature,
                Metric::GpuTemperature,
                Metric::Battery
            ]
        );
    }

    #[test]
    fn top_processes_sort_by_cpu_and_skip_invalid_entries() {
        let snapshot = json!({"processes": [
            {"pid": 4, "name": "System", "cpu": 0.5, "privateWs": 1.0},
            {"pid": 0, "name": "System Idle Process", "cpu": 100.0, "privateWs": 1.0},
            {"pid": 10, "name": "low", "cpu": 1.0, "privateWs": 10.0},
            {"pid": 11, "name": "high", "cpu": 42.0, "privateWs": 20.0},
            {"pid": 12, "name": "", "cpu": 50.0, "privateWs": 30.0},
            {"pid": 13, "name": "mid", "cpu": 7.0, "privateWs": 40.0}
        ]});
        let sorted = top_processes(&snapshot, 2);
        let pids: Vec<u64> = sorted.iter().map(|p| p["pid"].as_u64().unwrap()).collect();
        assert_eq!(pids, vec![11, 13]);
        assert!(top_processes(&json!({"processes": []}), 5).is_empty());
    }

    #[test]
    fn shortcuts_name_pages_and_their_icons() {
        assert_eq!(shortcut("performance"), Some(("performance", "PulseIcon")));
        assert_eq!(shortcut("history"), Some(("history", "HistoryIcon")));
        assert_eq!(shortcut("audit"), Some(("audit", "ShieldCheckIcon")));
        assert_eq!(shortcut("settings"), None);
    }
}
