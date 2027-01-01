//! Sustained resource threshold alerts: a condition must stay above its
//! threshold for a minimum duration before it fires, and repeated alerts for
//! the same metric are held back for a cooldown.
use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AlertMetric {
    CpuUsage,
    CpuTemperature,
    MemoryUsage,
    GpuUsage,
    GpuTemperature,
    DiskUsage,
    DiskTemperature,
    NetworkUsage,
}

/// The usage alert rules whose danger limit is the shared usage threshold.
pub const fn usage_bindings() -> [(AlertMetric, crate::thresholds::UsageResource); 5] {
    [
        (AlertMetric::CpuUsage, crate::thresholds::UsageResource::Cpu),
        (AlertMetric::GpuUsage, crate::thresholds::UsageResource::Gpu),
        (
            AlertMetric::MemoryUsage,
            crate::thresholds::UsageResource::Memory,
        ),
        (
            AlertMetric::DiskUsage,
            crate::thresholds::UsageResource::Disk,
        ),
        (
            AlertMetric::NetworkUsage,
            crate::thresholds::UsageResource::Network,
        ),
    ]
}

impl AlertMetric {
    pub const ALL: [Self; 8] = [
        Self::CpuUsage,
        Self::CpuTemperature,
        Self::MemoryUsage,
        Self::GpuUsage,
        Self::GpuTemperature,
        Self::DiskUsage,
        Self::DiskTemperature,
        Self::NetworkUsage,
    ];

    pub fn key(self) -> &'static str {
        match self {
            Self::CpuUsage => "cpuUsage",
            Self::CpuTemperature => "cpuTemperature",
            Self::MemoryUsage => "memoryUsage",
            Self::GpuUsage => "gpuUsage",
            Self::GpuTemperature => "gpuTemperature",
            Self::DiskUsage => "diskUsage",
            Self::DiskTemperature => "diskTemperature",
            Self::NetworkUsage => "networkUsage",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|metric| metric.key() == key)
    }

    /// Percent for usage, degrees Celsius for temperatures, bytes/s for rates.
    pub fn is_temperature(self) -> bool {
        matches!(
            self,
            Self::CpuTemperature | Self::GpuTemperature | Self::DiskTemperature
        )
    }

    pub fn is_rate(self) -> bool {
        matches!(self, Self::DiskUsage | Self::NetworkUsage)
    }

    pub fn default_threshold(self) -> f64 {
        if let Some((_, resource)) = usage_bindings()
            .into_iter()
            .find(|(metric, _)| *metric == self)
        {
            return crate::thresholds::UsageThresholds::default()
                .limits(resource)
                .danger;
        }
        match self {
            Self::CpuTemperature => 90.,
            Self::GpuTemperature => 85.,
            Self::DiskTemperature => 60.,
            _ => 90.,
        }
    }
}

/// Which CPU temperature reading the CPU temperature alerts watch.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TemperatureSource {
    /// The package or the mean of the core sensors.
    #[default]
    Average,
    /// The hottest core sensor.
    PeakCore,
}

impl TemperatureSource {
    pub fn key(self) -> &'static str {
        match self {
            Self::Average => "average",
            Self::PeakCore => "peakCore",
        }
    }

    pub fn from_key(key: &str) -> Self {
        match key {
            "peakCore" => Self::PeakCore,
            _ => Self::Average,
        }
    }
}

fn default_min_duration() -> u64 {
    10
}

fn default_cooldown() -> u64 {
    60
}

