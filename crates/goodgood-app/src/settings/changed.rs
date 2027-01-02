//! Settings and interface preferences that differ from their defaults.
//!
//! The catalog below is the single source of truth for the changed-settings
//! view and for resetting a single item or all of them. Every field of
//! [`Settings`] is either listed here or named in [`EXCLUDED_SETTINGS`], and
//! every portable preference is listed here or named in
//! [`EXCLUDED_PREFERENCES`]; tests fail when a new field is added without
//! deciding which group it belongs to.
//!
//! Comparison uses the value in effect: settings are read from the saved
//! configuration after migration and profile application, and preferences are
//! parsed the way the interface reads them (a damaged value falls back to its
//! default). Items owned by the active profile record whether that profile,
//! rather than a global default, is what makes them differ from the default.

use serde_json::{Value, json};

use super::Settings;
use crate::preferences::Preferences;

/// Settings fields that are not offered as user settings in this view.
/// Local state (the desktop monitor's screen position), internal bookkeeping
/// and configuration edited on other pages are kept out, as are fields whose
/// value is derived from another setting (the usage alert thresholds follow
/// the shared usage thresholds) and fields the interface never edits.
pub const EXCLUDED_SETTINGS: &[&str] = &[
    "onboarding",
    "seenVersion",
    "profiles",
    "activeProfile",
    "desktopMonitor.position",
    "thresholds.heatRamp",
    "trafficKnownServices",
    "trafficScopeMode",
    "trafficTargetHosts",
    "trafficBypassHosts",
    "trafficRules",
    "trafficBreakpoints",
    "trafficRewrites",
    "trafficBaselineLatencyMs",
    "trafficBaselineLatencyPercent",
    "trafficBaselineErrorRatePercent",
    "trafficCaptureLimit",
    "trafficClearOnStart",
    // Rule fields the settings page does not edit; the usage thresholds are
    // edited through the shared usage thresholds instead.
    "alerts.rules.0.enabled",
    "alerts.rules.0.metric",
    "alerts.rules.0.cooldownSecs",
    "alerts.rules.0.threshold",
    "alerts.rules.1.enabled",
    "alerts.rules.1.metric",
    "alerts.rules.1.cooldownSecs",
    "alerts.rules.2.enabled",
    "alerts.rules.2.metric",
    "alerts.rules.2.cooldownSecs",
    "alerts.rules.2.threshold",
    "alerts.rules.3.enabled",
    "alerts.rules.3.metric",
    "alerts.rules.3.cooldownSecs",
    "alerts.rules.3.threshold",
    "alerts.rules.4.enabled",
    "alerts.rules.4.metric",
    "alerts.rules.4.cooldownSecs",
    "alerts.rules.5.enabled",
    "alerts.rules.5.metric",
    "alerts.rules.5.cooldownSecs",
    "alerts.rules.5.threshold",
    "alerts.rules.6.enabled",
    "alerts.rules.6.metric",
    "alerts.rules.6.cooldownSecs",
    "alerts.rules.7.enabled",
    "alerts.rules.7.metric",
    "alerts.rules.7.cooldownSecs",
    "alerts.rules.7.threshold",
];

/// Portable preferences that are view state, layout sizes, recent choices,
/// page-local options or local data rather than settings offered on the
/// settings and components pages. They stay out of the changed-settings list:
/// they are not what a user thinks of as a setting, or they belong to a page
/// other than settings (the traffic diagnosis settings on the network page,
/// for example).
pub const EXCLUDED_PREFERENCES: &[&str] = &[
    "navExpanded",
    "navWidth",
    "detailsPanel",
    "detailsWidth",
    "perfSideWidth",
    "inspectHeight",
    "trafficDetailWidth",
    "trafficPort",
    "view",
    "networkView",
    "apiDebugSection",
    "networkGrouped",
    "sort",
    "tableSort.services",
    "tableSort.startup",
    "tableSort.containers",
    "tableSort.network",
    "tableSort.devices",
    "processColumns",
    "processColumnPresets",
    "processConditions",
    "processSearchPresets",
    "pinnedProcesses",
    "processPinnedOnly",
    "hideSystem.processes",
    "hideSystem.network",
    "collapsedSections",
    "treeSubtreeSum",
    "motion.charts",
    "aiAccessProtectedProcesses",
    "aiAccessTraffic",
    "aiAccessTrafficScopes",
    "containers.grouped",
    "logPresets",
    "devices.view",
    "services.filter",
    "services.kindFilter",
    "startup.locationFilter",
    "connections.protocolFilter",
    "connections.directionFilter",
    "connections.scopeFilter",
    "connections.filter",
    "cpuMode",
    "cpuPage",
    "cpuCoreGrouping",
    "memoryView",
    "diskPage",
    "coreFilter",
    "cpuKernelTime",
    "gpuEngines",
    "gpuLayout",
    "gpuEngineShare",
    "overviewHardwareVisible",
    "overviewTipsExpanded",
    "trafficGuide",
    "trafficGrouped",
    "audit.evidenceMark",
    "notice.trayRate",
    "notice.minimizedRate",
];

/// Which side stores an item.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChangeSource {
    Settings,
    Preference,
}

/// How the interface words an item's value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ValueFormat {
    /// Booleans show on/off; everything else uses the generic form.
    Bool,
    /// A choice whose label key is the template with `{}` replaced by the
    /// saved value, e.g. `settings.theme.{}`.
    Choice(&'static str),
    /// A usage threshold limit object, formatted in the resource's unit.
    Thresholds(&'static str),
    /// A numeric alert threshold, formatted for the metric's unit.
    AlertThreshold(&'static str),
    /// Seconds, worded like the alerts page's duration.
    Seconds,
    /// A reading list, each named by its metric.
    Readings,
    /// A list of process rules, shown as a count.
    Rules,
    /// An optional text value showing `null_label` when unset.
    OptionalText(&'static str),
    /// An optional boolean showing `null_label` when unset (follows Windows).
    OptionalBool(&'static str),
    /// A start page name, or the first page when unset.
    StartPage,
    /// An interval in milliseconds, worded in seconds.
    Interval,
    /// A monitor display device name, or the primary display when empty.
    Display,
    /// Any other value: booleans as on/off, objects and lists summarized.
    Auto,
}

/// The active profile that makes a managed item differ from the default.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProfileRef {
    pub id: String,
    pub preset: String,
    pub name: String,
}

/// One setting or preference that differs from its default.
#[derive(Debug, Clone, PartialEq)]
pub struct ChangedItem {
    pub source: ChangeSource,
    /// The settings path or preference key, as passed to [`reset`].
    pub id: String,
    /// The settings page section, or `components` for the components page.
    pub section: &'static str,
    /// The card's element id, used to scroll to and highlight it.
    pub card: String,
    /// The item's name as a locale key.
    pub label: String,
    /// A locale key for the resource or metric named inside `label`, when the
    /// label contains `{name}`.
    pub label_arg: Option<String>,
    pub value: Value,
    pub default: Value,
    pub format: ValueFormat,
    /// Whether the active profile stores this field.
    pub profile_managed: bool,
    /// Whether the active profile's own value, not a global edit, makes the
    /// current value differ from the default.
    pub from_profile: bool,
    /// The active profile, when `from_profile` is set.
    pub profile: Option<ProfileRef>,
}

/// Why a reset request was refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ResetError {
    UnknownSettingsKey(String),
    UnknownPreferenceKey(String),
}

#[derive(Debug, Clone)]
struct Spec {
    source: ChangeSource,
    id: String,
    section: &'static str,
    card: String,
    label: String,
    label_arg: Option<String>,
    format: ValueFormat,
    profile_managed: bool,
    default: Value,
    effective: Effective,
}

#[derive(Debug, Clone, Copy)]
enum Effective {
    Settings,
    Bool,
    Count,
    Choice(&'static [&'static str]),
    OptionalBool,
    OptionalString(&'static [&'static str]),
    OptionalStringAny,
    Rules,
}

