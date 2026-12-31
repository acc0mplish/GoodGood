//! Usage thresholds shared by table heat colours, tray icon warnings, alert
//! evaluation, and chart threshold lines. Settings store them once so changing
//! a caution or danger limit changes every view together.
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// A live usage resource with caution and danger limits.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum UsageResource {
    Cpu,
    Gpu,
    Memory,
    Disk,
    Network,
}

impl UsageResource {
    pub const ALL: [Self; 5] = [
        Self::Cpu,
        Self::Gpu,
        Self::Memory,
        Self::Disk,
        Self::Network,
    ];

    pub fn key(self) -> &'static str {
        match self {
            Self::Cpu => "cpu",
            Self::Gpu => "gpu",
            Self::Memory => "memory",
            Self::Disk => "disk",
            Self::Network => "network",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|resource| resource.key() == key)
    }

    /// Disk and network limits are bytes per second; the others are percent.
    pub fn is_rate(self) -> bool {
        matches!(self, Self::Disk | Self::Network)
    }

    pub fn default_limits(self) -> Limits {
        const MIB: f64 = 1024. * 1024.;
        match self {
            Self::Cpu | Self::Gpu | Self::Memory => Limits {
                caution: 80.,
                danger: 90.,
            },
            Self::Disk => Limits {
                caution: 100. * MIB,
                danger: 500. * MIB,
            },
            Self::Network => Limits {
                caution: 10. * MIB,
                danger: 100. * MIB,
            },
        }
    }
}

/// The caution and danger limits of one resource.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Limits {
    pub caution: f64,
    pub danger: f64,
}

impl Default for Limits {
    fn default() -> Self {
        Limits {
            caution: 80.,
            danger: 90.,
        }
    }
}

/// How strongly the usage heat is drawn in tables.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum HeatEmphasis {
    #[default]
    Normal,
    Subtle,
    Off,
}

impl HeatEmphasis {
    pub const ALL: [Self; 3] = [Self::Normal, Self::Subtle, Self::Off];

    pub fn key(self) -> &'static str {
        match self {
            Self::Normal => "normal",
            Self::Subtle => "subtle",
            Self::Off => "off",
        }
    }

    pub fn from_key(key: &str) -> Self {
        match key {
            "subtle" => Self::Subtle,
            "off" => Self::Off,
            _ => Self::Normal,
        }
    }

    pub fn scale(self) -> f32 {
        match self {
            Self::Normal => 1.,
            Self::Subtle => 0.5,
            Self::Off => 0.,
        }
    }
}

/// Where the continuous usage ramp starts and reaches its full opacity.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct HeatRamp {
    pub opacity: f64,
    pub percent_minimum: f64,
    pub percent_full: f64,
    pub memory_minimum: f64,
    pub memory_full: f64,
    pub rate_minimum: f64,
    pub rate_log_scale: f64,
}

impl Default for HeatRamp {
    fn default() -> Self {
        HeatRamp {
            opacity: 0.34,
            percent_minimum: 1.,
            percent_full: 40.,
            memory_minimum: 209_715_200.,
            memory_full: 2_147_483_648.,
            rate_minimum: 1_048_576.,
            rate_log_scale: 2.,
        }
    }
}

/// The severity of a reading under the configured limits.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Tone {
    #[default]
    Normal,
    Caution,
    Danger,
}

/// Unified usage limits, the heat ramp and the table heat emphasis option.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct UsageThresholds {
    pub cpu: Limits,
    pub gpu: Limits,
    pub memory: Limits,
    pub disk: Limits,
    pub network: Limits,
    pub heat: HeatEmphasis,
    pub heat_ramp: HeatRamp,
}

impl Default for UsageThresholds {
    fn default() -> Self {
        Self {
            cpu: UsageResource::Cpu.default_limits(),
            gpu: UsageResource::Gpu.default_limits(),
            memory: UsageResource::Memory.default_limits(),
            disk: UsageResource::Disk.default_limits(),
            network: UsageResource::Network.default_limits(),
            heat: HeatEmphasis::default(),
            heat_ramp: HeatRamp::default(),
        }
    }
}

impl UsageThresholds {
    pub fn limits(&self, resource: UsageResource) -> Limits {
        match resource {
            UsageResource::Cpu => self.cpu,
            UsageResource::Gpu => self.gpu,
            UsageResource::Memory => self.memory,
            UsageResource::Disk => self.disk,
            UsageResource::Network => self.network,
        }
    }

    pub fn limits_mut(&mut self, resource: UsageResource) -> &mut Limits {
        match resource {
            UsageResource::Cpu => &mut self.cpu,
            UsageResource::Gpu => &mut self.gpu,
            UsageResource::Memory => &mut self.memory,
            UsageResource::Disk => &mut self.disk,
            UsageResource::Network => &mut self.network,
        }
    }

