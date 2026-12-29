//! Sustained resource threshold alerts: reads the values from each sample,
//! evaluates the configured rules, shows a toast and keeps an optional session
//! warning history. Thresholds and durations are set on the rules section of
//! the settings page.
use super::*;
use goodgood_core::alerts::{AlertEngine, AlertEvent, AlertMetric, AlertValues, AlertsSettings};
use gpui_kit::component::dialog::Dialog;
use widgets::{Handler, Tone};

const HISTORY_LIMIT: usize = 200;

#[derive(Clone, Debug, PartialEq)]
pub(in crate::frontend) struct HistoryEntry {
    pub at_ms: u64,
    pub metric: AlertMetric,
    pub threshold: f64,
    pub peak: f64,
    pub duration_secs: u64,
}

pub(in crate::frontend) struct State {
    engine: AlertEngine,
    pub history: Vec<HistoryEntry>,
}

impl Default for State {
    fn default() -> Self {
        Self {
            engine: AlertEngine::new(&AlertsSettings::default()),
            history: Vec::new(),
        }
    }
}

fn now_unix_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_millis() as u64)
}

pub(super) fn format_value(metric: AlertMetric, value: f64) -> String {
    if metric.is_temperature() {
        crate::regional::number!("{value:.0} °C")
    } else {
        crate::regional::number!("{value:.0}%")
    }
}

pub(super) fn format_duration(seconds: u64) -> String {
    tr!("shell.alerts.seconds", seconds = seconds)
}

/// Threshold choices for a metric, keeping the configured value selectable.
pub(super) fn threshold_options(metric: AlertMetric, current: f64) -> (Vec<f64>, usize) {
    let mut values: Vec<f64> = if metric.is_temperature() {
        vec![50., 55., 60., 65., 70., 75., 80., 85., 90., 95., 100.]
    } else {
        vec![50., 60., 70., 75., 80., 85., 90., 95., 100.]
    };
    if current.is_finite() && !values.iter().any(|value| (*value - current).abs() < 0.001) {
        values.push(current);
        values.sort_by(f64::total_cmp);
    }
    let selected = values
        .iter()
        .position(|value| (*value - current).abs() < 0.001)
        .unwrap_or(0);
    (values, selected)
}

pub(super) fn duration_options(current: u64) -> (Vec<u64>, usize) {
    let mut values = vec![3, 5, 10, 30, 60, 120, 300];
    if !values.contains(&current) {
        values.push(current);
        values.sort_unstable();
    }
    let selected = values
        .iter()
        .position(|seconds| *seconds == current)
        .unwrap_or(0);
    (values, selected)
}

fn alert_values(snapshot: &Value) -> AlertValues {
    let sys = &snapshot["system"];
    let hw = &snapshot["hardware"];
    let mut readings = AlertValues::default();
    readings.cpu_usage = sys["cpu"].as_f64();
    let total = number(sys, "memTotal");
    let used = sys["memUsed"].as_f64();
    readings.memory_usage = (total > 0.)
        .then(|| used.map(|used| used / total * 100.))
        .flatten();
    readings.cpu_temperature = model::cpu_temperature(hw);
    let gpu = super::monitors::main_gpu(hw);
    readings.gpu_usage = gpu.and_then(|gpu| gpu["util"].as_f64());
    readings.gpu_temperature = gpu.and_then(|gpu| gpu["temperature"].as_f64());
    readings.disk_temperature = values(&hw["disks"])
        .iter()
        .filter_map(|disk| disk["temperature"].as_f64())
        .filter(|temperature| *temperature > 0.)
        .reduce(f64::max);
    readings
}

fn performance_device(metric: AlertMetric, snapshot: &Value) -> Option<String> {
    let hw = &snapshot["hardware"];
    match metric {
        AlertMetric::CpuUsage | AlertMetric::CpuTemperature => Some("cpu".into()),
        AlertMetric::MemoryUsage => Some("memory".into()),
        AlertMetric::GpuUsage | AlertMetric::GpuTemperature => {
            let id = super::monitors::main_gpu(hw).and_then(|gpu| gpu["info"]["id"].as_str())?;
            (!id.is_empty()).then(|| format!("gpu:{id}"))
        }
        AlertMetric::DiskTemperature => {
            let disk = values(&hw["disks"])
                .into_iter()
                .filter(|disk| disk["temperature"].as_f64().is_some_and(|t| t > 0.))
                .max_by(|a, b| number(a, "temperature").total_cmp(&number(b, "temperature")))?;
            let index = &disk["info"]["index"];
            let index = index
                .as_u64()
                .map(|value| value.to_string())
                .or_else(|| index.as_str().map(str::to_owned))?;
            (!index.is_empty()).then(|| format!("disk:{index}"))
        }
    }
}