fn spec(
    id: &str,
    section: &'static str,
    card: &str,
    label: &str,
    format: ValueFormat,
    profile_managed: bool,
) -> Spec {
    let defaults = defaults_json();
    let default = get_path(&defaults, id).cloned().unwrap_or(Value::Null);
    Spec {
        source: ChangeSource::Settings,
        id: id.to_owned(),
        section,
        card: card.to_owned(),
        label: label.to_owned(),
        label_arg: None,
        format,
        profile_managed,
        default,
        effective: Effective::Settings,
    }
}

fn pref(
    key: &str,
    section: &'static str,
    card: &str,
    label: &str,
    format: ValueFormat,
    default: Value,
    effective: Effective,
) -> Spec {
    Spec {
        source: ChangeSource::Preference,
        id: key.to_owned(),
        section,
        card: card.to_owned(),
        label: label.to_owned(),
        label_arg: None,
        format,
        profile_managed: false,
        default,
        effective,
    }
}

fn defaults_json() -> Value {
    serde_json::to_value(Settings::default()).unwrap_or(Value::Null)
}

/// Every item the changed-settings view can show, in the order of the pages.
#[allow(clippy::vec_init_then_push)]
fn catalog() -> Vec<Spec> {
    use ValueFormat::*;
    let mut specs = Vec::new();
    // Language and appearance.
    specs.push(spec(
        "language",
        "language",
        "language",
        "settings.language.title",
        Choice("common.languageName.{}"),
        false,
    ));
    specs.push(spec(
        "theme",
        "language",
        "theme",
        "settings.theme.title",
        Choice("settings.theme.{}"),
        false,
    ));
    specs.push(pref(
        "navPosition",
        "language",
        "navigation",
        "settings.navigation.title",
        Choice("settings.navigation.{}"),
        json!("top"),
        Effective::Choice(&["top", "side"]),
    ));
    specs.push(pref(
        "uiScale",
        "language",
        "ui-scale",
        "settings.appearance.scaleTitle",
        Auto,
        json!(100),
        Effective::Count,
    ));
    specs.push(pref(
        "fontSize",
        "language",
        "font-size",
        "settings.appearance.fontTitle",
        Auto,
        json!(13),
        Effective::Count,
    ));
    specs.push(pref(
        "fontFamily",
        "language",
        "fontFamily",
        "settings.appearance.fontFamilyTitle",
        Choice("settings.appearance.fontFamily{}"),
        json!("system"),
        Effective::Choice(&["system", "pretendard", "freesentation"]),
    ));
    specs.push(spec(
        "thresholds.heat",
        "language",
        "heatEmphasis",
        "settings.appearance.heat.title",
        Choice("settings.appearance.heat.{}"),
        true,
    ));
    specs.push(pref(
        "vitalsMode",
        "language",
        "vitalsMode",
        "settings.vitals.title",
        Choice("settings.vitals.{}"),
        json!("auto"),
        Effective::Choice(&["auto", "show", "hide"]),
    ));
    specs.push(pref(
        "processVisibility",
        "language",
        "processVisibility",
        "settings.visibility.title",
        Auto,
        visibility_defaults(),
        Effective::Rules,
    ));
    specs.push(pref(
        "groupByUser",
        "language",
        "groupByUser",
        "settings.userGroups.title",
        Choice("settings.userGroups.{}"),
        json!("auto"),
        Effective::Choice(&["auto", "on", "off"]),
    ));
    specs.push(pref(
        "treeDepth",
        "language",
        "treeDepth",
        "settings.treeDepth.title",
        Choice("settings.treeDepth.{}"),
        json!("off"),
        Effective::Choice(&["off", "1", "2", "3"]),
    ));
    specs.push(pref(
        "holdOrderOnHover",
        "language",
        "holdOrder",
        "settings.holdOrder.title",
        Bool,
        json!(true),
        Effective::Bool,
    ));
    specs.push(pref(
        "containers.page",
        "language",
        "containersPage",
        "settings.containers.title",
        Bool,
        json!(false),
        Effective::Bool,
    ));
    specs.push(pref(
        "audit.page",
        "language",
        "auditPage",
        "settings.audit.title",
        Bool,
        json!(true),
        Effective::Bool,
    ));
    specs.push(pref(
        "logs.page",
        "language",
        "logsPage",
        "settings.logs.title",
        Bool,
        json!(true),
        Effective::Bool,
    ));
    specs.push(pref(
        "devices.page",
        "language",
        "devicesPage",
        "settings.devices.title",
        Bool,
        json!(true),
        Effective::Bool,
    ));
    specs.push(pref(
        "devices.dropout",
        "language",
        "devicesDropout",
        "settings.devices.dropout.title",
        Bool,
        json!(false),
        Effective::Bool,
    ));
    // Startup and the tray's settings on the components page.
    specs.push(pref(
        "startPage",
        "startup",
        "startPage",
        "settings.startup.startPage.title",
        StartPage,
        Value::Null,
        Effective::OptionalStringAny,
    ));
    specs.push(spec(
        "closeToTray",
        "components",
        "closeToTray",
        "settings.startup.closeToTray.title",
        Bool,
        true,
    ));
    specs.push(spec(
        "trayIcon",
        "components",
        "trayIcon",
        "components.tray.icon.title",
        Choice("components.tray.icon.{}"),
        true,
    ));
    specs.push(spec(
        "trayMetric",
        "components",
        "trayMetric",
        "components.tray.metric.title",
        Choice("components.metric.{}.name"),
        true,
    ));
    specs.push(spec(
        "trayCard",
        "components",
        "trayCard",
        "components.tray.card.title",
        Bool,
        true,
    ));
    specs.push(spec(
        "trayMenu",
        "components",
        "trayMenu",
        "components.tray.menu.title",
        Choice("components.tray.menu.{}"),
        true,
    ));
    specs.push(pref(
        "trayPage",
        "components",
        "trayPage",
        "settings.startup.trayPage.title",
        Choice("settings.startup.trayPage.{}"),
        json!("current"),
        Effective::Choice(&["current", "default"]),
    ));
    specs.push(pref(
        "star.remind",
        "update",
        "starReminder",
        "settings.update.star.title",
        Bool,
        json!(true),
        Effective::Bool,
    ));
    // Desktop and taskbar monitors.
    specs.push(spec(
        "desktopMonitor.enabled",
        "components",
        "desktopMonitor",
        "components.desktop.title",
        Bool,
        true,
    ));
    specs.push(spec(
        "desktopMonitor.metrics",
        "components",
        "desktopMetrics",
        "components.metrics.title",
        Readings,
        true,
    ));
    specs.push(spec(
        "desktopMonitor.topmost",
        "components",
        "desktopTopmost",
        "components.desktop.topmost.title",
        Bool,
        true,
    ));
    specs.push(spec(
        "desktopMonitor.locked",
        "components",
        "desktopLocked",
        "components.desktop.locked.title",
        Bool,
        true,
    ));
    specs.push(spec(
        "desktopMonitor.clickThrough",
        "components",
        "desktopClickThrough",
        "components.desktop.clickThrough.title",
        Bool,
        true,
    ));
    specs.push(spec(
        "desktopMonitor.autoHideFullscreen",
        "components",
        "desktopAutoHide",
        "components.desktop.autoHide.title",
        Bool,
        true,
    ));
    specs.push(spec(
        "desktopMonitor.opacity",
        "components",
        "desktopOpacity",
        "components.desktop.opacity.title",
        Auto,
        true,
    ));
    specs.push(spec(
        "desktopMonitor.styles",
        "components",
        "desktopStyles",
        "components.style.title",
        Auto,
        true,
    ));
    specs.push(spec(
        "topProcesses.desktop",
        "components",
        "desktopTopProcesses",
        "components.desktop.top.title",
        Bool,
        false,
    ));
    specs.push(spec(
        "topProcesses.trayCard",
        "components",
        "trayCardProcesses",
        "components.tray.card.processes.title",
        Bool,
        false,
    ));
    specs.push(spec(
        "topProcesses.metric",
        "components",
        "desktopTopMetric",
        "components.desktop.top.metric.title",
        Choice("common.resource.{}"),
        false,
    ));
    specs.push(spec(
        "taskbarMonitor.enabled",
        "components",
        "taskbarMonitor",
        "components.taskbar.title",
        Bool,
        true,
    ));
    specs.push(spec(
        "taskbarMonitor.metrics",
        "components",
        "taskbarMetrics",
        "components.metrics.title",
        Readings,
        true,
    ));
    specs.push(spec(
        "taskbarMonitor.place",
        "components",
        "taskbarPlace",
        "components.taskbar.place.title",
        Choice("components.taskbar.place.{}"),
        true,
    ));
    specs.push(spec(
        "taskbarMonitor.style",
        "components",
        "taskbarStyle",
        "components.taskbar.style.title",
        Choice("components.taskbar.style.{}"),
        true,
    ));
    specs.push(spec(
        "taskbarMonitor.monitor",
        "components",
        "taskbarMonitorDisplay",
        "components.taskbar.monitor.title",
        Display,
        true,
    ));
    specs.push(spec(
        "taskbarMonitor.contrast",
        "components",
        "taskbarContrast",
        "components.taskbar.contrast.title",
        Choice("components.taskbar.contrast.{}"),
        true,
    ));
    specs.push(spec(
        "taskbarMonitor.textColor",
        "components",
        "taskbarMonitorColors",
        "components.taskbar.contrast.textColor",
        OptionalText("components.taskbar.contrast.auto"),
        true,
    ));
    specs.push(spec(
        "taskbarMonitor.backgroundColor",
        "components",
        "taskbarMonitorColors",
        "components.taskbar.contrast.backgroundColor",
        OptionalText("components.taskbar.contrast.auto"),
        true,
    ));
    specs.push(spec(
        "taskbarMonitor.backgroundOpacity",
        "components",
        "taskbarMonitorColors",
        "components.taskbar.contrast.opacity",
        Auto,
        true,
    ));
    specs.push(spec(
        "taskbarMonitor.styles",
        "components",
        "taskbarStyles",
        "components.style.title",
        Auto,
        true,
    ));
    // Keyboard shortcuts.
    specs.push(spec(
        "hotkey",
        "hotkey",
        "hotkey",
        "settings.hotkey.title",
        Auto,
        false,
    ));
    specs.push(spec(
        "hotkeyEnabled",
        "hotkey",
        "hotkey",
        "settings.hotkey.title",
        Bool,
        false,
    ));
    specs.push(spec(
        "killHotkey",
        "hotkey",
        "killHotkey",
        "settings.hotkey.killHotkey.title",
        Auto,
        false,
    ));
    specs.push(spec(
        "killHotkeyEnabled",
        "hotkey",
        "killHotkey",
        "settings.hotkey.killHotkey.title",
        Bool,
        false,
    ));
    for (field, label, card) in [
        (
            "micMuteHotkey",
            "settings.hotkey.micMute.title",
            "micMuteHotkey",
        ),
        (
            "nextPlaybackHotkey",
            "settings.hotkey.nextPlayback.title",
            "nextPlaybackHotkey",
        ),
        (
            "nextRecordingHotkey",
            "settings.hotkey.nextRecording.title",
            "nextRecordingHotkey",
        ),
    ] {
        specs.push(spec(field, "hotkey", card, label, Auto, false));
        specs.push(spec(
            &format!("{field}Enabled"),
            "hotkey",
            card,
            label,
            Bool,
            false,
        ));
    }
    specs.push(pref(
        "motion.window",
        "motion",
        "windowMotion",
        "settings.motion.window.title",
        OptionalBool("settings.changed.followSystem"),
        Value::Null,
        Effective::OptionalBool,
    ));
    specs.push(pref(
        "motion.ui",
        "motion",
        "uiMotion",
        "settings.motion.ui.title",
        OptionalBool("settings.changed.followSystem"),
        Value::Null,
        Effective::OptionalBool,
    ));
    specs.push(pref(
        "processChanges",
        "motion",
        "processChanges",
        "settings.motion.processChanges.title",
        Bool,
        json!(true),
        Effective::Bool,
    ));
    specs.push(pref(
        "motion.chartMode",
        "motion",
        "chartMode",
        "settings.motion.chart.title",
        OptionalText("settings.changed.followSystem"),
        Value::Null,
        Effective::OptionalString(&["fluid", "balanced", "pixel", "off"]),
    ));
    specs.push(pref(
        "chartGrid",
        "motion",
        "chartGrid",
        "settings.motion.chartGrid.title",
        Bool,
        json!(false),
        Effective::Bool,
    ));
    specs.push(spec(
        "hardwareAcceleration",
        "motion",
        "hardwareAcceleration",
        "settings.motion.acceleration.title",
        Bool,
        false,
    ));
    // Privileges.
    specs.push(spec(
        "kernelSensors",
        "privilege",
        "kernelSensors",
        "settings.sensors.title",
        Bool,
        false,
    ));
    // Data and history.
    specs.push(pref(
        "interval",
        "data",
        "interval",
        "shell.interval.label",
        Interval,
        json!(1000),
        Effective::Count,
    ));
    specs.push(spec(
        "minimizedInterval",
        "data",
        "minimizedInterval",
        "settings.data.minimized.title",
        Interval,
        true,
    ));
    specs.push(spec(
        "trayInterval",
        "components",
        "trayInterval",
        "settings.data.tray.title",
        Interval,
        true,
    ));
    specs.push(pref(
        "memory.releaseHidden",
        "data",
        "releaseHidden",
        "settings.data.releaseHidden.title",
        Auto,
        json!(10),
        Effective::Count,
    ));
    specs.push(pref(
        "netUnit",
        "data",
        "netUnit",
        "settings.data.netUnit.title",
        Choice("settings.changed.netUnit.{}"),
        json!("bytes"),
        Effective::Choice(&["bytes", "bits"]),
    ));
    specs.push(pref(
        "diskUnit",
        "data",
        "diskUnit",
        "settings.data.diskUnit.title",
        Choice("settings.changed.diskUnit.{}"),
        json!("auto"),
        Effective::Choice(&["auto", "MB", "MiB", "GB", "GiB"]),
    ));
    specs.push(spec(
        "history",
        "data",
        "history",
        "settings.data.history.title",
        Bool,
        true,
    ));
    // Rules, alerts and usage thresholds.
    specs.push(spec(
        "rules",
        "rules",
        "rules",
        "settings.rules.title",
        Rules,
        true,
    ));
    for resource in goodgood_core::thresholds::UsageResource::ALL {
        let mut s = spec(
            &format!("thresholds.{}", resource.key()),
            "rules",
            &format!("threshold-{}", resource.key()),
            "settings.thresholds.resourceTitle",
            Thresholds(resource.key()),
            true,
        );
        s.label_arg = Some(format!("settings.thresholds.{}", resource.key()));
        specs.push(s);
    }
    specs.push(spec(
        "alerts.enabled",
        "rules",
        "alerts-enabled",
        "shell.alerts.enable.title",
        Bool,
        true,
    ));
    specs.push(spec(
        "alerts.history",
        "rules",
        "alerts-history",
        "shell.alerts.history.title",
        Bool,
        true,
    ));
    specs.push(spec(
        "alerts.quietHours.enabled",
        "rules",
        "alerts-quiet-hours",
        "shell.alerts.quietHours.title",
        Bool,
        true,
    ));
    specs.push(spec(
        "alerts.quietHours.startHour",
        "rules",
        "alerts-quiet-hours",
        "shell.alerts.quietHours.start",
        Auto,
        true,
    ));
    specs.push(spec(
        "alerts.quietHours.endHour",
        "rules",
        "alerts-quiet-hours",
        "shell.alerts.quietHours.end",
        Auto,
        true,
    ));
    specs.push(spec(
        "alerts.temperatureSource",
        "rules",
        "alerts-temperature-source",
        "shell.alerts.temperatureSource.title",
        Choice("shell.alerts.temperatureSource.{}"),
        true,
    ));
    specs.push(spec(
        "alerts.sound",
        "notifications",
        "alertsSound",
        "shell.alerts.behavior.sound.title",
        Bool,
        true,
    ));
    specs.push(spec(
        "alerts.holdFullscreen",
        "notifications",
        "alertsHoldFullscreen",
        "shell.alerts.behavior.holdFullscreen.title",
        Bool,
        true,
    ));
    specs.push(spec(
        "alerts.displayDuration",
        "notifications",
        "alertsDisplayDuration",
        "shell.alerts.behavior.displayDuration.title",
        Choice("shell.alerts.behavior.displayDuration.{}"),
        true,
    ));
    for (index, metric) in goodgood_core::alerts::AlertMetric::ALL
        .into_iter()
        .enumerate()
    {
        let bound = goodgood_core::alerts::usage_bindings()
            .iter()
            .any(|(bound, _)| *bound == metric);
        let card = format!("alert-rule-{}", metric.key());
        let name = format!("shell.alerts.metrics.{}.name", metric.key());
        if !bound {
            let mut threshold = spec(
                &format!("alerts.rules.{index}.threshold"),
                "rules",
                &card,
                &name,
                AlertThreshold(metric.key()),
                true,
            );
            threshold.label_arg = None;
            specs.push(threshold);
        }
        let mut duration = spec(
            &format!("alerts.rules.{index}.minDurationSecs"),
            "rules",
            &card,
            "settings.changed.alertDuration",
            Seconds,
            true,
        );
        duration.label_arg = Some(name);
        specs.push(duration);
    }
    // Updates.
    specs.push(spec(
        "updateCheck",
        "update",
        "updateCheck",
        "settings.update.auto.title",
        Bool,
        false,
    ));
    specs.push(spec(
        "updateAutoInstall",
        "update",
        "updateAutoInstall",
        "settings.update.autoInstall.title",
        Bool,
        false,
    ));
    specs.push(spec(
        "updateChannel",
        "update",
        "updateChannel",
        "settings.update.channel.label",
        Choice("settings.update.channel.{}"),
        false,
    ));
    specs.push(spec(
        "whatsNew",
        "update",
        "whatsNew",
        "settings.update.whatsNew.title",
        Bool,
        false,
    ));
    // AI access.
    specs.push(pref(
        "aiAccess",
        "aiAccess",
        "aiAccess",
        "aiAccess.allow.title",
        Bool,
        json!(false),
        Effective::Bool,
    ));
    specs.push(pref(
        "aiAccessProcessSettings",
        "aiAccess",
        "aiAccessProcessSettings",
        "aiAccess.actions.processSettings.title",
        Bool,
        json!(false),
        Effective::Bool,
    ));
    specs.push(pref(
        "aiAccessTerminate",
        "aiAccess",
        "aiAccessTerminate",
        "aiAccess.actions.terminate.title",
        Bool,
        json!(false),
        Effective::Bool,
    ));
    specs
}