    /// Keeps every limit finite, in its resource's range and ordered
    /// caution before danger, and restores valid heat ramp values.
    pub fn sanitized(mut self) -> Self {
        for resource in UsageResource::ALL {
            let default = resource.default_limits();
            let limits = self.limits_mut(resource);
            let (low, high) = if resource.is_rate() {
                (1_024., 1e15)
            } else {
                (1., 100.)
            };
            let mut caution = limits.caution;
            let mut danger = limits.danger;
            if !caution.is_finite() || caution <= 0. {
                caution = default.caution;
            }
            if !danger.is_finite() || danger <= 0. {
                danger = default.danger;
            }
            caution = caution.clamp(low, high);
            danger = danger.clamp(low, high);
            if danger <= caution {
                let lower = (danger * 0.9).max(low);
                if lower < danger {
                    caution = lower;
                } else {
                    danger = (caution * 1.1).min(high);
                    caution = (danger * 0.9).max(low);
                }
            }
            limits.caution = caution;
            limits.danger = danger;
        }
        let ramp = &mut self.heat_ramp;
        let default = HeatRamp::default();
        if !ramp.opacity.is_finite() || ramp.opacity <= 0. {
            ramp.opacity = default.opacity;
        }
        ramp.opacity = ramp.opacity.clamp(0., 1.);
        for (value, fallback) in [
            (&mut ramp.percent_minimum, default.percent_minimum),
            (&mut ramp.memory_minimum, default.memory_minimum),
            (&mut ramp.rate_minimum, default.rate_minimum),
        ] {
            if !value.is_finite() || *value <= 0. {
                *value = fallback;
            }
        }
        for (value, fallback) in [
            (&mut ramp.percent_full, default.percent_full),
            (&mut ramp.memory_full, default.memory_full),
        ] {
            if !value.is_finite() || *value <= 0. {
                *value = fallback;
            }
        }
        if ramp.percent_full <= ramp.percent_minimum {
            ramp.percent_full = ramp.percent_minimum + default.percent_full;
        }
        if ramp.memory_full <= ramp.memory_minimum {
            ramp.memory_full = ramp.memory_minimum + default.memory_full;
        }
        if !ramp.rate_log_scale.is_finite() || ramp.rate_log_scale <= 0. {
            ramp.rate_log_scale = default.rate_log_scale;
        }
        self
    }

    /// Reads a stored or hand-edited value leniently: missing or invalid
    /// fields keep their defaults and the result is sanitized.
    pub fn from_value(value: Value) -> Self {
        let mut thresholds = Self::default();
        let Some(map) = value.as_object() else {
            return thresholds;
        };
        for resource in UsageResource::ALL {
            let Some(limits) = map.get(resource.key()).and_then(Value::as_object) else {
                continue;
            };
            let target = thresholds.limits_mut(resource);
            if let Some(caution) = limits.get("caution").and_then(Value::as_f64) {
                target.caution = caution;
            }
            if let Some(danger) = limits.get("danger").and_then(Value::as_f64) {
                target.danger = danger;
            }
        }
        if let Some(heat) = map.get("heat").and_then(Value::as_str) {
            thresholds.heat = HeatEmphasis::from_key(heat);
        }
        if let Some(ramp) = map.get("heatRamp").and_then(Value::as_object) {
            let target = &mut thresholds.heat_ramp;
            let fields = [
                ("opacity", &mut target.opacity),
                ("percentMinimum", &mut target.percent_minimum),
                ("percentFull", &mut target.percent_full),
                ("memoryMinimum", &mut target.memory_minimum),
                ("memoryFull", &mut target.memory_full),
                ("rateMinimum", &mut target.rate_minimum),
                ("rateLogScale", &mut target.rate_log_scale),
            ];
            for (key, field) in fields {
                if let Some(value) = ramp.get(key).and_then(Value::as_f64) {
                    *field = value;
                }
            }
        }
        thresholds.sanitized()
    }

    /// The resource and heat kind a table column belongs to, following the
    /// process metrics the table displays.
    pub fn resource_of_field(field: &str) -> Option<UsageResource> {
        match field {
            "cpu" => Some(UsageResource::Cpu),
            "gpu" => Some(UsageResource::Gpu),
            "mem" | "workingSet" | "commit" => Some(UsageResource::Memory),
            "io" | "ioRead" | "ioWrite" | "ioOther" | "diskRead" | "diskWrite" => {
                Some(UsageResource::Disk)
            }
            "net" | "netReceived" | "netSent" => Some(UsageResource::Network),
            _ => None,
        }
    }

    /// Severity of `value` against the resource's limits.
    pub fn tone(&self, resource: UsageResource, value: f64) -> Tone {
        if !value.is_finite() {
            return Tone::Normal;
        }
        let limits = self.limits(resource);
        if value >= limits.danger {
            Tone::Danger
        } else if value >= limits.caution {
            Tone::Caution
        } else {
            Tone::Normal
        }
    }