fn performance_handler(metric: AlertMetric, device: Option<String>) -> Handler {
    let _ = metric;
    Rc::new(
        move |desktop: &mut Desktop, window: &mut Window, cx: &mut Context<Desktop>| match &device {
            Some(device) => desktop.act(Action::Device(device.clone()), window, cx),
            None => desktop.act(Action::Page("performance".into()), window, cx),
        },
    )
}

fn history_handler(at_ms: u64) -> Handler {
    Rc::new(
        move |desktop: &mut Desktop, window: &mut Window, cx: &mut Context<Desktop>| {
            let age = now_unix_ms().saturating_sub(at_ms);
            desktop.history_range = match age {
                0..=3_600_000 => "1h",
                3_600_001..=21_600_000 => "6h",
                21_600_001..=86_400_000 => "24h",
                _ => "7d",
            }
            .into();
            desktop.history_cursor = Some(at_ms as i64);
            desktop.act(Action::Page("history".into()), window, cx);
        },
    )
}

impl Desktop {
    pub(in crate::frontend) fn alerts_settings(&self) -> AlertsSettings {
        self.data
            .get("settings")
            .and_then(|settings| settings.get("alerts"))
            .cloned()
            .map(AlertsSettings::from_value)
            .unwrap_or_default()
    }

    /// Evaluates the alert rules for the sample just accepted and shows the
    /// warnings that fired.
    pub(in crate::frontend) fn evaluate_alerts(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.snapshot.is_null() {
            return;
        }
        let settings = self.alerts_settings();
        self.alerts.engine.set_settings(&settings);
        if !settings.enabled {
            return;
        }
        let values = alert_values(&self.snapshot);
        let events = self
            .alerts
            .engine
            .evaluate(Instant::now(), now_unix_ms(), &values);
        if events.is_empty() {
            return;
        }
        for event in events {
            if settings.history {
                self.alerts.history.push(HistoryEntry {
                    at_ms: event.at_ms,
                    metric: event.metric,
                    threshold: event.threshold,
                    peak: event.peak,
                    duration_secs: event.duration_secs,
                });
                if self.alerts.history.len() > HISTORY_LIMIT {
                    let excess = self.alerts.history.len() - HISTORY_LIMIT;
                    self.alerts.history.drain(..excess);
                }
            }
            self.alert_toast(&event, window, cx);
        }
        let owner = cx.entity_id();
        window.defer(cx, move |_, cx| cx.notify(owner));
    }

    fn alert_toast(&mut self, event: &AlertEvent, _window: &mut Window, cx: &mut Context<Self>) {
        let metric = event.metric;
        let name = label(&format!("shell.alerts.metrics.{}.name", metric.key()));
        let title = tr!("shell.alerts.toastTitle", metric = name);
        let text = tr!(
            "shell.alerts.toastBody",
            peak = format_value(metric, event.peak),
            threshold = format_value(metric, event.threshold),
            seconds = event.duration_secs
        );
        let device = performance_device(metric, &self.snapshot);
        let actions = vec![
            (
                label("shell.alerts.viewPerformance"),
                performance_handler(metric, device.clone()),
            ),
            (
                label("shell.alerts.viewHistory"),
                history_handler(event.at_ms),
            ),
        ];
        self.toast_clickable(
            widgets::ToastKind::Error,
            Some(title),
            text,
            12000,
            actions,
            performance_handler(metric, device),
        );
        cx.notify();
    }