fn visibility_defaults() -> Value {
    json!({
        "keep": [
            "cmd.exe",
            "conhost.exe",
            "explorer.exe",
            "openconsole.exe",
            "powershell.exe",
            "pwsh.exe",
        ],
        "hide": [],
    })
}

/// Every catalog entry id, for validation and tests.
pub fn settings_ids() -> Vec<String> {
    catalog()
        .into_iter()
        .filter(|s| s.source == ChangeSource::Settings)
        .map(|s| s.id)
        .collect()
}

pub fn preference_keys() -> Vec<String> {
    catalog()
        .into_iter()
        .filter(|s| s.source == ChangeSource::Preference)
        .map(|s| s.id)
        .collect()
}

fn get_path<'a>(value: &'a Value, path: &str) -> Option<&'a Value> {
    let mut current = value;
    for segment in path.split('.') {
        current = match current {
            Value::Object(map) => map.get(segment)?,
            Value::Array(items) => items.get(segment.parse::<usize>().ok()?)?,
            _ => return None,
        };
    }
    Some(current)
}

fn set_path(value: &mut Value, path: &str, replacement: Value) -> bool {
    let mut segments = path.split('.').peekable();
    let mut current = value;
    while let Some(segment) = segments.next() {
        if segments.peek().is_none() {
            return match current {
                Value::Object(map) => {
                    if !map.contains_key(segment) {
                        return false;
                    }
                    map.insert(segment.to_owned(), replacement);
                    true
                }
                Value::Array(items) => match segment.parse::<usize>() {
                    Ok(index) if index < items.len() => {
                        items[index] = replacement;
                        true
                    }
                    _ => false,
                },
                _ => false,
            };
        }
        current = match current {
            Value::Object(map) => match map.get_mut(segment) {
                Some(next) => next,
                None => return false,
            },
            Value::Array(items) => match segment.parse::<usize>() {
                Ok(index) if index < items.len() => &mut items[index],
                _ => return false,
            },
            _ => return false,
        };
    }
    false
}