    /// The alpha of a table cell's usage heat, matching the old continuous
    /// ramp scaled by the accessibility emphasis option.
    pub fn heat_alpha(&self, field: &str, value: f64) -> f32 {
        let ramp = &self.heat_ramp;
        let kind = match field {
            "cpu" | "gpu" => 0,
            "mem" | "workingSet" | "commit" | "gpuDedicated" | "gpuShared" => 1,
            "io" | "ioRead" | "ioWrite" | "ioOther" | "diskRead" | "diskWrite" | "net"
            | "netReceived" | "netSent" => 2,
            _ => return 0.,
        };
        let emphasis = self.heat.scale();
        if emphasis <= 0. || !value.is_finite() {
            return 0.;
        }
        let level = match kind {
            0 => {
                if value < ramp.percent_minimum {
                    return 0.;
                }
                value / ramp.percent_full.max(f64::EPSILON)
            }
            1 => {
                if value < ramp.memory_minimum {
                    return 0.;
                }
                value / ramp.memory_full.max(f64::EPSILON)
            }
            _ => {
                if value < ramp.rate_minimum {
                    return 0.;
                }
                (value / ramp.rate_minimum + 1.).log10() / ramp.rate_log_scale.max(f64::EPSILON)
            }
        };
        (level.clamp(0., 1.) * ramp.opacity * f64::from(emphasis)) as f32
    }

    /// Copies the five usage danger limits into the matching alert rules.
    pub fn apply_to_alerts(&self, alerts: &mut crate::alerts::AlertsSettings) {
        for (metric, resource) in crate::alerts::usage_bindings() {
            let danger = self.limits(resource).danger;
            if let Some(rule) = alerts.rules.iter_mut().find(|rule| rule.metric == metric) {
                rule.threshold = danger;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{HeatEmphasis, HeatRamp, Tone, UsageResource, UsageThresholds};
    use crate::alerts::{AlertMetric, AlertsSettings};

    #[test]
    fn defaults_match_the_previous_fixed_heat_ramp_and_alert_limits() {
        let thresholds = UsageThresholds::default();
        assert_eq!(thresholds.cpu, UsageResource::Cpu.default_limits());
        assert_eq!(thresholds.memory.caution, 80.);
        assert_eq!(thresholds.heat, HeatEmphasis::Normal);
        assert_eq!(thresholds.heat_ramp, HeatRamp::default());
        // The old percent ramp reached its full opacity at 40 % and 1 % was
        // the smallest reading that shaded a cell.
        assert_eq!(thresholds.heat_alpha("cpu", 0.5), 0.);
        assert!((thresholds.heat_alpha("cpu", 20.) - 0.17).abs() < 0.001);
        assert!((thresholds.heat_alpha("cpu", 40.) - 0.34).abs() < 0.001);
        assert!((thresholds.heat_alpha("cpu", 100.) - 0.34).abs() < 0.001);
        // The old rate ramp used the same logarithmic curve.
        assert!(thresholds.heat_alpha("net", 2_000_000.) > 0.);
        assert!(
            thresholds.heat_alpha("net", 10_000_000.) > thresholds.heat_alpha("net", 2_000_000.)
        );
        // The default danger limits are the existing usage alert thresholds.
        let alerts = AlertsSettings::default();
        for (metric, resource) in crate::alerts::usage_bindings() {
            assert_eq!(
                alerts.rule(metric).unwrap().threshold,
                thresholds.limits(resource).danger,
                "{metric:?}"
            );
        }
    }

    #[test]
    fn changing_limits_and_emphasis_changes_tone_and_heat_together() {
        let mut thresholds = UsageThresholds::default();
        assert_eq!(thresholds.tone(UsageResource::Cpu, 50.), Tone::Normal);
        thresholds.cpu.caution = 30.;
        thresholds.cpu.danger = 60.;
        assert_eq!(thresholds.tone(UsageResource::Cpu, 50.), Tone::Caution);
        assert_eq!(thresholds.tone(UsageResource::Cpu, 70.), Tone::Danger);
        let mut alerts = AlertsSettings::default();
        thresholds.apply_to_alerts(&mut alerts);
        assert_eq!(alerts.rule(AlertMetric::CpuUsage).unwrap().threshold, 60.);

        let normal = thresholds.heat_alpha("cpu", 40.);
        thresholds.heat = HeatEmphasis::Subtle;
        assert!((thresholds.heat_alpha("cpu", 40.) - normal / 2.).abs() < 0.001);
        thresholds.heat = HeatEmphasis::Off;
        assert_eq!(thresholds.heat_alpha("cpu", 40.), 0.);
    }

    #[test]
    fn stored_thresholds_are_read_leniently_and_sanitized() {
        let thresholds = UsageThresholds::from_value(serde_json::json!({
            "cpu": {"caution": 120, "danger": 110},
            "disk": {"caution": "fast", "danger": 209715200},
            "heat": "subtle",
            "heatRamp": {"opacity": 0}
        }));
        assert!(thresholds.cpu.caution <= thresholds.cpu.danger);
        assert_eq!(thresholds.cpu.danger, 100.);
        assert_eq!(thresholds.disk.danger, 209_715_200.);
        assert_eq!(
            thresholds.disk.caution,
            UsageResource::Disk.default_limits().caution
        );
        assert_eq!(thresholds.heat, HeatEmphasis::Subtle);
        assert_eq!(thresholds.heat_ramp.opacity, HeatRamp::default().opacity);
        assert_eq!(
            UsageThresholds::from_value(serde_json::json!(5)),
            UsageThresholds::default()
        );
    }
}