fn default_rule_enabled() -> bool {
    true
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AlertRule {
    pub metric: AlertMetric,
    #[serde(default = "default_rule_enabled")]
    pub enabled: bool,
    pub threshold: f64,
    #[serde(default = "default_min_duration")]
    pub min_duration_secs: u64,
    #[serde(default = "default_cooldown")]
    pub cooldown_secs: u64,
}

impl AlertRule {
    pub fn default_for(metric: AlertMetric) -> Self {
        Self {
            metric,
            enabled: true,
            threshold: metric.default_threshold(),
            min_duration_secs: default_min_duration(),
            cooldown_secs: default_cooldown(),
        }
    }

    fn sanitized(mut self) -> Self {
        if !self.threshold.is_finite() || self.threshold <= 0. {
            self.threshold = self.metric.default_threshold();
        }
        let (low, high) = if self.metric.is_rate() {
            (1_024., 1e15)
        } else {
            (1., 150.)
        };
        self.threshold = self.threshold.clamp(low, high);
        self.min_duration_secs = self.min_duration_secs.clamp(1, 86_400);
        self.cooldown_secs = self.cooldown_secs.clamp(1, 86_400);
        self
    }
}

/// How long a notification stays on screen. Stored as its name; one this
/// version does not know reads as the default.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(from = "String", into = "String")]
pub enum AlertDuration {
    Short,
    #[default]
    Default,
    Long,
}

impl AlertDuration {
    pub const ALL: [Self; 3] = [Self::Short, Self::Default, Self::Long];

    pub fn key(self) -> &'static str {
        match self {
            Self::Short => "short",
            Self::Default => "default",
            Self::Long => "long",
        }
    }

    pub fn from_key(name: &str) -> Self {
        match name {
            "short" => Self::Short,
            "long" => Self::Long,
            _ => Self::Default,
        }
    }

    /// Display time in milliseconds.
    pub fn millis(self) -> u64 {
        match self {
            Self::Short => 5_000,
            Self::Default => 10_000,
            Self::Long => 20_000,
        }
    }
}

impl From<String> for AlertDuration {
    fn from(name: String) -> Self {
        Self::from_key(&name)
    }
}

impl From<AlertDuration> for String {
    fn from(duration: AlertDuration) -> Self {
        duration.key().into()
    }
}

/// What kind of notification is being delivered. Time-limited AI action
/// proposals are shown immediately; alerts and device warnings follow quiet
/// hours and the full-screen hold.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NotificationKind {
    ResourceAlert,
    DeviceWarning,
    AiProposal,
}

/// Conditions around a notification at the moment it would be shown.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct NotificationConditions {
    pub quiet: bool,
    pub fullscreen: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NotificationPlan {
    pub show: bool,
    pub hold: bool,
    pub sound: bool,
}

/// Decides whether to show, queue or stay silent for a notification.
///
/// Quiet hours suppress display and sound for alerts and device warnings and
/// queue them until the period ends. With `hold_fullscreen` on, an active
/// full-screen app also queues them. A queued notification never plays its
/// sound until it is delivered, and delivery waits until both conditions end.
/// AI action proposals expire quickly, so they are always shown immediately;
/// quiet hours only silence their sound.
pub fn notification_plan(
    kind: NotificationKind,
    settings: &AlertsSettings,
    conditions: NotificationConditions,
) -> NotificationPlan {
    match kind {
        NotificationKind::AiProposal => NotificationPlan {
            show: true,
            hold: false,
            sound: settings.sound && !conditions.quiet,
        },
        NotificationKind::ResourceAlert | NotificationKind::DeviceWarning => {
            let deferred = conditions.quiet || (settings.hold_fullscreen && conditions.fullscreen);
            if deferred {
                NotificationPlan {
                    show: false,
                    hold: true,
                    sound: false,
                }
            } else {
                NotificationPlan {
                    show: true,
                    hold: false,
                    sound: settings.sound,
                }
            }
        }
    }
}

/// Hours during which alerts stay in the history without showing a toast or
/// a notification area balloon. Start is inclusive and end exclusive; a range
/// that crosses midnight covers both ends, and equal hours mean no quiet time.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct QuietHours {
    pub enabled: bool,
    pub start_hour: u8,
    pub end_hour: u8,
}

impl Default for QuietHours {
    fn default() -> Self {
        Self {
            enabled: false,
            start_hour: 22,
            end_hour: 7,
        }
    }
}

impl QuietHours {
    pub fn sanitized(mut self) -> Self {
        if self.start_hour > 23 {
            self.start_hour = 22;
        }
        if self.end_hour > 23 {
            self.end_hour = 7;
        }
        self
    }

    /// Whether `minute` of the local day (0..1440) falls in the quiet range.
    pub fn active_at_minute(self, minute: u16) -> bool {
        if !self.enabled || self.start_hour == self.end_hour {
            return false;
        }
        let minute = minute.min(1439);
        let start = u16::from(self.start_hour) * 60;
        let end = u16::from(self.end_hour) * 60;
        if start < end {
            minute >= start && minute < end
        } else {
            minute >= start || minute < end
        }
    }
}