fn values_equal(left: &Value, right: &Value) -> bool {
    match (left, right) {
        (Value::Number(a), Value::Number(b)) => match (a.as_f64(), b.as_f64()) {
            (Some(a), Some(b)) => (a - b).abs() < 1e-9,
            _ => a == b,
        },
        _ => left == right,
    }
}

fn effective_preference(spec: &Spec, stored: Option<&Value>) -> Value {
    let Some(stored) = stored else {
        return spec.default.clone();
    };
    match spec.effective {
        Effective::Bool => stored
            .as_bool()
            .map(Value::Bool)
            .unwrap_or_else(|| spec.default.clone()),
        Effective::Count => stored
            .as_f64()
            .filter(|n| n.is_finite() && n.fract() == 0. && *n >= 0.)
            .map(|n| Value::from(n as u64))
            .filter(|value| match spec.id.as_str() {
                "memory.releaseHidden" => matches!(value.as_u64(), Some(0 | 1 | 10 | 30)),
                _ => true,
            })
            .unwrap_or_else(|| spec.default.clone()),
        Effective::Choice(choices) => stored
            .as_str()
            .filter(|value| choices.contains(value))
            .map(|value| Value::String(value.to_owned()))
            .unwrap_or_else(|| spec.default.clone()),
        Effective::OptionalBool => match stored {
            Value::Bool(on) => Value::Bool(*on),
            _ => Value::Null,
        },
        Effective::OptionalString(choices) => stored
            .as_str()
            .filter(|value| choices.contains(value))
            .map(|value| Value::String(value.to_owned()))
            .unwrap_or(Value::Null),
        Effective::OptionalStringAny => match stored {
            Value::String(value) if !value.is_empty() => Value::String(value.clone()),
            _ => Value::Null,
        },
        Effective::Rules => normalize_rules(stored),
        Effective::Settings => stored.clone(),
    }
}

