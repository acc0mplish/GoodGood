//! Sustained resource threshold alerts: reads the values from each sample,
//! evaluates the configured rules, shows a toast and keeps an optional session
//! warning history. Thresholds and durations are set on the rules section of
//! the settings page.
use super::*;
use goodgood_core::alerts::{
    AlertEngine, AlertEvent, AlertMetric, AlertValues, AlertsSettings, NotificationConditions,
    NotificationKind, TemperatureSource, notification_plan,
};
use gpui_kit::component::dialog::Dialog;
use widgets::{Handler, Tone};

const HISTORY_LIMIT: usize = 200;
/// Deferred alerts keep at most this many merged entries; older ones give way.
const HELD_LIMIT: usize = 8;
/// A deferred alert older than this is dropped instead of shown late.
const HELD_TTL: Duration = Duration::from_secs(600);

#[derive(Clone, Debug, PartialEq)]
pub(in crate::frontend) struct HistoryEntry {
    pub at_ms: u64,
    pub metric: AlertMetric,
    pub threshold: f64,
    pub peak: f64,
    pub duration_secs: u64,
}

#[derive(Clone, Copy)]
enum Snooze {
    Until(Instant),
    Run,
}

#[derive(Clone, Debug)]
pub(in crate::frontend) struct HeldAlert {
    key: String,
    event: AlertEvent,
    device: Option<String>,
    queued_at: Instant,
}

pub(in crate::frontend) struct State {
    engine: AlertEngine,
    pub history: Vec<HistoryEntry>,
    snoozed: std::collections::HashMap<AlertMetric, Snooze>,
    held: Vec<HeldAlert>,
}

impl Default for State {
    fn default() -> Self {
        Self {
            engine: AlertEngine::new(&AlertsSettings::default()),
            history: Vec::new(),
            snoozed: std::collections::HashMap::new(),
            held: Vec::new(),
        }
    }
}

impl State {
    fn is_snoozed(&self, metric: AlertMetric, now: Instant) -> bool {
        match self.snoozed.get(&metric) {
            Some(Snooze::Run) => true,
            Some(Snooze::Until(until)) => *until > now,
            None => false,
        }
    }

    fn snooze(&mut self, metric: AlertMetric, duration: Option<Duration>) {
        let until = duration.map_or(Snooze::Run, |duration| {
            Snooze::Until(Instant::now() + duration)
        });
        self.snoozed.insert(metric, until);
    }

    fn retain_live(&mut self, now: Instant) {
        self.held
            .retain(|entry| now.duration_since(entry.queued_at) < HELD_TTL);
    }

    /// Queues an alert, merging a repeated alert for the same key into the
    /// newest one and keeping the queue bounded.
    fn hold(&mut self, key: String, event: AlertEvent, device: Option<String>, now: Instant) {
        self.retain_live(now);
        if let Some(existing) = self.held.iter_mut().find(|entry| entry.key == key) {
            existing.event = event;
            existing.device = device;
            existing.queued_at = now;
            return;
        }
        if self.held.len() >= HELD_LIMIT {
            self.held.remove(0);
        }
        self.held.push(HeldAlert {
            key,
            event,
            device,
            queued_at: now,
        });
    }

    fn take_ready(&mut self, now: Instant) -> Vec<HeldAlert> {
        self.retain_live(now);
        std::mem::take(&mut self.held)
    }
}

fn now_unix_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_millis() as u64)
}

fn local_minute_of_day(at_ms: u64) -> u16 {
    let Ok(utc) = time::OffsetDateTime::from_unix_timestamp((at_ms / 1000) as i64) else {
        return 0;
    };
    let local = time::UtcOffset::local_offset_at(utc)
        .map(|offset| utc.to_offset(offset))
        .unwrap_or(utc);
    u16::from(local.hour()) * 60 + u16::from(local.minute())
}