impl QuietHours {
    fn from_value(value: &serde_json::Value) -> Self {
        let mut quiet = Self::default();
        let Some(object) = value.as_object() else {
            return quiet;
        };
        if let Some(enabled) = object.get("enabled").and_then(serde_json::Value::as_bool) {
            quiet.enabled = enabled;
        }
        let hour = |key: &str| {
            object
                .get(key)
                .and_then(serde_json::Value::as_u64)
                .filter(|hour| *hour <= 23)
                .map(|hour| hour as u8)
        };
        if let Some(hour) = hour("startHour") {
            quiet.start_hour = hour;
        }
        if let Some(hour) = hour("endHour") {
            quiet.end_hour = hour;
        }
        quiet.sanitized()
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct AlertsSettings {
    /// Alerts are off until explicitly turned on.
    pub enabled: bool,
    /// Keep a session history of warnings; off by default.
    pub history: bool,
    /// Average or hottest core for the CPU temperature alert.
    pub temperature_source: TemperatureSource,
    /// Suppress toasts and balloons during these local hours.
    pub quiet_hours: QuietHours,
    /// Play the Windows notification sound with alerts and notices.
    pub sound: bool,
    /// Queue alerts and device warnings while another app is full screen.
    pub hold_fullscreen: bool,
    /// How long alert toasts and balloons stay on screen.
    pub display_duration: AlertDuration,
    pub rules: Vec<AlertRule>,
}

impl Default for AlertsSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            history: false,
            temperature_source: TemperatureSource::default(),
            quiet_hours: QuietHours::default(),
            sound: true,
            hold_fullscreen: true,
            display_duration: AlertDuration::default(),
            rules: AlertMetric::ALL
                .into_iter()
                .map(AlertRule::default_for)
                .collect(),
        }
    }
}

impl AlertsSettings {
    /// One rule for every metric, with valid thresholds and durations.
    pub fn sanitized(mut self) -> Self {
        self.quiet_hours = self.quiet_hours.sanitized();
        let mut rules: BTreeMap<AlertMetric, AlertRule> = BTreeMap::new();
        for rule in self.rules.drain(..) {
            rules.entry(rule.metric).or_insert_with(|| rule.sanitized());
        }
        self.rules = AlertMetric::ALL
            .into_iter()
            .map(|metric| {
                rules
                    .remove(&metric)
                    .map(AlertRule::sanitized)
                    .unwrap_or_else(|| AlertRule::default_for(metric))
            })
            .collect();
        self
    }

    pub fn rule(&self, metric: AlertMetric) -> Option<&AlertRule> {
        self.rules.iter().find(|rule| rule.metric == metric)
    }

    /// Reads a stored or hand-edited value leniently: missing or invalid
    /// fields keep their defaults, invalid rules drop out, and the result is
    /// sanitized to one valid rule per metric.
    pub fn from_value(value: serde_json::Value) -> Self {
        let mut settings = Self::default();
        let serde_json::Value::Object(map) = value else {
            return settings;
        };
        if let Some(enabled) = map.get("enabled").and_then(serde_json::Value::as_bool) {
            settings.enabled = enabled;
        }
        if let Some(history) = map.get("history").and_then(serde_json::Value::as_bool) {
            settings.history = history;
        }
        if let Some(source) = map
            .get("temperatureSource")
            .and_then(serde_json::Value::as_str)
        {
            settings.temperature_source = TemperatureSource::from_key(source);
        }
        if let Some(quiet) = map.get("quietHours") {
            settings.quiet_hours = QuietHours::from_value(quiet);
        }
        if let Some(sound) = map.get("sound").and_then(serde_json::Value::as_bool) {
            settings.sound = sound;
        }
        if let Some(hold) = map
            .get("holdFullscreen")
            .and_then(serde_json::Value::as_bool)
        {
            settings.hold_fullscreen = hold;
        }
        if let Some(duration) = map
            .get("displayDuration")
            .and_then(serde_json::Value::as_str)
        {
            settings.display_duration = AlertDuration::from_key(duration);
        }
        if let Some(serde_json::Value::Array(rules)) = map.get("rules") {
            let parsed: Vec<AlertRule> = rules
                .iter()
                .filter_map(|value| serde_json::from_value(value.clone()).ok())
                .collect();
            if !parsed.is_empty() {
                settings.rules = parsed;
            }
        }
        settings.sanitized()
    }
}