fn normalize_rules(value: &Value) -> Value {
    let defaults = visibility_defaults();
    let Value::Object(map) = value else {
        return defaults;
    };
    let list = |key: &str| -> Option<Vec<String>> {
        map.get(key).and_then(|value| {
            value.as_array().map(|items| {
                let mut names: Vec<String> = items
                    .iter()
                    .filter_map(Value::as_str)
                    .map(|name| name.to_lowercase())
                    .collect();
                names.sort();
                names.dedup();
                names
            })
        })
    };
    let keep = list("keep").unwrap_or_else(|| {
        defaults["keep"]
            .as_array()
            .unwrap_or(&Vec::new())
            .iter()
            .filter_map(Value::as_str)
            .map(str::to_owned)
            .collect()
    });
    let hide = list("hide").unwrap_or_default();
    json!({"keep": keep, "hide": hide})
}

/// The changed items of `settings` and `preferences`, in page order.
pub fn changed_items(settings: &Settings, preferences: &Preferences) -> Vec<ChangedItem> {
    let defaults = defaults_json();
    let current = serde_json::to_value(settings).unwrap_or(Value::Null);
    let active = settings
        .profiles
        .iter()
        .find(|profile| profile.id == settings.active_profile);
    let profile_values =
        active.map(|profile| serde_json::to_value(&profile.values).unwrap_or(Value::Null));
    let profile_ref = active.map(|profile| ProfileRef {
        id: profile.id.clone(),
        preset: profile.preset.clone(),
        name: profile.name.clone(),
    });
    let mut items = Vec::new();
    for entry in catalog() {
        let (default, value, from_profile) = match entry.source {
            ChangeSource::Settings => {
                let Some(default) = get_path(&defaults, &entry.id).cloned() else {
                    continue;
                };
                let value = get_path(&current, &entry.id)
                    .cloned()
                    .unwrap_or(Value::Null);
                let from_profile = entry.profile_managed
                    && profile_values.as_ref().is_some_and(|values| {
                        get_path(values, &entry.id)
                            .is_some_and(|profile_value| !values_equal(profile_value, &default))
                    });
                (default, value, from_profile)
            }
            ChangeSource::Preference => {
                let stored = preferences.get(&entry.id);
                let value = effective_preference(&entry, stored);
                (entry.default.clone(), value, false)
            }
        };
        if values_equal(&value, &default) {
            continue;
        }
        items.push(ChangedItem {
            source: entry.source,
            id: entry.id,
            section: entry.section,
            card: entry.card,
            label: entry.label,
            label_arg: entry.label_arg,
            value,
            default,
            format: entry.format,
            profile_managed: entry.profile_managed,
            from_profile,
            profile: if from_profile {
                profile_ref.clone()
            } else {
                None
            },
        });
    }
    items
}