fn alert_message(event: &AlertEvent) -> (String, String) {
    let metric = event.metric;
    let name = label(&format!("shell.alerts.metrics.{}.name", metric.key()));
    let title = tr!("shell.alerts.toastTitle", metric = name);
    let text = tr!(
        "shell.alerts.toastBody",
        peak = format_value(metric, event.peak),
        threshold = format_value(metric, event.threshold),
        seconds = event.duration_secs
    );
    (title, text)
}

pub(super) fn format_value(metric: AlertMetric, value: f64) -> String {
    if metric.is_temperature() {
        crate::regional::number!("{value:.0} °C")
    } else if metric.is_rate() {
        crate::frontend::charts::byte_rate(value)
    } else {
        crate::regional::number!("{value:.0}%")
    }
}

pub(super) fn format_duration(seconds: u64) -> String {
    tr!("shell.alerts.seconds", seconds = seconds)
}

/// Threshold choices for a metric, keeping the configured value selectable.
pub(super) fn threshold_options(metric: AlertMetric, current: f64) -> (Vec<f64>, usize) {
    const MIB: f64 = 1024. * 1024.;
    let mut values: Vec<f64> = if metric.is_temperature() {
        vec![50., 55., 60., 65., 70., 75., 80., 85., 90., 95., 100.]
    } else if metric.is_rate() {
        vec![
            1. * MIB,
            10. * MIB,
            50. * MIB,
            100. * MIB,
            250. * MIB,
            500. * MIB,
            1024. * MIB,
            2048. * MIB,
        ]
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

fn alert_values(snapshot: &Value, temperature_source: TemperatureSource) -> AlertValues {
    let sys = &snapshot["system"];
    let hw = &snapshot["hardware"];
    let total = number(sys, "memTotal");
    let used = sys["memUsed"].as_f64();
    let gpu = super::monitors::main_gpu(hw);
    let nics = values(&hw["nics"]);
    AlertValues {
        cpu_usage: sys["cpu"].as_f64(),
        memory_usage: (total > 0.)
            .then(|| used.map(|used| used / total * 100.))
            .flatten(),
        cpu_temperature: model::cpu_temperature_for(hw, temperature_source),
        gpu_usage: gpu.and_then(|gpu| gpu["util"].as_f64()),
        gpu_temperature: gpu.and_then(|gpu| gpu["temperature"].as_f64()),
        disk_usage: model::disk_rate(values(&hw["disks"])),
        disk_temperature: values(&hw["disks"])
            .iter()
            .filter_map(|disk| disk["temperature"].as_f64())
            .filter(|temperature| *temperature > 0.)
            .reduce(f64::max),
        network_usage: (!nics.is_empty()).then(|| {
            nics.iter()
                .map(|nic| number(nic, "rx") + number(nic, "tx"))
                .sum()
        }),
    }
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
        AlertMetric::DiskUsage | AlertMetric::DiskTemperature => {
            let disk = if metric == AlertMetric::DiskTemperature {
                values(&hw["disks"])
                    .iter()
                    .filter(|disk| disk["temperature"].as_f64().is_some_and(|t| t > 0.))
                    .max_by(|a, b| number(a, "temperature").total_cmp(&number(b, "temperature")))?
            } else {
                values(&hw["disks"]).iter().max_by(|a, b| {
                    (number(a, "read") + number(a, "write"))
                        .total_cmp(&(number(b, "read") + number(b, "write")))
                })?
            };
            let index = &disk["info"]["index"];
            let index = index
                .as_u64()
                .map(|value| value.to_string())
                .or_else(|| index.as_str().map(str::to_owned))?;
            (!index.is_empty()).then(|| format!("disk:{index}"))
        }
        AlertMetric::NetworkUsage => {
            let nic = values(&hw["nics"]).iter().max_by(|a, b| {
                (number(a, "rx") + number(a, "tx")).total_cmp(&(number(b, "rx") + number(b, "tx")))
            })?;
            let id = text(&nic["info"], "id");
            (!id.is_empty()).then(|| format!("nic:{id}"))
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

/// The process using the most of the resource an alert fired for.
fn top_process(metric: AlertMetric, snapshot: &Value) -> Option<(String, Value)> {
    let value_of = |process: &Value| -> f64 {
        match metric {
            AlertMetric::CpuUsage | AlertMetric::CpuTemperature => number(process, "cpu"),
            AlertMetric::MemoryUsage => {
                number(process, "privateWs").max(number(process, "workingSet"))
            }
            AlertMetric::GpuUsage | AlertMetric::GpuTemperature => number(process, "gpu"),
            AlertMetric::DiskUsage | AlertMetric::DiskTemperature => {
                number(process, "diskRead") + number(process, "diskWrite")
            }
            AlertMetric::NetworkUsage => {
                number(process, "netReceived") + number(process, "netSent")
            }
        }
    };
    let process = values(&snapshot["processes"])
        .iter()
        .filter(|process| number(process, "pid") > 0.)
        .filter(|process| value_of(process) > 0.)
        .max_by(|a, b| value_of(a).total_cmp(&value_of(b)))?;
    let name = text(process, "name").to_owned();
    (!name.is_empty()).then(|| {
        (
            name.clone(),
            json!({
                "pid": process["pid"],
                "createTime": process["createTime"],
                "name": name
            }),
        )
    })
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
            desktop.history_selection = None;
            desktop.act(Action::Page("history".into()), window, cx);
        },
    )
}

impl Desktop {
    pub(in crate::frontend) fn alerts_settings(&self) -> AlertsSettings {
        let mut alerts = self
            .data
            .get("settings")
            .and_then(|settings| settings.get("alerts"))
            .cloned()
            .map(AlertsSettings::from_value)
            .unwrap_or_default();
        self.thresholds().apply_to_alerts(&mut alerts);
        alerts
    }

    /// The quiet-hours and full-screen conditions applying to a notification
    /// shown right now. Full-screen detection runs only when holding is on.
    pub(in crate::frontend) fn notification_conditions(
        &self,
        settings: &AlertsSettings,
    ) -> NotificationConditions {
        NotificationConditions {
            quiet: settings
                .quiet_hours
                .active_at_minute(local_minute_of_day(now_unix_ms())),
            fullscreen: settings.hold_fullscreen && crate::shell::desk::foreground_fullscreen(),
        }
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
            self.alerts.snoozed.clear();
            self.alerts.held.clear();
            return;
        }
        // Deliver anything queued while quiet hours or a full-screen app
        // were active as soon as those conditions have ended.
        self.tick_held_alerts(window, cx);
        let values = alert_values(&self.snapshot, settings.temperature_source);
        let now = Instant::now();
        let events = self
            .alerts
            .engine
            .evaluate(now, now_unix_ms(), &values)
            .into_iter()
            .filter(|event| !self.alerts.is_snoozed(event.metric, now))
            .collect::<Vec<_>>();
        if events.is_empty() {
            return;
        }
        let visible = self.main_window_visible();
        let conditions = self.notification_conditions(&settings);
        let duration = settings.display_duration.millis();
        let mut sound = false;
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
            let plan = notification_plan(NotificationKind::ResourceAlert, &settings, conditions);
            let device = performance_device(event.metric, &self.snapshot);
            if plan.hold {
                self.alerts
                    .hold(format!("alert:{}", event.metric.key()), event, device, now);
                continue;
            }
            if !plan.show {
                continue;
            }
            sound |= plan.sound;
            if visible {
                self.alert_toast(&event, duration, window, cx);
            } else {
                self.alert_balloon(&event, device, duration);
            }
        }
        if sound {
            crate::shell::play_notification_sound();
        }
        let owner = cx.entity_id();
        window.defer(cx, move |_, cx| cx.notify(owner));
    }

    /// Delivers alerts held through quiet hours or a full-screen app once
    /// both have ended. Returns whether any notification was shown.
    pub(in crate::frontend) fn tick_held_alerts(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.alerts.held.is_empty() {
            return false;
        }
        let settings = self.alerts_settings();
        if !settings.enabled {
            self.alerts.held.clear();
            return false;
        }
        let conditions = self.notification_conditions(&settings);
        if conditions.quiet || (settings.hold_fullscreen && conditions.fullscreen) {
            return false;
        }
        let now = Instant::now();
        let entries = self.alerts.take_ready(now);
        if entries.is_empty() {
            return false;
        }
        let visible = self.main_window_visible();
        let duration = settings.display_duration.millis();
        let sound = settings.sound && !conditions.quiet;
        let mut shown = false;
        for entry in entries {
            if self.alerts.is_snoozed(entry.event.metric, now) {
                continue;
            }
            if visible {
                self.alert_toast(&entry.event, duration, window, cx);
            } else {
                self.alert_balloon(&entry.event, entry.device, duration);
            }
            shown = true;
        }
        if shown && sound {
            crate::shell::play_notification_sound();
        }
        shown
    }

    fn alert_balloon(&self, event: &AlertEvent, device: Option<String>, duration_ms: u64) {
        let (title, body) = alert_message(event);
        crate::shell::notify_alert(&self.host, &title, &body, device, duration_ms);
    }

    /// Navigates to the performance view that matches a clicked alert balloon.
    pub(in crate::frontend) fn open_alert_notice(
        &mut self,
        value: &Value,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(device) = value
            .get("device")
            .and_then(Value::as_str)
            .filter(|device| !device.is_empty())
        {
            self.act(Action::Device(device.to_owned()), window, cx);
        } else {
            self.act(Action::Page("performance".into()), window, cx);
        }
    }

    fn alert_toast(
        &mut self,
        event: &AlertEvent,
        duration_ms: u64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let metric = event.metric;
        let (title, text) = alert_message(event);
        let device = performance_device(metric, &self.snapshot);
        let top = top_process(metric, &self.snapshot);
        let mut actions: Vec<(String, Handler)> = vec![
            (
                label("shell.alerts.viewPerformance"),
                performance_handler(metric, device.clone()),
            ),
            (
                label("shell.alerts.viewHistory"),
                history_handler(event.at_ms),
            ),
        ];
        if let Some((process_name, member)) = top {
            let kill_name = process_name.clone();
            let kill_member = member.clone();
            actions.push((
                tr!("shell.alerts.killTop", name = process_name.clone()),
                Rc::new(
                    move |this: &mut Desktop, window: &mut Window, cx: &mut Context<Desktop>| {
                        let args = json!({
                            "members": [kill_member.clone()],
                            "name": kill_name.clone()
                        });
                        this.process_batch("end", &args, window, cx);
                    },
                ),
            ));
            let rule_name = process_name;
            actions.push((
                tr!("shell.alerts.addRule", name = rule_name.clone()),
                Rc::new(
                    move |this: &mut Desktop, window: &mut Window, cx: &mut Context<Desktop>| {
                        this.add_rule_for(&rule_name, window, cx);
                    },
                ),
            ));
        }
        actions.push((
            label("shell.alerts.snoozeHour"),
            Rc::new(
                move |this: &mut Desktop, _: &mut Window, cx: &mut Context<Desktop>| {
                    this.alerts.snooze(metric, Some(Duration::from_secs(3600)));
                    cx.notify();
                },
            ),
        ));
        actions.push((
            label("shell.alerts.snoozeRun"),
            Rc::new(
                move |this: &mut Desktop, _: &mut Window, cx: &mut Context<Desktop>| {
                    this.alerts.snooze(metric, None);
                    cx.notify();
                },
            ),
        ));
        self.toast_clickable(
            widgets::ToastKind::Error,
            Some(title),
            text,
            duration_ms,
            actions,
            performance_handler(metric, device),
        );
        window.refresh();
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
    use super::{
        HELD_LIMIT, HELD_TTL, State, duration_options, format_duration, format_value,
        threshold_options, top_process,
    };
    use goodgood_core::alerts::AlertEvent;
    use goodgood_core::alerts::AlertMetric;
    use serde_json::json;
    use std::time::{Duration, Instant};

    #[test]
    fn snoozing_quiets_a_metric_for_an_hour_or_the_whole_run() {
        let mut state = State::default();
        let now = Instant::now();
        state.snooze(AlertMetric::CpuUsage, Some(Duration::from_secs(3600)));
        assert!(state.is_snoozed(AlertMetric::CpuUsage, now));
        assert!(!state.is_snoozed(AlertMetric::GpuUsage, now));
        assert!(!state.is_snoozed(AlertMetric::CpuUsage, now + Duration::from_secs(3601)));
        state.snooze(AlertMetric::GpuUsage, None);
        assert!(state.is_snoozed(AlertMetric::GpuUsage, now + Duration::from_secs(86_400)));
    }

    #[test]
    fn the_top_process_for_an_alert_follows_the_alerted_resource() {
        let snapshot = json!({
            "processes": [
                {"pid": 1, "createTime": 10, "name": "busy.exe", "cpu": 80, "privateWs": 100},
                {"pid": 2, "createTime": 20, "name": "hog.exe", "cpu": 10, "privateWs": 900}
            ]
        });
        let (name, member) = top_process(AlertMetric::CpuUsage, &snapshot).unwrap();
        assert_eq!(name, "busy.exe");
        assert_eq!(member["pid"], 1);
        let (name, member) = top_process(AlertMetric::MemoryUsage, &snapshot).unwrap();
        assert_eq!(name, "hog.exe");
        assert_eq!(member["pid"], 2);
        assert!(top_process(AlertMetric::NetworkUsage, &snapshot).is_none());
    }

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

    fn event(metric: AlertMetric, at_ms: u64) -> AlertEvent {
        AlertEvent {
            metric,
            threshold: 80.,
            peak: 90.,
            duration_secs: 10,
            at_ms,
        }
    }

    #[test]
    fn held_alerts_merge_repeated_ones_and_cap_the_queue() {
        let mut state = State::default();
        let now = Instant::now();
        state.hold(
            "alert:cpuUsage".into(),
            event(AlertMetric::CpuUsage, 1),
            None,
            now,
        );
        state.hold(
            "alert:cpuUsage".into(),
            event(AlertMetric::CpuUsage, 2),
            None,
            now + Duration::from_secs(5),
        );
        assert_eq!(state.held.len(), 1);
        assert_eq!(state.held[0].event.at_ms, 2);

        for index in 0..HELD_LIMIT + 3 {
            let metric = if index % 2 == 0 {
                AlertMetric::CpuUsage
            } else {
                AlertMetric::MemoryUsage
            };
            state.hold(
                format!("alert:{index}"),
                event(metric, index as u64),
                None,
                now + Duration::from_secs(index as u64),
            );
        }
        assert_eq!(state.held.len(), HELD_LIMIT);
        let ready = state.take_ready(now + Duration::from_secs(20));
        assert_eq!(ready.len(), HELD_LIMIT);
        assert!(state.held.is_empty());
    }

    #[test]
    fn held_alerts_expire_instead_of_arriving_late() {
        let mut state = State::default();
        let now = Instant::now();
        state.hold("old".into(), event(AlertMetric::CpuUsage, 1), None, now);
        state.hold(
            "new".into(),
            event(AlertMetric::GpuUsage, 2),
            None,
            now + HELD_TTL,
        );
        let ready = state.take_ready(now + HELD_TTL);
        assert_eq!(ready.len(), 1);
        assert_eq!(ready[0].key, "new");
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