/// Current readings of the metrics alerts watch. Missing reads are `None`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct AlertValues {
    pub cpu_usage: Option<f64>,
    pub cpu_temperature: Option<f64>,
    pub memory_usage: Option<f64>,
    pub gpu_usage: Option<f64>,
    pub gpu_temperature: Option<f64>,
    pub disk_usage: Option<f64>,
    pub disk_temperature: Option<f64>,
    pub network_usage: Option<f64>,
}

impl AlertValues {
    pub fn get(&self, metric: AlertMetric) -> Option<f64> {
        match metric {
            AlertMetric::CpuUsage => self.cpu_usage,
            AlertMetric::CpuTemperature => self.cpu_temperature,
            AlertMetric::MemoryUsage => self.memory_usage,
            AlertMetric::GpuUsage => self.gpu_usage,
            AlertMetric::GpuTemperature => self.gpu_temperature,
            AlertMetric::DiskUsage => self.disk_usage,
            AlertMetric::DiskTemperature => self.disk_temperature,
            AlertMetric::NetworkUsage => self.network_usage,
        }
        .filter(|value| value.is_finite())
    }

    pub fn set(&mut self, metric: AlertMetric, value: Option<f64>) {
        let value = value.filter(|value| value.is_finite());
        match metric {
            AlertMetric::CpuUsage => self.cpu_usage = value,
            AlertMetric::CpuTemperature => self.cpu_temperature = value,
            AlertMetric::MemoryUsage => self.memory_usage = value,
            AlertMetric::GpuUsage => self.gpu_usage = value,
            AlertMetric::GpuTemperature => self.gpu_temperature = value,
            AlertMetric::DiskUsage => self.disk_usage = value,
            AlertMetric::DiskTemperature => self.disk_temperature = value,
            AlertMetric::NetworkUsage => self.network_usage = value,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AlertEvent {
    pub metric: AlertMetric,
    pub threshold: f64,
    /// Highest reading seen since the condition began.
    pub peak: f64,
    /// Seconds the condition stayed above the threshold.
    pub duration_secs: u64,
    /// Unix milliseconds when the alert fired.
    pub at_ms: u64,
}

#[derive(Debug, Clone, Default)]
struct Condition {
    since: Option<Instant>,
    peak: f64,
    last_alert: Option<Instant>,
}

/// Evaluates alert rules against successive readings. Timestamps are passed in
/// so tests are deterministic.
#[derive(Debug, Default)]
pub struct AlertEngine {
    rules: Vec<AlertRule>,
    conditions: BTreeMap<AlertMetric, Condition>,
}

impl AlertEngine {
    pub fn new(settings: &AlertsSettings) -> Self {
        let mut engine = Self::default();
        engine.set_settings(settings);
        engine
    }

    pub fn set_settings(&mut self, settings: &AlertsSettings) {
        let settings = settings.clone().sanitized();
        self.rules = if settings.enabled {
            settings.rules
        } else {
            Vec::new()
        };
        self.conditions
            .retain(|metric, _| self.rules.iter().any(|rule| rule.metric == *metric));
    }

    pub fn rules(&self) -> &[AlertRule] {
        &self.rules
    }

    /// True while `metric` has been continuously above its threshold.
    pub fn sustained(&self, metric: AlertMetric) -> bool {
        self.conditions
            .get(&metric)
            .is_some_and(|condition| condition.since.is_some())
    }

    pub fn evaluate(&mut self, now: Instant, now_ms: u64, values: &AlertValues) -> Vec<AlertEvent> {
        let mut events = Vec::new();
        for rule in &self.rules {
            if !rule.enabled {
                continue;
            }
            let Some(value) = values.get(rule.metric) else {
                let condition = self.conditions.entry(rule.metric).or_default();
                condition.since = None;
                condition.peak = f64::NEG_INFINITY;
                continue;
            };
            let condition = self.conditions.entry(rule.metric).or_default();
            if value >= rule.threshold {
                let since = *condition.since.get_or_insert(now);
                condition.peak = condition.peak.max(value);
                let elapsed = now.saturating_duration_since(since);
                let cooled = condition.last_alert.is_none_or(|last| {
                    now.saturating_duration_since(last) >= Duration::from_secs(rule.cooldown_secs)
                });
                if elapsed >= Duration::from_secs(rule.min_duration_secs) && cooled {
                    condition.last_alert = Some(now);
                    events.push(AlertEvent {
                        metric: rule.metric,
                        threshold: rule.threshold,
                        peak: condition.peak,
                        duration_secs: elapsed.as_secs(),
                        at_ms: now_ms,
                    });
                }
            } else {
                condition.since = None;
                condition.peak = f64::NEG_INFINITY;
            }
        }
        events
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all_on() -> AlertsSettings {
        AlertsSettings {
            enabled: true,
            history: false,
            ..Default::default()
        }
    }

    fn rule(settings: &mut AlertsSettings, metric: AlertMetric) -> &mut AlertRule {
        settings
            .rules
            .iter_mut()
            .find(|rule| rule.metric == metric)
            .unwrap()
    }

    #[test]
    fn defaults_are_off_and_have_one_rule_per_metric() {
        let settings = AlertsSettings::default();
        assert!(!settings.enabled);
        assert!(!settings.history);
        assert_eq!(settings.rules.len(), AlertMetric::ALL.len());
        for metric in AlertMetric::ALL {
            let rule = settings.rule(metric).unwrap();
            assert_eq!(rule.metric, metric);
            assert!(rule.threshold > 0.);
            assert_eq!(rule.min_duration_secs, 10);
            assert_eq!(rule.cooldown_secs, 60);
            assert_eq!(AlertMetric::from_key(metric.key()), Some(metric));
        }
        // Disabled settings produce no alerts.
        let mut engine = AlertEngine::new(&settings);
        let t0 = Instant::now();
        let values = AlertValues {
            cpu_usage: Some(100.),
            ..Default::default()
        };
        assert!(
            engine
                .evaluate(t0 + Duration::from_secs(30), 1, &values)
                .is_empty()
        );
    }

    #[test]
    fn a_short_spike_is_ignored_and_a_sustained_one_fires_at_the_minimum() {
        let mut settings = all_on();
        let target = rule(&mut settings, AlertMetric::CpuUsage);
        target.threshold = 80.;
        target.min_duration_secs = 10;
        let mut engine = AlertEngine::new(&settings);
        let t0 = Instant::now();
        let high = AlertValues {
            cpu_usage: Some(85.),
            ..Default::default()
        };
        let low = AlertValues {
            cpu_usage: Some(40.),
            ..Default::default()
        };
        // Spike lasts 5 seconds, then drops: no alert.
        assert!(engine.evaluate(t0, 1, &high).is_empty());
        assert!(engine.sustained(AlertMetric::CpuUsage));
        assert!(
            engine
                .evaluate(t0 + Duration::from_secs(5), 2, &high)
                .is_empty()
        );
        assert!(
            engine
                .evaluate(t0 + Duration::from_secs(6), 3, &high)
                .is_empty()
        );
        assert!(
            engine
                .evaluate(t0 + Duration::from_secs(7), 4, &low)
                .is_empty()
        );
        assert!(!engine.sustained(AlertMetric::CpuUsage));

        // Sustained 12 seconds with a peak in the middle fires once at t+10.
        assert!(engine.evaluate(t0, 10, &high).is_empty());
        assert!(
            engine
                .evaluate(t0 + Duration::from_secs(4), 11, &high)
                .is_empty()
        );
        let peak = AlertValues {
            cpu_usage: Some(97.),
            ..Default::default()
        };
        assert!(
            engine
                .evaluate(t0 + Duration::from_secs(8), 12, &peak)
                .is_empty()
        );
        let events = engine.evaluate(t0 + Duration::from_secs(10), 13, &high);
        assert_eq!(
            events,
            vec![AlertEvent {
                metric: AlertMetric::CpuUsage,
                threshold: 80.,
                peak: 97.,
                duration_secs: 10,
                at_ms: 13,
            }]
        );
    }

    #[test]
    fn cooldown_suppresses_repeats_until_it_passes() {
        let mut settings = all_on();
        let target = rule(&mut settings, AlertMetric::MemoryUsage);
        target.threshold = 70.;
        target.min_duration_secs = 5;
        target.cooldown_secs = 30;
        let mut engine = AlertEngine::new(&settings);
        let t0 = Instant::now();
        let high = AlertValues {
            memory_usage: Some(80.),
            ..Default::default()
        };
        assert!(engine.evaluate(t0, 1, &high).is_empty());
        assert_eq!(
            engine.evaluate(t0 + Duration::from_secs(5), 2, &high).len(),
            1
        );
        assert!(
            engine
                .evaluate(t0 + Duration::from_secs(20), 3, &high)
                .is_empty(),
            "within cooldown"
        );
        assert_eq!(
            engine
                .evaluate(t0 + Duration::from_secs(35), 4, &high)
                .len(),
            1,
            "cooldown passed while still above the threshold"
        );
        assert!(
            engine
                .evaluate(t0 + Duration::from_secs(40), 5, &high)
                .is_empty()
        );
    }

    #[test]
    fn missing_readings_reset_the_duration_and_disabled_rules_stay_quiet() {
        let mut settings = all_on();
        let target = rule(&mut settings, AlertMetric::DiskTemperature);
        target.threshold = 50.;
        target.min_duration_secs = 5;
        rule(&mut settings, AlertMetric::DiskTemperature).enabled = true;
        let mut engine = AlertEngine::new(&settings);
        let t0 = Instant::now();
        let high = AlertValues {
            disk_temperature: Some(60.),
            ..Default::default()
        };
        let missing = AlertValues::default();
        assert!(engine.evaluate(t0, 1, &high).is_empty());
        assert!(
            engine
                .evaluate(t0 + Duration::from_secs(3), 2, &missing)
                .is_empty()
        );
        assert!(!engine.sustained(AlertMetric::DiskTemperature));
        assert!(
            engine
                .evaluate(t0 + Duration::from_secs(6), 3, &high)
                .is_empty(),
            "duration restarts after a missing reading"
        );
        assert_eq!(
            engine
                .evaluate(t0 + Duration::from_secs(11), 4, &high)
                .len(),
            1
        );
        // Disabling alerts clears the active rules.
        settings.enabled = false;
        engine.set_settings(&settings);
        assert!(
            engine
                .evaluate(t0 + Duration::from_secs(30), 5, &high)
                .is_empty()
        );
        assert!(!engine.sustained(AlertMetric::DiskTemperature));
    }

    #[test]
    fn settings_are_sanitized_to_one_valid_rule_per_metric() {
        let settings = serde_json::from_value::<AlertsSettings>(serde_json::json!({
            "enabled": true,
            "rules": [
                {"metric": "cpuUsage", "threshold": -5, "minDurationSecs": 0, "cooldownSecs": 0},
                {"metric": "cpuUsage", "threshold": 120},
                {"metric": "bogus", "threshold": 1}
            ]
        }))
        .map(AlertsSettings::sanitized);
        // An unknown metric fails parsing; the caller falls back to defaults.
        assert!(settings.is_err());
        let settings = serde_json::from_value::<AlertsSettings>(serde_json::json!({
            "enabled": true,
            "rules": [
                {"metric": "cpuUsage", "threshold": -5, "minDurationSecs": 0, "cooldownSecs": 0},
                {"metric": "gpuUsage", "threshold": 150}
            ]
        }))
        .unwrap()
        .sanitized();
        assert_eq!(settings.rules.len(), AlertMetric::ALL.len());
        let cpu = settings.rule(AlertMetric::CpuUsage).unwrap();
        assert_eq!(cpu.threshold, AlertMetric::CpuUsage.default_threshold());
        assert_eq!(cpu.min_duration_secs, 1);
        assert_eq!(cpu.cooldown_secs, 1);
        assert_eq!(
            settings.rule(AlertMetric::GpuUsage).unwrap().threshold,
            150.
        );
        assert_eq!(
            settings.rule(AlertMetric::MemoryUsage).unwrap().threshold,
            AlertMetric::MemoryUsage.default_threshold()
        );
    }

    #[test]
    fn temperature_source_and_rate_thresholds_survive_reading_and_sanitizing() {
        let settings = serde_json::from_value::<AlertsSettings>(serde_json::json!({
            "enabled": true,
            "temperatureSource": "peakCore",
            "rules": [
                {"metric": "diskUsage", "threshold": 104857600},
                {"metric": "networkUsage", "threshold": 52428800}
            ]
        }))
        .unwrap()
        .sanitized();
        assert_eq!(settings.temperature_source, TemperatureSource::PeakCore);
        assert_eq!(
            settings.rule(AlertMetric::DiskUsage).unwrap().threshold,
            104_857_600.
        );
        assert_eq!(
            settings.rule(AlertMetric::NetworkUsage).unwrap().threshold,
            52_428_800.
        );
        let lenient = AlertsSettings::from_value(serde_json::json!({
            "temperatureSource": "bogus",
            "rules": "broken"
        }));
        assert_eq!(lenient.temperature_source, TemperatureSource::Average);
        assert_eq!(lenient.rules.len(), AlertMetric::ALL.len());
    }

    #[test]
    fn quiet_hours_wrap_midnight_and_ignore_equal_or_disabled_ranges() {
        let evening = QuietHours {
            enabled: true,
            start_hour: 22,
            end_hour: 7,
        };
        assert!(evening.active_at_minute(22 * 60));
        assert!(evening.active_at_minute(23 * 60 + 59));
        assert!(evening.active_at_minute(0));
        assert!(evening.active_at_minute(6 * 60 + 59));
        assert!(!evening.active_at_minute(7 * 60));
        assert!(!evening.active_at_minute(21 * 60 + 59));

        let daytime = QuietHours {
            enabled: true,
            start_hour: 9,
            end_hour: 17,
        };
        assert!(daytime.active_at_minute(9 * 60));
        assert!(!daytime.active_at_minute(17 * 60));

        let equal = QuietHours {
            enabled: true,
            start_hour: 12,
            end_hour: 12,
        };
        assert!(!equal.active_at_minute(12 * 60));
        let disabled = QuietHours {
            enabled: false,
            ..evening
        };
        assert!(!disabled.active_at_minute(23 * 60));
    }

    #[test]
    fn quiet_hours_are_read_leniently_and_survive_serializing() {
        let parsed = AlertsSettings::from_value(serde_json::json!({
            "enabled": true,
            "quietHours": {"enabled": true, "startHour": 23, "endHour": 6}
        }));
        assert_eq!(
            parsed.quiet_hours,
            QuietHours {
                enabled: true,
                start_hour: 23,
                end_hour: 6
            }
        );
        let broken = AlertsSettings::from_value(serde_json::json!({
            "quietHours": {"enabled": true, "startHour": 99, "endHour": "x"}
        }));
        assert_eq!(
            broken.quiet_hours,
            QuietHours {
                enabled: true,
                start_hour: 22,
                end_hour: 7
            }
        );
        let default = AlertsSettings::from_value(serde_json::json!({"quietHours": 5}));
        assert_eq!(default.quiet_hours, QuietHours::default());

        let round = serde_json::to_value(parsed).unwrap();
        let back: AlertsSettings = serde_json::from_value(round).unwrap();
        assert_eq!(back.quiet_hours.start_hour, 23);
        assert_eq!(back.quiet_hours.end_hour, 6);
    }

    #[test]
    fn notification_preferences_default_to_sound_holding_and_a_default_duration() {
        let settings = AlertsSettings::default();
        assert!(settings.sound);
        assert!(settings.hold_fullscreen);
        assert_eq!(settings.display_duration, AlertDuration::Default);
        assert_eq!(AlertDuration::Short.millis(), 5_000);
        assert_eq!(AlertDuration::Default.millis(), 10_000);
        assert_eq!(AlertDuration::Long.millis(), 20_000);
        assert_eq!(AlertDuration::from_key("short"), AlertDuration::Short);
        assert_eq!(AlertDuration::from_key("long"), AlertDuration::Long);
        assert_eq!(AlertDuration::from_key("unknown"), AlertDuration::Default);
    }

    #[test]
    fn notification_preferences_read_leniently_and_round_trip() {
        let parsed = AlertsSettings::from_value(serde_json::json!({
            "enabled": true,
            "sound": false,
            "holdFullscreen": false,
            "displayDuration": "long"
        }));
        assert!(!parsed.sound);
        assert!(!parsed.hold_fullscreen);
        assert_eq!(parsed.display_duration, AlertDuration::Long);

        let broken = AlertsSettings::from_value(serde_json::json!({
            "sound": "yes",
            "holdFullscreen": 3,
            "displayDuration": "forever"
        }));
        assert!(broken.sound);
        assert!(broken.hold_fullscreen);
        assert_eq!(broken.display_duration, AlertDuration::Default);

        let saved = serde_json::to_value(parsed).unwrap();
        assert_eq!(saved["sound"], false);
        assert_eq!(saved["holdFullscreen"], false);
        assert_eq!(saved["displayDuration"], "long");
        let back: AlertsSettings = serde_json::from_value(saved).unwrap();
        assert_eq!(back.display_duration, AlertDuration::Long);
    }

    #[test]
    fn notification_policy_prioritizes_quiet_hours_fullscreen_and_proposals() {
        let settings = AlertsSettings::default();
        let none = NotificationConditions::default();
        let quiet = NotificationConditions {
            quiet: true,
            fullscreen: false,
        };
        let fullscreen = NotificationConditions {
            quiet: false,
            fullscreen: true,
        };
        let both = NotificationConditions {
            quiet: true,
            fullscreen: true,
        };
        for kind in [
            NotificationKind::ResourceAlert,
            NotificationKind::DeviceWarning,
        ] {
            assert_eq!(
                notification_plan(kind, &settings, none),
                NotificationPlan {
                    show: true,
                    hold: false,
                    sound: true
                }
            );
            // Quiet hours queue alerts without sound until the period ends.
            for conditions in [quiet, both] {
                assert_eq!(
                    notification_plan(kind, &settings, conditions),
                    NotificationPlan {
                        show: false,
                        hold: true,
                        sound: false
                    }
                );
            }
            // Full-screen holding is opt-out through the setting.
            assert_eq!(
                notification_plan(kind, &settings, fullscreen),
                NotificationPlan {
                    show: false,
                    hold: true,
                    sound: false
                }
            );
            let mut off = settings.clone();
            off.hold_fullscreen = false;
            assert_eq!(
                notification_plan(kind, &off, fullscreen),
                NotificationPlan {
                    show: true,
                    hold: false,
                    sound: true
                }
            );
            let mut silent = settings.clone();
            silent.sound = false;
            assert_eq!(
                notification_plan(kind, &silent, none),
                NotificationPlan {
                    show: true,
                    hold: false,
                    sound: false
                }
            );
        }
        // AI proposals always show; quiet hours only silence them.
        assert_eq!(
            notification_plan(NotificationKind::AiProposal, &settings, quiet),
            NotificationPlan {
                show: true,
                hold: false,
                sound: false
            }
        );
        assert_eq!(
            notification_plan(NotificationKind::AiProposal, &settings, fullscreen),
            NotificationPlan {
                show: true,
                hold: false,
                sound: true
            }
        );
        assert_eq!(
            notification_plan(NotificationKind::AiProposal, &settings, both),
            NotificationPlan {
                show: true,
                hold: false,
                sound: false
            }
        );
    }

    #[test]
    fn alert_settings_from_value_keeps_the_new_notification_flags() {
        let settings = AlertsSettings::from_value(serde_json::json!({
            "enabled": true,
            "sound": false,
            "holdFullscreen": false,
            "displayDuration": "short",
            "quietHours": {"enabled": true, "startHour": 23, "endHour": 6}
        }))
        .sanitized();
        assert!(!settings.sound);
        assert!(!settings.hold_fullscreen);
        assert_eq!(settings.display_duration, AlertDuration::Short);
        assert!(settings.quiet_hours.enabled);
    }
}