/// Resets the named settings paths to their defaults and keeps the active
/// profile's saved copy in step with the effective settings. An unknown key
/// refuses the whole request, leaving `settings` untouched.
pub fn reset_settings(settings: &mut Settings, ids: &[String]) -> Result<usize, ResetError> {
    let specs = catalog();
    for id in ids {
        if !specs
            .iter()
            .any(|spec| spec.source == ChangeSource::Settings && spec.id == *id)
        {
            return Err(ResetError::UnknownSettingsKey(id.clone()));
        }
    }
    if ids.is_empty() {
        return Ok(0);
    }
    let defaults = defaults_json();
    let mut current = serde_json::to_value(&*settings).unwrap_or(Value::Null);
    let mut changed = 0;
    for id in ids {
        let Some(default) = get_path(&defaults, id).cloned() else {
            continue;
        };
        if get_path(&current, id).is_some_and(|value| values_equal(value, &default)) {
            continue;
        }
        if set_path(&mut current, id, default) {
            changed += 1;
        }
    }
    if changed == 0 {
        return Ok(0);
    }
    let mut next: Settings = serde_json::from_value(current)
        .map_err(|_| ResetError::UnknownSettingsKey(String::new()))?;
    // Keeps derived values consistent (usage alert thresholds follow the
    // shared thresholds) and persists the reset in the active profile.
    next.migrate();
    next.sync_active_profile();
    *settings = next;
    Ok(changed)
}