    pub(in crate::frontend) fn alert_history_dialog(
        &mut self,
        dialog: Dialog,
        id: u64,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Dialog {
        let p = self.palette;
        let settings = self.alerts_settings();
        let rows = if self.alerts.history.is_empty() {
            div()
                .flex()
                .items_center()
                .justify_center()
                .h(px(110.))
                .text_size(theme::font(13.))
                .text_color(p.muted)
                .child(label(if settings.history {
                    "shell.alerts.historyEmpty"
                } else {
                    "shell.alerts.historyOff"
                }))
                .into_any_element()
        } else {
            let header = div()
                .flex()
                .items_center()
                .gap(px(12.))
                .px(px(10.))
                .pb(px(6.))
                .border_b_1()
                .border_color(p.stroke)
                .text_size(theme::font(11.))
                .text_color(p.muted)
                .child(div().w(px(170.)).child(label("shell.alerts.columns.time")))
                .child(div().flex_1().child(label("shell.alerts.columns.metric")))
                .child(div().w(px(90.)).child(label("shell.alerts.columns.peak")))
                .child(
                    div()
                        .w(px(90.))
                        .child(label("shell.alerts.columns.threshold")),
                )
                .child(
                    div()
                        .w(px(90.))
                        .child(label("shell.alerts.columns.duration")),
                );
            let lines = self
                .alerts
                .history
                .iter()
                .rev()
                .map(|entry| {
                    div()
                        .flex()
                        .items_center()
                        .gap(px(12.))
                        .px(px(10.))
                        .py(px(7.))
                        .rounded(px(4.))
                        .hover(move |s| s.bg(p.hover))
                        .text_size(theme::font(12.))
                        .child(
                            div()
                                .w(px(170.))
                                .text_color(p.muted)
                                .child(super::pages::date_time(entry.at_ms as f64)),
                        )
                        .child(div().flex_1().min_w_0().truncate().child(label(&format!(
                            "shell.alerts.metrics.{}.name",
                            entry.metric.key()
                        ))))
                        .child(
                            div()
                                .w(px(90.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(format_value(entry.metric, entry.peak)),
                        )
                        .child(
                            div()
                                .w(px(90.))
                                .text_color(p.muted)
                                .child(format_value(entry.metric, entry.threshold)),
                        )
                        .child(
                            div()
                                .w(px(90.))
                                .text_color(p.muted)
                                .child(format_duration(entry.duration_secs)),
                        )
                        .into_any_element()
                })
                .collect::<Vec<_>>();
            div()
                .flex()
                .flex_col()
                .child(header)
                .child(
                    div()
                        .id(("alert-history-list", id))
                        .flex()
                        .flex_col()
                        .max_h(px(380.))
                        .overflow_y_scroll()
                        .mt(px(2.))
                        .children(lines),
                )
                .into_any_element()
        };
        let content = div()
            .flex()
            .flex_col()
            .gap(px(10.))
            .pt(px(20.))
            .px(px(22.))
            .pb(px(16.))
            .child(self.dialog_title(label("shell.alerts.historyTitle"), cx))
            .child(
                div()
                    .text_size(theme::font(12.))
                    .text_color(p.muted)
                    .child(label("shell.alerts.historyDesc")),
            )
            .child(rows);
        dialog.child(self.dialog_body(id).child(content)).footer(
            self.measure(id, 1).child(
                self.dialog_footer().child(
                    self.btn(
                        format!("modal-{id}-close"),
                        label("common.close"),
                        None,
                        Tone::Plain,
                    )
                    .min_w(px(96.))
                    .track_focus(&self.primary_focus(id, cx))
                    .on_click(cx.listener(|this, _, window, cx| this.close_overlay(window, cx))),
                ),
            ),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::{duration_options, format_duration, format_value, threshold_options};
    use goodgood_core::alerts::AlertMetric;

    #[test]
    fn threshold_choices_are_per_unit_and_keep_a_custom_value() {
        let (values, selected) = threshold_options(AlertMetric::CpuUsage, 90.);
        assert_eq!(values[selected], 90.);
        assert!(values.iter().all(|value| *value <= 100.));
        let (values, selected) = threshold_options(AlertMetric::CpuTemperature, 72.5);
        assert_eq!(values[selected], 72.5);
        assert!(values.contains(&85.));
        assert_eq!(threshold_options(AlertMetric::DiskTemperature, 60.).1, 2);
    }

    #[test]
    fn duration_choices_keep_custom_values_in_order() {
        let (values, selected) = duration_options(10);
        assert_eq!(values[selected], 10);
        assert_eq!(values, [3, 5, 10, 30, 60, 120, 300]);
        let (values, selected) = duration_options(45);
        assert_eq!(values[selected], 45);
        assert!(values.windows(2).all(|pair| pair[0] < pair[1]));
    }

    #[test]
    fn values_are_formatted_with_their_units() {
        crate::catalog::register();
        assert!(format_value(AlertMetric::CpuUsage, 92.4).contains('%'));
        assert!(format_value(AlertMetric::CpuUsage, 92.4).contains("92"));
        assert!(format_value(AlertMetric::GpuTemperature, 88.6).contains('°'));
        assert!(format_value(AlertMetric::GpuTemperature, 88.6).contains("89"));
        assert!(format_duration(10).contains("10"));
    }
}
