//! Shared usage limits read from the settings view and mapped into table
//! heat colours, chart threshold lines, tray icon severity and range stats.
use super::*;
use goodgood_core::thresholds::{Tone, UsageResource, UsageThresholds};

/// The thresholds saved in the settings view, or their defaults before it
/// arrives.
pub(in crate::frontend) fn from_settings(settings: &Value) -> UsageThresholds {
    settings
        .get("thresholds")
        .cloned()
        .map(UsageThresholds::from_value)
        .unwrap_or_default()
}

/// The threshold lines a chart of `resource` draws under its curves.
/// `max` is the chart's vertical scale in its own unit: percent charts use
/// 100, memory charts their total bytes and rate charts bytes per second.
pub(in crate::frontend) fn chart_lines(
    resource: UsageResource,
    thresholds: &UsageThresholds,
    max: f64,
    palette: &Palette,
) -> Vec<charts::ThresholdLine> {
    if !max.is_finite() || max <= 0. {
        return Vec::new();
    }
    let limits = thresholds.limits(resource);
    let scale = if resource == UsageResource::Memory {
        max / 100.
    } else {
        1.
    };
    let line = |value: f64, color: Hsla| {
        let value = value * scale;
        (value > 0. && value <= max).then_some(charts::ThresholdLine { value, color })
    };
    [
        line(limits.caution, palette.caution.opacity(0.55)),
        line(limits.danger, palette.danger.opacity(0.6)),
    ]
    .into_iter()
    .flatten()
    .collect()
}

/// The colour of a table cell's usage heat for `field`; transparent while the
/// reading is idle or the emphasis is off.
pub(in crate::frontend) fn heat_fill(
    field: &str,
    value: f64,
    resource_value: Option<f64>,
    thresholds: &UsageThresholds,
    palette: &Palette,
) -> Option<Hsla> {
    let alpha = thresholds.heat_alpha(field, value);
    let color = if alpha <= 0. {
        palette.heat
    } else {
        match UsageThresholds::resource_of_field(field)
            .zip(resource_value)
            .map(|(resource, value)| thresholds.tone(resource, value))
        {
            Some(Tone::Danger) => palette.danger,
            Some(Tone::Caution) => palette.caution,
            _ => palette.heat,
        }
    };
    Some(color.opacity(alpha))
}

/// Limit choices for a resource, keeping a custom saved value selectable.
pub(in crate::frontend) fn limit_options(
    resource: UsageResource,
    current: f64,
) -> (Vec<f64>, usize) {
    const MIB: f64 = 1024. * 1024.;
    let mut values: Vec<f64> = if resource.is_rate() {
        [
            1. * MIB,
            10. * MIB,
            50. * MIB,
            100. * MIB,
            250. * MIB,
            500. * MIB,
            1024. * MIB,
            2048. * MIB,
            5. * 1024. * MIB,
        ]
        .to_vec()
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

/// A saved limit in its resource's unit.
pub(in crate::frontend) fn format_limit(resource: UsageResource, value: f64) -> String {
    if resource.is_rate() {
        charts::byte_rate(value)
    } else {
        crate::regional::number!("{value:.0}%")
    }
}

impl Desktop {
    /// The shared usage thresholds of the settings on screen.
    pub(in crate::frontend) fn thresholds(&self) -> UsageThresholds {
        self.data
            .get("settings")
            .map(from_settings)
            .unwrap_or_default()
    }
}