/// Removes the named preference keys so their defaults apply again. An
/// unknown key refuses the whole request, leaving `preferences` untouched.
pub fn reset_preferences(
    preferences: &mut Preferences,
    keys: &[String],
) -> Result<usize, ResetError> {
    let specs = catalog();
    for key in keys {
        if !specs
            .iter()
            .any(|spec| spec.source == ChangeSource::Preference && spec.id == *key)
        {
            return Err(ResetError::UnknownPreferenceKey(key.clone()));
        }
    }
    let mut changed = 0;
    for key in keys {
        if preferences.remove(key).is_some() {
            changed += 1;
        }
    }
    Ok(changed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::{Language, Metric, Reading, Theme, TrayIcon, profiles};
    use goodgood_core::thresholds::UsageResource;

    #[test]
    fn defaults_have_no_changed_items() {
        let settings = Settings::default();
        assert!(changed_items(&settings, &Preferences::new()).is_empty());
    }

    #[test]
    fn only_changed_settings_and_preferences_are_listed() {
        let mut settings = Settings {
            theme: Theme::Dark,
            close_to_tray: false,
            tray_icon: TrayIcon::Number,
            hardware_acceleration: false,
            ..Settings::default()
        };
        settings.thresholds.limits_mut(UsageResource::Cpu).danger = 75.;
        let mut preferences = Preferences::new();
        preferences.insert("fontSize".into(), json!(16));
        preferences.insert("netUnit".into(), json!("bits"));
        preferences.insert("motion.ui".into(), json!(false));
        // A damaged value reads as its default and is not reported.
        preferences.insert("audit.page".into(), json!("not a boolean"));
        preferences.insert("memory.releaseHidden".into(), json!(7));

        let items = changed_items(&settings, &preferences);
        let ids: Vec<&str> = items.iter().map(|item| item.id.as_str()).collect();
        assert_eq!(
            ids,
            vec![
                "theme",
                "fontSize",
                "closeToTray",
                "trayIcon",
                "motion.ui",
                "hardwareAcceleration",
                "netUnit",
                "thresholds.cpu",
            ]
        );
        let by_id = |id: &str| items.iter().find(|item| item.id == id).unwrap();
        assert_eq!(by_id("theme").value, json!("dark"));
        assert_eq!(by_id("theme").default, json!("system"));
        assert_eq!(by_id("theme").card, "theme");
        assert_eq!(by_id("theme").section, "language");
        assert_eq!(by_id("fontSize").source, ChangeSource::Preference);
        assert_eq!(by_id("netUnit").value, json!("bits"));
        assert_eq!(by_id("netUnit").default, json!("bytes"));
        assert_eq!(
            by_id("thresholds.cpu").label,
            "settings.thresholds.resourceTitle"
        );
        assert_eq!(
            by_id("thresholds.cpu").label_arg.as_deref(),
            Some("settings.thresholds.cpu")
        );
        assert_eq!(by_id("thresholds.cpu").card, "threshold-cpu");
        assert!(by_id("thresholds.cpu").profile_managed);
        assert!(!by_id("theme").profile_managed);
        assert_eq!(by_id("trayIcon").section, "components");
        assert_eq!(by_id("trayIcon").card, "trayIcon");
    }

    #[test]
    fn resetting_restores_defaults_and_keeps_other_changes() {
        let mut alerts = goodgood_core::alerts::AlertsSettings::default();
        if let Some(rule) = alerts
            .rules
            .iter_mut()
            .find(|rule| rule.metric == goodgood_core::alerts::AlertMetric::CpuUsage)
        {
            rule.min_duration_secs = 30;
        }
        let mut settings = Settings {
            theme: Theme::Dark,
            language: Language::Locale(goodgood_core::i18n::Locale::EnUs),
            close_to_tray: false,
            alerts,
            ..Settings::default()
        };
        settings.thresholds.limits_mut(UsageResource::Cpu).danger = 75.;
        let mut preferences = Preferences::new();
        preferences.insert("fontSize".into(), json!(16));
        preferences.insert("netUnit".into(), json!("bits"));

        if let Some(rule) = settings
            .alerts
            .rules
            .iter_mut()
            .find(|rule| rule.metric == goodgood_core::alerts::AlertMetric::CpuTemperature)
        {
            rule.threshold = 70.;
            rule.min_duration_secs = 20;
        }

        let items = changed_items(&settings, &preferences);
        assert!(
            items
                .iter()
                .any(|item| item.id == "alerts.rules.0.minDurationSecs")
        );
        assert!(
            items
                .iter()
                .any(|item| item.id == "alerts.rules.1.threshold")
        );

        // Resetting the theme and the CPU thresholds leaves the rest alone.
        let reset_count = reset_settings(
            &mut settings,
            &["theme".to_owned(), "thresholds.cpu".to_owned()],
        )
        .unwrap();
        assert_eq!(reset_count, 2);
        assert_eq!(settings.theme, Theme::default());
        assert_eq!(
            settings.language,
            Language::Locale(goodgood_core::i18n::Locale::EnUs)
        );
        assert!(!settings.close_to_tray);
        // The usage alert rule follows the shared threshold back to default.
        let cpu_rule = settings
            .alerts
            .rule(goodgood_core::alerts::AlertMetric::CpuUsage)
            .unwrap();
        assert_eq!(
            cpu_rule.threshold,
            UsageResource::Cpu.default_limits().danger
        );
        // The duration the user set is not part of the threshold reset.
        assert_eq!(cpu_rule.min_duration_secs, 30);
        // The temperature rule is untouched.
        let temp_rule = settings
            .alerts
            .rule(goodgood_core::alerts::AlertMetric::CpuTemperature)
            .unwrap();
        assert_eq!(temp_rule.threshold, 70.);
        assert_eq!(temp_rule.min_duration_secs, 20);

        let mut prefs = preferences.clone();
        assert_eq!(
            reset_preferences(&mut prefs, &["fontSize".to_owned()]).unwrap(),
            1
        );
        assert!(!prefs.contains_key("fontSize"));
        assert_eq!(prefs["netUnit"], json!("bits"));

        // Unknown keys refuse the whole request without changing anything.
        let before = serde_json::to_value(&settings).unwrap();
        assert!(matches!(
            reset_settings(
                &mut settings,
                &["theme".to_owned(), "no.such.setting".to_owned()]
            ),
            Err(ResetError::UnknownSettingsKey(_))
        ));
        assert_eq!(serde_json::to_value(&settings).unwrap(), before);
        let mut untouched = preferences.clone();
        assert!(matches!(
            reset_preferences(&mut untouched, &["no.such.preference".to_owned()]),
            Err(ResetError::UnknownPreferenceKey(_))
        ));
        assert_eq!(untouched, preferences);
    }

    #[test]
    fn resetting_everything_returns_to_defaults() {
        let mut settings = Settings {
            theme: Theme::Dark,
            language: Language::Locale(goodgood_core::i18n::Locale::JaJp),
            close_to_tray: false,
            tray_icon: TrayIcon::Number,
            hardware_acceleration: false,
            ..Settings::default()
        };
        settings.desktop_monitor = crate::settings::DesktopMonitor {
            enabled: true,
            metrics: vec![Reading::from(Metric::Gpu)],
            topmost: false,
            locked: true,
            click_through: true,
            auto_hide_fullscreen: true,
            opacity: 70,
            position: Some([10, 20]),
            styles: Default::default(),
        };
        settings.taskbar_monitor.metrics = vec![Reading::from(Metric::Gpu)];
        settings.taskbar_monitor.text_color = Some("#112233".into());
        settings.update_channel = crate::settings::UpdateChannel::Beta;
        settings.whats_new = false;
        settings.kernel_sensors = true;
        settings.history = false;
        settings.rules = vec![goodgood_core::rules::ProcessRule {
            id: "r".into(),
            name: "a.exe".into(),
            enabled: true,
            ..Default::default()
        }];
        settings.alerts.enabled = true;
        settings.alerts.quiet_hours.enabled = true;
        settings.thresholds.heat = goodgood_core::thresholds::HeatEmphasis::Subtle;
        let mut preferences = Preferences::new();
        for (key, value) in [
            ("uiScale", json!(120)),
            ("fontSize", json!(17)),
            ("navPosition", json!("side")),
            ("netUnit", json!("bits")),
            ("diskUnit", json!("GiB")),
            ("interval", json!(500)),
            ("memory.releaseHidden", json!(30)),
            ("motion.ui", json!(false)),
            ("startPage", json!("history")),
            ("trayPage", json!("default")),
            ("aiAccess", json!(true)),
            (
                "processVisibility",
                json!({"keep": ["a.exe"], "hide": ["b.exe"]}),
            ),
        ] {
            preferences.insert(key.into(), value);
        }
        let ids: Vec<String> = changed_items(&settings, &preferences)
            .into_iter()
            .filter(|item| item.source == ChangeSource::Settings)
            .map(|item| item.id)
            .collect();
        reset_settings(&mut settings, &ids).unwrap();
        let pref_keys: Vec<String> = changed_items(&Settings::default(), &preferences)
            .into_iter()
            .filter(|item| item.source == ChangeSource::Preference)
            .map(|item| item.id)
            .collect();
        assert!(!pref_keys.is_empty());
        reset_preferences(&mut preferences, &pref_keys).unwrap();
        // Everything except the screen position, which is kept.
        assert!(changed_items(&settings, &preferences).is_empty());
        assert_eq!(settings.desktop_monitor.position, Some([10, 20]));
        assert_eq!(settings.language, Language::default());
        assert_eq!(settings.active_profile, profiles::WORK_ID);
    }

    #[test]
    fn profile_managed_items_say_the_active_profile_set_them() {
        let mut settings = Settings::default();
        settings.activate_profile(profiles::GAMING_ID).unwrap();
        settings.sync_active_profile();
        let items = changed_items(&settings, &Preferences::new());
        let tray_icon = items
            .iter()
            .find(|item| item.id == "trayIcon")
            .expect("gaming changes the tray icon");
        assert!(tray_icon.profile_managed);
        assert!(tray_icon.from_profile);
        assert_eq!(
            tray_icon.profile.as_ref().map(|p| p.id.as_str()),
            Some(profiles::GAMING_ID)
        );
        let taskbar = items
            .iter()
            .find(|item| item.id == "taskbarMonitor.enabled")
            .expect("gaming turns the taskbar monitor on");
        assert!(taskbar.from_profile);

        // Resetting the item returns the effective setting and the active
        // profile's stored copy to the default, so switching away and back
        // does not bring the profile's old value back.
        reset_settings(&mut settings, &["trayIcon".to_owned()]).unwrap();
        assert_eq!(settings.tray_icon, TrayIcon::default());
        let gaming = settings
            .profiles
            .iter()
            .find(|profile| profile.id == profiles::GAMING_ID)
            .unwrap();
        assert_eq!(gaming.values.tray_icon, TrayIcon::default());
        assert!(
            !changed_items(&settings, &Preferences::new())
                .iter()
                .any(|item| item.id == "trayIcon")
        );
        // A global setting changed elsewhere is not attributed to the profile.
        let global = Settings {
            hardware_acceleration: false,
            ..Settings::default()
        };
        let items = changed_items(&global, &Preferences::new());
        let accel = items
            .iter()
            .find(|item| item.id == "hardwareAcceleration")
            .unwrap();
        assert!(!accel.profile_managed && !accel.from_profile && accel.profile.is_none());
    }

    #[test]
    fn settings_catalog_covers_every_default_leaf() {
        let defaults = defaults_json();
        let specs = catalog();
        let settings_specs: Vec<&Spec> = specs
            .iter()
            .filter(|spec| spec.source == ChangeSource::Settings)
            .collect();
        let mut leaves = Vec::new();
        collect_leaves(&defaults, "", &mut leaves);
        let mut uncovered = vec![];
        for leaf in leaves {
            let covered = settings_specs
                .iter()
                .any(|spec| path_prefix(&spec.id, &leaf) || path_prefix(&leaf, &spec.id))
                || EXCLUDED_SETTINGS
                    .iter()
                    .any(|excluded| path_prefix(excluded, &leaf) || path_prefix(&leaf, excluded));
            // The leaf of a whole-subtree entry is covered by that entry.
            let covered = covered
                || settings_specs
                    .iter()
                    .any(|spec| spec.id == leaf || leaf.starts_with(&format!("{}.", spec.id)));
            if !covered {
                uncovered.push(leaf);
            }
        }
        assert!(uncovered.is_empty(), "uncovered settings: {uncovered:?}");
        // Every exclusion names a real field.
        for excluded in EXCLUDED_SETTINGS {
            let exists = {
                let mut leaves = Vec::new();
                collect_leaves(&defaults, "", &mut leaves);
                leaves.iter().any(|leaf| {
                    path_prefix(excluded, leaf)
                        || path_prefix(leaf, excluded)
                        || leaf == excluded
                        || leaf.starts_with(&format!("{excluded}."))
                })
            };
            assert!(exists, "exclusion names no default field: {excluded}");
        }
    }

    fn path_prefix(prefix: &str, path: &str) -> bool {
        path == prefix
            || path
                .strip_prefix(prefix)
                .is_some_and(|rest| rest.starts_with('.'))
    }

    fn collect_leaves(value: &Value, prefix: &str, out: &mut Vec<String>) {
        match value {
            Value::Object(map) if !map.is_empty() => {
                for (key, item) in map {
                    let path = if prefix.is_empty() {
                        key.clone()
                    } else {
                        format!("{prefix}.{key}")
                    };
                    collect_leaves(item, &path, out);
                }
            }
            Value::Array(items) if !items.is_empty() => {
                for (index, item) in items.iter().enumerate() {
                    let path = if prefix.is_empty() {
                        index.to_string()
                    } else {
                        format!("{prefix}.{index}")
                    };
                    collect_leaves(item, &path, out);
                }
            }
            _ => out.push(prefix.to_owned()),
        }
    }

    #[test]
    fn preference_catalog_accounts_for_every_portable_preference() {
        let specs = catalog();
        let keys: Vec<String> = specs
            .iter()
            .filter(|spec| spec.source == ChangeSource::Preference)
            .map(|spec| spec.id.clone())
            .collect();
        for key in &keys {
            assert!(
                crate::settings::transfer::portable_preference(key),
                "catalog preference is not portable: {key}"
            );
            assert!(
                !EXCLUDED_PREFERENCES.contains(&key.as_str()),
                "preference is both catalogued and excluded: {key}"
            );
        }
        for key in crate::settings::transfer::ALLOWED_PREFERENCES {
            assert!(
                keys.iter().any(|catalogued| catalogued == key)
                    || EXCLUDED_PREFERENCES.contains(key),
                "portable preference is neither catalogued nor excluded: {key}"
            );
        }
        for key in EXCLUDED_PREFERENCES {
            assert!(
                crate::settings::transfer::ALLOWED_PREFERENCES.contains(key),
                "exclusion is not a portable preference: {key}"
            );
        }
    }

    #[test]
    fn reset_saves_the_settings_and_preferences_files() {
        let directory = std::env::temp_dir().join(format!(
            "goodgood-changed-reset-{}-{}",
            std::process::id(),
            crate::settings::transfer::now_unix_secs()
        ));
        std::fs::create_dir_all(&directory).unwrap();
        let settings_path = directory.join("settings.json");
        let preferences_path = directory.join("preferences.json");
        let store = crate::settings::SettingsStore::load(settings_path.clone());
        store
            .update(|settings| {
                settings.theme = Theme::Dark;
                settings.close_to_tray = false;
            })
            .unwrap();
        let local = Preferences::from([
            ("fontSize".to_owned(), json!(16)),
            ("netUnit".to_owned(), json!("bits")),
            ("page".to_owned(), json!("services")),
        ]);
        crate::preferences::replace(&preferences_path, &local).unwrap();

        let mut next_settings = store.get();
        reset_settings(
            &mut next_settings,
            &["theme".to_owned(), "closeToTray".to_owned()],
        )
        .unwrap();
        let mut next_preferences = local.clone();
        reset_preferences(&mut next_preferences, &["netUnit".to_owned()]).unwrap();
        let plan = crate::settings::transfer::ImportPlan {
            app_version: None,
            exported_at: None,
            settings: next_settings,
            preferences: next_preferences,
            changed_settings: 0,
            changed_preferences: 0,
            rules: 0,
            unknown_keys: 0,
        };
        crate::settings::transfer::save_import(&preferences_path, &plan, &local, |saved| {
            store.update(|current| *current = saved.clone()).map(|_| ())
        })
        .unwrap();

        let reloaded = crate::settings::SettingsStore::load(settings_path).get();
        assert_eq!(reloaded.theme, Theme::default());
        assert!(reloaded.close_to_tray);
        let saved_preferences = crate::preferences::load(&preferences_path).unwrap();
        assert_eq!(saved_preferences.get("fontSize"), Some(&json!(16)));
        assert_eq!(saved_preferences.get("page"), Some(&json!("services")));
        assert!(!saved_preferences.contains_key("netUnit"));
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn alert_rules_and_thresholds_are_catalogued_once_each() {
        let specs = catalog();
        let ids: Vec<&str> = specs
            .iter()
            .filter(|spec| spec.source == ChangeSource::Settings)
            .map(|spec| spec.id.as_str())
            .collect();
        let unique: std::collections::BTreeSet<&str> = ids.iter().copied().collect();
        assert_eq!(ids.len(), unique.len(), "duplicate catalog ids");
        // Usage-bound metrics report their threshold through the shared
        // thresholds, not twice.
        for (index, metric) in goodgood_core::alerts::AlertMetric::ALL
            .into_iter()
            .enumerate()
        {
            let bound = goodgood_core::alerts::usage_bindings()
                .iter()
                .any(|(bound, _)| *bound == metric);
            let threshold = format!("alerts.rules.{index}.threshold");
            assert_eq!(
                ids.contains(&threshold.as_str()),
                !bound,
                "threshold entry for {}",
                metric.key()
            );
            assert!(
                ids.contains(&format!("alerts.rules.{index}.minDurationSecs").as_str()),
                "duration entry for {}",
                metric.key()
            );
        }
        for resource in UsageResource::ALL {
            assert!(ids.contains(&format!("thresholds.{}", resource.key()).as_str()));
        }
    }
}
