//! Portable export and import of GoodGood settings and interface preferences.
//!
//! Only an explicit allow-list of settings enters the file: machine-bound,
//! privilege-related, secret and history data stay out. On import the local
//! machine's excluded values are kept, and the exported value can neither turn
//! on kernel sensors nor background update checks that were off locally.

use std::io::{Read, Write};
use std::path::Path;

use serde::Serialize;
use serde_json::{Map, Value};

use super::Settings;
use crate::preferences::{Preferences, valid_key};

/// The format's name and version written on export and checked on import.
pub const FORMAT_NAME: &str = "goodgood-settings";
pub const FORMAT_VERSION: u64 = 1;
/// Maximum accepted file size on import (1 MiB).
pub const MAX_BYTES: u64 = 1024 * 1024;

/// Names programs that ran on this computer and how the history page sorts
/// them; it travels with the history, not the configuration.
pub const HISTORY_KINDS: &str = "history.kinds";

/// Interface preferences that travel with the configuration file. Only these
/// screen settings are exported and imported; every other key stays on the
/// computer that wrote it.
pub const ALLOWED_PREFERENCES: &[&str] = &[
    "uiScale",
    "fontSize",
    "fontFamily",
    "navPosition",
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
    "interval",
    "processColumns",
    "processColumnPresets",
    "processConditions",
    "processSearchPresets",
    "pinnedProcesses",
    "processPinnedOnly",
    "processVisibility",
    "hideSystem.processes",
    "hideSystem.network",
    "collapsedSections",
    "groupByUser",
    "treeDepth",
    "treeSubtreeSum",
    "holdOrderOnHover",
    "netUnit",
    "diskUnit",
    "motion.ui",
    "motion.window",
    "motion.charts",
    "motion.chartMode",
    "chartGrid",
    "processChanges",
    "startPage",
    "trayPage",
    "vitalsMode",
    "memory.releaseHidden",
    "containers.page",
    "aiAccess",
    "aiAccessProcessSettings",
    "aiAccessTerminate",
    "aiAccessProtectedProcesses",
    "aiAccessTraffic",
    "aiAccessTrafficScopes",
    "containers.grouped",
    "audit.page",
    "logs.page",
    "logPresets",
    "devices.page",
    "devices.view",
    "devices.dropout",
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
    "star.remind",
    "notice.trayRate",
    "notice.minimizedRate",
];

/// Preferences that stay local: paths, watched or pinned targets, recent
/// selections and searches, window placement and history data. A file key
/// here is ignored silently on import instead of being counted as unknown.
pub const EXCLUDED_PREFERENCES: &[&str] = &[
    "window",
    "page",
    "settingsSection",
    "auditBefore",
    "watchProcess",
    HISTORY_KINDS,
    "historyPeak",
    "historyRange",
    "historyMetric",
    "tableSort.history",
    "rowMarks.processes",
    "rowMarks.services",
    "rowMarks.startup",
    "rowMarks.network",
    "rowMarks.connections",
    "rowMarks.containers",
    "rowMarks.history",
    "rowMarks.audit",
    "rowMarks.logs",
    "rowMarks.devices",
    "update.from",
    "update.announced",
    "updateDismissed",
    "star.shown",
    "portable.noticed",
    // Account names, and devices by serial number or adapter ID.
    "collapsedUsers",
    "perfDevice",
    "perfHiddenDevices",
    "perfDeviceOrder",
    "perfDiskOrder",
    "trafficDiagnosis",
    "audit.checkHistory",
    "audit.remedyHistory",
    "audit.savedOutputs",
];

/// Whether an interface preference belongs in the portable file.
pub fn portable_preference(key: &str) -> bool {
    ALLOWED_PREFERENCES.contains(&key)
}

fn excluded_preference(key: &str) -> bool {
    EXCLUDED_PREFERENCES.contains(&key)
}

/// Settings fields that travel with the configuration, in file order.
const ALLOWED_SETTINGS: [&str; 45] = [
    "language",
    "theme",
    "profiles",
    "activeProfile",
    "closeToTray",
    "trayIcon",
    "trayMetric",
    "trayCard",
    "trayMenu",
    "minimizedInterval",
    "trayInterval",
    "desktopMonitor",
    "topProcesses",
    "taskbarMonitor",
    "alerts",
    "thresholds",
    "hotkey",
    "hotkeyEnabled",
    "killHotkey",
    "killHotkeyEnabled",
    "micMuteHotkey",
    "micMuteHotkeyEnabled",
    "nextPlaybackHotkey",
    "nextPlaybackHotkeyEnabled",
    "nextRecordingHotkey",
    "nextRecordingHotkeyEnabled",
    "rules",
    "history",
    "updateCheck",
    "updateAutoInstall",
    "updateChannel",
    "whatsNew",
    "hardwareAcceleration",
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
];
/// Settings fields kept on the local machine and left out of the file. The
/// update download source and proxy keys are from older exports and ignored.
const EXCLUDED_SETTINGS: [&str; 5] = [
    "onboarding",
    "seenVersion",
    "kernelSensors",
    "updateRoute",
    "updateProxy",
];
const ALLOWED_DESKTOP_MONITOR: [&str; 8] = [
    "enabled",
    "metrics",
    "topmost",
    "locked",
    "clickThrough",
    "autoHideFullscreen",
    "opacity",
    "styles",
];
const ALLOWED_TASKBAR_MONITOR: [&str; 10] = [
    "enabled",
    "metrics",
    "place",
    "style",
    "monitor",
    "contrast",
    "textColor",
    "backgroundColor",
    "backgroundOpacity",
    "styles",
];

/// Why reading, checking or writing a configuration file failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TransferError {
    Io {
        kind: std::io::ErrorKind,
        code: Option<i32>,
    },
    TooLarge,
    NotGoodGoodSettings,
    NewerVersion {
        version: u64,
    },
    Corrupt,
}

impl From<std::io::Error> for TransferError {
    fn from(error: std::io::Error) -> Self {
        Self::Io {
            kind: error.kind(),
            code: error.raw_os_error(),
        }
    }
}

impl TransferError {
    /// A stable code the interface and command line translate to their own
    /// messages.
    pub fn code(&self) -> &'static str {
        match self {
            Self::Io { .. } => "io",
            Self::TooLarge => "tooLarge",
            Self::NotGoodGoodSettings => "notGoodGoodSettings",
            Self::NewerVersion { .. } => "newerVersion",
            Self::Corrupt => "corrupt",
        }
    }
}

/// A validated configuration file; nothing local has changed yet.
#[derive(Debug, Clone)]
pub struct ImportedConfig {
    pub app_version: Option<String>,
    pub exported_at: Option<String>,
    /// Why an automatic backup was written (profile switch, import, update,
    /// manual or before restore); none for an ordinary export.
    pub reason: Option<String>,
    pub settings: Settings,
    pub preferences: Preferences,
    pub unknown_keys: usize,
}

impl ImportedConfig {
    pub fn rules(&self) -> usize {
        self.settings.rules.len()
    }
}

/// What an import will change, without touching local state.
#[derive(Debug, Clone)]
pub struct ImportPlan {
    pub app_version: Option<String>,
    pub exported_at: Option<String>,
    pub settings: Settings,
    pub preferences: Preferences,
    pub changed_settings: usize,
    pub changed_preferences: usize,
    pub rules: usize,
    pub unknown_keys: usize,
}

/// The update settings an import changes, for the confirmation box.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateChanges {
    pub channel: bool,
}

impl UpdateChanges {
    pub fn any(&self) -> bool {
        self.channel
    }
}

/// Compares the update check settings after an import with the local ones.
pub fn update_changes(after: &Settings, before: &Settings) -> UpdateChanges {
    UpdateChanges {
        channel: after.update_channel != before.update_channel,
    }
}

/// Why saving an imported configuration did not finish.
#[derive(Debug)]
pub enum ImportSaveError {
    Preferences(std::io::Error),
    Settings(std::io::Error),
    Rollback,
}

/// Saves an import's interface preferences first and then its settings. When
/// the settings write fails, the earlier preferences are put back; if that
/// also fails the caller is told so instead of the rollback failing silently.
pub fn save_import(
    preferences_path: &Path,
    plan: &ImportPlan,
    local_preferences: &Preferences,
    save_settings: impl FnOnce(&Settings) -> std::io::Result<()>,
) -> Result<(), ImportSaveError> {
    crate::preferences::replace(preferences_path, &plan.preferences)
        .map_err(ImportSaveError::Preferences)?;
    if let Err(error) = save_settings(&plan.settings) {
        return match crate::preferences::replace(preferences_path, local_preferences) {
            Ok(()) => Err(ImportSaveError::Settings(error)),
            Err(_) => Err(ImportSaveError::Rollback),
        };
    }
    Ok(())
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ExportedFile<'a> {
    format: &'static str,
    format_version: u64,
    app_version: &'a str,
    exported_at: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    reason: Option<&'a str>,
    settings: Value,
    preferences: Preferences,
}

/// Seconds since the Unix epoch, 0 before it.
pub fn now_unix_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |duration| duration.as_secs())
}

/// Formats a Unix timestamp as an ISO 8601 UTC time, e.g.
/// `2026-12-10T04:00:00Z`.
pub fn format_exported_at(unix_secs: u64) -> String {
    let days = (unix_secs / 86_400) as i64;
    let secs = unix_secs % 86_400;
    let (year, month, day) = civil_from_days(days);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z",
        secs / 3600,
        (secs % 3600) / 60,
        secs % 60
    )
}

/// Days since 1970-01-01 to a proleptic Gregorian date (Howard Hinnant's
/// civil-from-days).
fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let shifted = days + 719_468;
    let era = if shifted >= 0 {
        shifted
    } else {
        shifted - 146_096
    } / 146_097;
    let day_of_era = shifted - era * 146_097;
    let year_of_era =
        (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let year = year_of_era + era * 400;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_prime = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month_prime + 2) / 5 + 1;
    let month = if month_prime < 10 {
        month_prime + 3
    } else {
        month_prime - 9
    };
    (
        if month <= 2 { year + 1 } else { year },
        month as u32,
        day as u32,
    )
}

fn filter_object(value: &Value, allowed: &[&str]) -> Value {
    let Value::Object(map) = value else {
        return value.clone();
    };
    let mut filtered = Map::new();
    for key in allowed {
        if let Some(item) = map.get(*key) {
            filtered.insert((*key).to_owned(), item.clone());
        }
    }
    Value::Object(filtered)
}

fn filter_imported_object(
    value: &Value,
    allowed: &[&str],
    excluded: &[&str],
    unknown: &mut usize,
) -> Value {
    let Value::Object(map) = value else {
        return value.clone();
    };
    let mut filtered = Map::new();
    for (key, item) in map {
        if allowed.contains(&key.as_str()) {
            filtered.insert(key.clone(), item.clone());
        } else if !excluded.contains(&key.as_str()) {
            *unknown += 1;
        }
    }
    Value::Object(filtered)
}

/// Removes the local screen position from each profile's desktop monitor;
/// it belongs to the computer that wrote the file, like the active one's.
fn without_profile_positions(value: &Value) -> Value {
    let Some(items) = value.as_array() else {
        return value.clone();
    };
    Value::Array(
        items
            .iter()
            .map(|profile| {
                let mut profile = profile.clone();
                if let Some(monitor) = profile
                    .pointer_mut("/values/desktopMonitor")
                    .and_then(Value::as_object_mut)
                {
                    monitor.remove("position");
                }
                profile
            })
            .collect(),
    )
}

/// The settings as they enter an export: only allow-listed fields, without
/// the desktop monitor's screen position.
fn portable_settings_value(settings: &Settings) -> serde_json::Result<Value> {
    let saved = serde_json::to_value(settings)?;
    let mut portable = Map::new();
    for key in ALLOWED_SETTINGS {
        let Some(value) = saved.get(key) else {
            continue;
        };
        let value = match key {
            "desktopMonitor" => filter_object(value, &ALLOWED_DESKTOP_MONITOR),
            "taskbarMonitor" => filter_object(value, &ALLOWED_TASKBAR_MONITOR),
            "profiles" => without_profile_positions(value),
            _ => value.clone(),
        };
        portable.insert(key.to_owned(), value);
    }
    Ok(Value::Object(portable))
}

fn portable_preferences(preferences: &Preferences) -> Preferences {
    preferences
        .iter()
        .filter(|(key, _)| valid_key(key) && portable_preference(key))
        .filter_map(|(key, value)| {
            validate_preference(key, value).map(|value| (key.clone(), value))
        })
        .collect()
}

/// Serializes `settings` and `preferences` into a pretty-printed UTF-8 JSON
/// configuration file carrying the format name, version and app version.
pub fn export(
    settings: &Settings,
    preferences: &Preferences,
    app_version: &str,
    exported_at: &str,
) -> serde_json::Result<Vec<u8>> {
    export_with_reason(settings, preferences, app_version, exported_at, None)
}

/// Like [`export`], also recording why an automatic backup was written. The
/// file stays a valid settings export and import file.
pub fn export_with_reason(
    settings: &Settings,
    preferences: &Preferences,
    app_version: &str,
    exported_at: &str,
    reason: Option<&str>,
) -> serde_json::Result<Vec<u8>> {
    let payload = ExportedFile {
        format: FORMAT_NAME,
        format_version: FORMAT_VERSION,
        app_version,
        exported_at,
        reason,
        settings: portable_settings_value(settings)?,
        preferences: portable_preferences(preferences),
    };
    serde_json::to_vec_pretty(&payload)
}

fn parse_settings(raw: &Value, unknown: &mut usize) -> Result<Settings, TransferError> {
    let Some(object) = raw.as_object() else {
        return Err(TransferError::Corrupt);
    };
    let mut filtered = Map::new();
    for (key, value) in object {
        if ALLOWED_SETTINGS.contains(&key.as_str()) {
            let value = match key.as_str() {
                "desktopMonitor" => {
                    filter_imported_object(value, &ALLOWED_DESKTOP_MONITOR, &["position"], unknown)
                }
                "taskbarMonitor" => {
                    filter_imported_object(value, &ALLOWED_TASKBAR_MONITOR, &[], unknown)
                }
                "profiles" => without_profile_positions(value),
                _ => value.clone(),
            };
            filtered.insert(key.clone(), value);
        } else if !EXCLUDED_SETTINGS.contains(&key.as_str()) {
            *unknown += 1;
        }
    }
    let mut settings: Settings =
        serde_json::from_value(Value::Object(filtered)).map_err(|_| TransferError::Corrupt)?;
    settings.migrate();
    Ok(settings)
}

fn boolean(value: &Value) -> Option<Value> {
    value.is_boolean().then(|| value.clone())
}

fn optional_boolean(value: &Value) -> Option<Value> {
    (value.is_null() || value.is_boolean()).then(|| value.clone())
}

fn one_of(value: &Value, choices: &[&str]) -> Option<Value> {
    let text = value.as_str()?;
    choices.contains(&text).then(|| value.clone())
}

fn integer_in(value: &Value, low: i64, high: i64) -> Option<Value> {
    let number = value.as_f64()?;
    (number.is_finite() && number.fract() == 0. && number >= low as f64 && number <= high as f64)
        .then(|| Value::from(number as i64))
}

fn integer_choice(value: &Value, choices: &[i64]) -> Option<Value> {
    let number = value.as_f64()?;
    (number.is_finite()
        && number.fract() == 0.
        && number >= i64::MIN as f64
        && number <= i64::MAX as f64)
        .then_some(number as i64)
        .filter(|number| choices.contains(number))
        .map(Value::from)
}

fn number_in(value: &Value, low: f64, high: f64) -> Option<Value> {
    let number = value.as_f64()?;
    (number.is_finite() && number >= low && number <= high).then(|| value.clone())
}

const PROCESS_COLUMNS: &[&str] = &[
    "name",
    "imageName",
    "pid",
    "ppid",
    "path",
    "description",
    "company",
    "version",
    "signature",
    "architecture",
    "elevated",
    "commandLine",
    "sessionId",
    "createTime",
    "threads",
    "handles",
    "suspended",
    "efficiency",
    "cpu",
    "cpuTime",
    "cpuUserTime",
    "cpuKernelTime",
    "basePriority",
    "mem",
    "workingSet",
    "peakWorkingSet",
    "commit",
    "virtualSize",
    "pageFaults",
    "memoryPriority",
    "diskRead",
    "diskWrite",
    "io",
    "ioRead",
    "ioWrite",
    "ioOther",
    "ioReadTotal",
    "ioWriteTotal",
    "ioOtherTotal",
    "ioPriority",
    "net",
    "netReceived",
    "netSent",
    "gpu",
    "gpuEngine",
    "gpuDedicated",
    "gpuShared",
];

const SERVICES_SORTS: &[&str] = &["display", "name", "kind", "pid", "state", "start", "path"];
const STARTUP_SORTS: &[&str] = &["name", "publisher", "state", "location", "trigger"];
const CONTAINERS_SORTS: &[&str] = &[
    "name", "state", "cpu", "memory", "netRx", "netTx", "blkRead", "blkWrite", "pids", "image",
    "created",
];
const NETWORK_SORTS: &[&str] = &[
    "process",
    "pid",
    "proto",
    "direction",
    "scope",
    "local",
    "lport",
    "remote",
    "rport",
    "service",
    "state",
];
const DEVICES_SORTS: &[&str] = &["name", "kind", "bus", "current", "maximum", "status"];

fn sort_preference(value: &Value, key_name: &str, columns: &[&str]) -> Option<Value> {
    let object = value.as_object()?;
    let key = object.get(key_name)?.as_str()?;
    let descending = object.get("desc")?.as_bool()?;
    if !columns.contains(&key) {
        return None;
    }
    let mut sort = Map::new();
    sort.insert(key_name.to_owned(), Value::String(key.to_owned()));
    sort.insert("desc".to_owned(), Value::Bool(descending));
    Some(Value::Object(sort))
}

fn string_list(value: &Value, allowed: &[&str]) -> Option<Value> {
    let array = value.as_array()?;
    let mut out = Vec::with_capacity(array.len());
    for item in array {
        let text = item.as_str()?;
        if !allowed.contains(&text) {
            return None;
        }
        out.push(Value::String(text.to_owned()));
    }
    Some(Value::Array(out))
}

fn process_columns(value: &Value) -> Option<Value> {
    let object = value.as_object()?;
    let mut out = Map::new();
    for key in ["selected", "order"] {
        if let Some(list) = object.get(key) {
            out.insert(key.to_owned(), string_list(list, PROCESS_COLUMNS)?);
        }
    }
    for key in ["autoWidth", "fullWidth"] {
        if let Some(flag) = object.get(key) {
            out.insert(key.to_owned(), boolean(flag)?);
        }
    }
    for key in ["widths", "overrides"] {
        if let Some(widths) = object.get(key) {
            let widths = widths.as_object()?;
            let mut clean = Map::new();
            for (column, width) in widths {
                if !PROCESS_COLUMNS.contains(&column.as_str()) {
                    return None;
                }
                let width = width.as_f64()?;
                if !width.is_finite() || !(48. ..=1200.).contains(&width) {
                    return None;
                }
                clean.insert(column.clone(), width.into());
            }
            out.insert(key.to_owned(), Value::Object(clean));
        }
    }
    (!out.is_empty()).then_some(Value::Object(out))
}

fn process_visibility(value: &Value) -> Option<Value> {
    let object = value.as_object()?;
    let mut out = Map::new();
    for key in ["keep", "hide"] {
        let Some(list) = object.get(key) else {
            continue;
        };
        let list = list.as_array()?;
        if list.len() > 128 {
            return None;
        }
        let mut names = Vec::with_capacity(list.len());
        let mut length = 0usize;
        for name in list {
            let name = name.as_str()?;
            length = length.saturating_add(name.len());
            if name.is_empty()
                || name.len() > 260
                || length > 32_768
                || name
                    .chars()
                    .any(|c| c.is_control() || "\\/:*?\"<>|".contains(c))
            {
                return None;
            }
            names.push(Value::String(name.to_owned()));
        }
        out.insert(key.to_owned(), Value::Array(names));
    }
    (!out.is_empty()).then_some(Value::Object(out))
}

fn process_name_list(value: &Value) -> Option<Value> {
    let list = value.as_array()?;
    if list.len() > 100 {
        return None;
    }
    let mut names = Vec::with_capacity(list.len());
    let mut length = 0usize;
    for name in list {
        let name = name.as_str()?;
        length = length.saturating_add(name.len());
        if name.trim().is_empty()
            || name.len() > 260
            || length > 16_384
            || name.chars().any(char::is_control)
        {
            return None;
        }
        names.push(Value::String(name.to_owned()));
    }
    Some(Value::Array(names))
}

fn gpu_engines(value: &Value) -> Option<Value> {
    let object = value.as_object()?;
    let mut out = Map::new();
    for (model, choice) in object {
        if model.is_empty() {
            return None;
        }
        let choice = choice.as_object()?;
        let mut clean = Map::new();
        if let Some(smart) = choice.get("smart") {
            clean.insert("smart".to_owned(), boolean(smart)?);
        }
        if let Some(count) = choice.get("count") {
            clean.insert(
                "count".to_owned(),
                if count.is_null() {
                    Value::Null
                } else {
                    integer_in(count, 1, 1024)?
                },
            );
        }
        if let Some(order) = choice.get("order") {
            let order = order.as_array()?;
            if order.iter().any(|entry| !entry.is_string()) {
                return None;
            }
            clean.insert("order".to_owned(), Value::Array(order.clone()));
        }
        out.insert(model.clone(), Value::Object(clean));
    }
    Some(Value::Object(out))
}

/// Checks one portable preference's value by type and range; invalid values
/// are dropped instead of stored or exported again.
fn validate_preference(key: &str, value: &Value) -> Option<Value> {
    match key {
        "uiScale" => integer_in(value, 80, 150),
        "fontSize" => integer_in(value, 11, 20),
        "fontFamily" => one_of(value, &["system", "pretendard", "freesentation"]),
        "navPosition" => one_of(value, &["top", "side"]),
        "navExpanded" => boolean(value),
        "navWidth" => number_in(value, 150., 320.),
        "detailsPanel" => match value {
            Value::Bool(_) => Some(value.clone()),
            _ => one_of(value, &["open", "auto", "closed"]),
        },
        "detailsWidth" => number_in(value, 300., 560.),
        "perfSideWidth" => number_in(value, 200., 440.),
        "inspectHeight" => number_in(value, 220., 4000.),
        "trafficDetailWidth" => number_in(value, 300., 680.),
        "trafficPort" => {
            crate::traffic::port_from_value(value).map(|port| Value::from(u64::from(port)))
        }
        "view" => one_of(value, &["apps", "tree", "list"]),
        "networkView" => one_of(value, &["connections", "traffic", "debug"]),
        "apiDebugSection" => one_of(value, &["environment", "rules", "breakpoints", "compose"]),
        "networkGrouped" => boolean(value),
        "sort" => sort_preference(value, "key", PROCESS_COLUMNS),
        "tableSort.services" => sort_preference(value, "id", SERVICES_SORTS),
        "tableSort.startup" => sort_preference(value, "id", STARTUP_SORTS),
        "tableSort.containers" => sort_preference(value, "id", CONTAINERS_SORTS),
        "tableSort.network" => sort_preference(value, "id", NETWORK_SORTS),
        "tableSort.devices" => sort_preference(value, "id", DEVICES_SORTS),
        "interval" => integer_choice(value, &[500, 1000, 2000, 5000]),
        "processColumns" => process_columns(value),
        "processColumnPresets" | "processSearchPresets" => {
            let object = value.as_object()?;
            let items = object.get("items")?.as_array()?;
            if items.len() <= 50 && items.iter().all(Value::is_object) && object.len() == 1 {
                Some(value.clone())
            } else {
                None
            }
        }
        "processConditions" => {
            let object = value.as_object()?;
            let active = object.get("active")?.as_array()?;
            let mode = object.get("mode")?.as_str()?;
            if matches!(mode, "hide" | "highlight")
                && active.iter().all(Value::is_string)
                && object.len() == 2
            {
                Some(value.clone())
            } else {
                None
            }
        }
        "pinnedProcesses" => process_name_list(value),
        "processPinnedOnly" => boolean(value),
        "processVisibility" => process_visibility(value),
        "hideSystem.processes" | "hideSystem.network" => boolean(value),
        "collapsedSections" => string_list(value, &["apps", "background", "windows"]),
        "groupByUser" => one_of(value, &["auto", "on", "off"]),
        "treeDepth" => one_of(value, &["off", "1", "2", "3"]),
        "treeSubtreeSum" => boolean(value),
        "holdOrderOnHover" => boolean(value),
        "processChanges" => boolean(value),
        "netUnit" => one_of(value, &["bytes", "bits"]),
        "diskUnit" => one_of(value, &["auto", "MB", "MiB", "GB", "GiB"]),
        "motion.ui" | "motion.window" | "motion.charts" => optional_boolean(value),
        "motion.chartMode" => {
            if value.is_null() {
                Some(Value::Null)
            } else {
                one_of(value, &["fluid", "balanced", "pixel", "off"])
            }
        }
        "chartGrid" => boolean(value),
        "startPage" => {
            if value.is_null() {
                Some(Value::Null)
            } else {
                one_of(
                    value,
                    &[
                        "processes",
                        "performance",
                        "services",
                        "startup",
                        "network",
                        "history",
                    ],
                )
            }
        }
        "trayPage" => one_of(value, &["current", "default"]),
        "vitalsMode" => one_of(value, &["auto", "show", "hide"]),
        "memory.releaseHidden" => integer_choice(value, &[0, 1, 10, 30]),
        "containers.page"
        | "containers.grouped"
        | "audit.page"
        | "logs.page"
        | "devices.page"
        | "aiAccess"
        | "aiAccessProcessSettings"
        | "aiAccessTerminate"
        | "aiAccessTraffic" => boolean(value),
        "aiAccessProtectedProcesses" => process_name_list(value),
        "aiAccessTrafficScopes" => string_list(
            value,
            &[
                "metadata",
                "pathQuery",
                "headers",
                "requestBody",
                "responseBody",
                "sse",
                "wsFrames",
            ],
        ),
        "logPresets" => match value {
            Value::Array(items)
                if items.len() <= 20
                    && items.iter().all(|item| {
                        item.is_object()
                            && item
                                .get("name")
                                .and_then(Value::as_str)
                                .is_some_and(|name| !name.trim().is_empty())
                    }) =>
            {
                Some(value.clone())
            }
            _ => None,
        },
        "devices.view" => one_of(value, &["category", "tree"]),
        "devices.dropout" => boolean(value),
        "services.filter" => one_of(value, &["all", "running", "stopped"]),
        "services.kindFilter" => one_of(value, &["services", "drivers", "all"]),
        "startup.locationFilter" => one_of(
            value,
            &["all", "registry", "folder", "package", "task", "advanced"],
        ),
        "connections.protocolFilter" => one_of(value, &["all", "tcp", "tcp6", "udp", "udp6"]),
        "connections.directionFilter" => one_of(
            value,
            &["all", "listen", "inbound", "outbound", "loopback", "bound"],
        ),
        "connections.scopeFilter" => {
            one_of(value, &["all", "any", "loopback", "private", "public"])
        }
        "connections.filter" => one_of(
            value,
            &[
                "all",
                "listen",
                "established",
                "syn",
                "closing",
                "timeWait",
                "closed",
            ],
        ),
        "cpuMode" => one_of(value, &["overall", "logical"]),
        "cpuPage" | "diskPage" => one_of(value, &["overview", "details"]),
        "cpuCoreGrouping" => one_of(value, &["auto", "kind", "l3", "none"]),
        "memoryView" => one_of(value, &["usage", "treemap"]),
        "coreFilter" => one_of(value, &["all", "p", "e", "lp"]),
        "cpuKernelTime" => boolean(value),
        "gpuEngines" => gpu_engines(value),
        "gpuLayout" => one_of(value, &["grid", "focus", "rows"]),
        "gpuEngineShare" => number_in(value, 0.3, 0.85),
        "overviewHardwareVisible"
        | "overviewTipsExpanded"
        | "trafficGuide"
        | "trafficGrouped"
        | "star.remind"
        | "notice.trayRate"
        | "notice.minimizedRate" => boolean(value),
        "audit.evidenceMark" => {
            if value.is_null() {
                Some(Value::Null)
            } else {
                one_of(value, &["titleBar", "watermark"])
            }
        }
        _ => Some(value.clone()),
    }
}

fn parse_preferences(raw: &Value, unknown: &mut usize) -> Result<Preferences, TransferError> {
    let Some(object) = raw.as_object() else {
        return Err(TransferError::Corrupt);
    };
    let mut preferences = Preferences::new();
    for (key, value) in object {
        if valid_key(key) && portable_preference(key) {
            if let Some(value) = validate_preference(key, value) {
                preferences.insert(key.clone(), value);
            }
        } else if valid_key(key) && !excluded_preference(key) {
            *unknown += 1;
        }
    }
    Ok(preferences)
}

/// Parses and validates a configuration file without changing local state.
pub fn parse(bytes: &[u8]) -> Result<ImportedConfig, TransferError> {
    if bytes.len() as u64 > MAX_BYTES {
        return Err(TransferError::TooLarge);
    }
    let value: Value = serde_json::from_slice(bytes).map_err(|_| {
        if bytes
            .windows(FORMAT_NAME.len())
            .any(|window| window == FORMAT_NAME.as_bytes())
        {
            TransferError::Corrupt
        } else {
            TransferError::NotGoodGoodSettings
        }
    })?;
    let Value::Object(root) = value else {
        return Err(TransferError::NotGoodGoodSettings);
    };
    if root.get("format").and_then(Value::as_str) != Some(FORMAT_NAME) {
        return Err(TransferError::NotGoodGoodSettings);
    }
    let version = match root.get("formatVersion").and_then(Value::as_u64) {
        Some(0) | None => return Err(TransferError::Corrupt),
        Some(version) => version,
    };
    if version > FORMAT_VERSION {
        return Err(TransferError::NewerVersion { version });
    }
    let app_version = match root.get("appVersion") {
        None | Some(Value::Null) => None,
        Some(Value::String(version)) => {
            let trimmed = version.trim();
            (!trimmed.is_empty()).then(|| trimmed.to_owned())
        }
        Some(_) => return Err(TransferError::Corrupt),
    };
    let exported_at = match root.get("exportedAt") {
        None | Some(Value::Null) => None,
        Some(Value::String(stamp)) => {
            let trimmed = stamp.trim();
            (!trimmed.is_empty()).then(|| trimmed.to_owned())
        }
        Some(_) => return Err(TransferError::Corrupt),
    };
    let reason = match root.get("reason") {
        None | Some(Value::Null) => None,
        Some(Value::String(reason)) => {
            let trimmed = reason.trim();
            (!trimmed.is_empty()).then(|| trimmed.to_owned())
        }
        Some(_) => return Err(TransferError::Corrupt),
    };
    let Some(settings_value) = root.get("settings") else {
        return Err(TransferError::Corrupt);
    };
    let mut unknown_keys = 0;
    let settings = parse_settings(settings_value, &mut unknown_keys)?;
    let Some(preferences_value) = root.get("preferences") else {
        return Err(TransferError::Corrupt);
    };
    let preferences = parse_preferences(preferences_value, &mut unknown_keys)?;
    Ok(ImportedConfig {
        app_version,
        exported_at,
        reason,
        settings,
        preferences,
        unknown_keys,
    })
}

/// Reads and validates a configuration file from disk, bounding memory to
/// [`MAX_BYTES`]. Only the failed stage and I/O category are logged.
pub fn read_file(path: &Path) -> Result<ImportedConfig, TransferError> {
    let file = std::fs::File::open(path).map_err(|error| {
        goodgood_core::diagnostics::warn(
            "open settings import file",
            goodgood_core::diagnostics::io(&error),
        );
        TransferError::from(error)
    })?;
    if file.metadata().is_ok_and(|meta| meta.len() > MAX_BYTES) {
        return Err(TransferError::TooLarge);
    }
    let mut bytes = Vec::new();
    file.take(MAX_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| {
            goodgood_core::diagnostics::warn(
                "read settings import file",
                goodgood_core::diagnostics::io(&error),
            );
            TransferError::from(error)
        })?;
    parse(&bytes)
}

/// Writes an exported configuration atomically through a temporary file in
/// the destination directory. Only the failed stage and I/O category are
/// logged.
pub fn write_file(path: &Path, bytes: &[u8]) -> Result<(), TransferError> {
    let mut stage = "create settings export temporary file";
    let result = write_atomic(path, bytes, &mut stage);
    if let Err(error) = &result {
        goodgood_core::diagnostics::warn(stage, goodgood_core::diagnostics::io(error));
    }
    result.map_err(TransferError::from)
}

fn write_atomic(path: &Path, bytes: &[u8], stage: &mut &'static str) -> std::io::Result<()> {
    let parent = path
        .parent()
        .filter(|dir| !dir.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let pid = std::process::id();
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |duration| duration.subsec_nanos());
    let mut created = None;
    for attempt in 0..64u32 {
        let candidate = parent.join(format!(
            ".goodgood-settings-{pid}-{}-{attempt}.tmp",
            nanos.wrapping_add(attempt)
        ));
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&candidate)
        {
            Ok(file) => {
                created = Some((candidate, file));
                break;
            }
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        }
    }
    let Some((temp, mut file)) = created else {
        return Err(std::io::Error::new(
            std::io::ErrorKind::AlreadyExists,
            "temporary file name exhausted",
        ));
    };
    let written = (|| -> std::io::Result<()> {
        *stage = "write temporary settings export file";
        file.write_all(bytes)?;
        *stage = "flush temporary settings export file";
        file.sync_all()
    })();
    drop(file);
    if let Err(error) = written {
        let _ = std::fs::remove_file(&temp);
        return Err(error);
    }
    *stage = "replace settings export file";
    if let Err(error) = std::fs::rename(&temp, path) {
        let _ = std::fs::remove_file(&temp);
        return Err(error);
    }
    Ok(())
}

/// Combines imported settings with the local machine's excluded fields. An
/// import cannot turn on background update checks that were off locally, nor
/// kernel sensors (kept local above).
pub fn merge_settings(imported: &Settings, local: &Settings) -> Settings {
    let mut merged = imported.clone();
    merged.onboarding = local.onboarding;
    merged.seen_version.clone_from(&local.seen_version);
    merged.kernel_sensors = local.kernel_sensors;
    merged.desktop_monitor.position = local.desktop_monitor.position;
    if !local.update_check {
        merged.update_check = false;
    }
    merged
}

/// Combines imported preferences with the local ones that do not travel.
/// Portable preferences omitted from the file return to their defaults; keys
/// outside the allow-list (paths, watched targets, history and so on) stay.
pub fn merge_preferences(imported: &Preferences, local: &Preferences) -> Preferences {
    let mut merged = Preferences::new();
    for (key, value) in local {
        if !portable_preference(key) {
            merged.insert(key.clone(), value.clone());
        }
    }
    for key in ALLOWED_PREFERENCES {
        if let Some(value) = imported
            .get(*key)
            .and_then(|value| validate_preference(key, value))
        {
            merged.insert((*key).to_owned(), value);
        }
    }
    merged
}

fn flatten_leaves(value: &Value, prefix: &str, out: &mut Map<String, Value>) {
    match value {
        Value::Object(map) if !map.is_empty() => {
            for (key, item) in map {
                let path = if prefix.is_empty() {
                    key.clone()
                } else {
                    format!("{prefix}.{key}")
                };
                flatten_leaves(item, &path, out);
            }
        }
        _ => {
            out.insert(prefix.to_owned(), value.clone());
        }
    }
}

fn changed_settings(before: &Settings, after: &Settings) -> usize {
    let before = portable_settings_value(before).unwrap_or(Value::Null);
    let after = portable_settings_value(after).unwrap_or(Value::Null);
    let (mut left, mut right) = (Map::new(), Map::new());
    flatten_leaves(&before, "", &mut left);
    flatten_leaves(&after, "", &mut right);
    left.keys()
        .chain(right.keys())
        .collect::<std::collections::BTreeSet<_>>()
        .into_iter()
        .filter(|key| left.get(*key) != right.get(*key))
        .count()
}

fn changed_preferences(before: &Preferences, after: &Preferences) -> usize {
    before
        .keys()
        .chain(after.keys())
        .collect::<std::collections::BTreeSet<_>>()
        .into_iter()
        .filter(|key| before.get(*key) != after.get(*key))
        .count()
}

/// Plans an import over the local machine's settings and preferences without
/// changing anything, counting what would change.
pub fn plan(
    imported: &ImportedConfig,
    local_settings: &Settings,
    local_preferences: &Preferences,
) -> ImportPlan {
    let settings = merge_settings(&imported.settings, local_settings);
    let preferences = merge_preferences(&imported.preferences, local_preferences);
    ImportPlan {
        app_version: imported.app_version.clone(),
        exported_at: imported.exported_at.clone(),
        changed_settings: changed_settings(local_settings, &settings),
        changed_preferences: changed_preferences(local_preferences, &preferences),
        rules: imported.rules(),
        unknown_keys: imported.unknown_keys,
        settings,
        preferences,
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::path::{Path, PathBuf};

    use goodgood_core::i18n::Locale;
    use goodgood_core::rules::ProcessRule;
    use serde_json::{Value, json};

    use super::*;
    use crate::settings::{
        Language, Metric, TaskbarPlace, TaskbarStyle, Theme, TopProcessMetric, TrayIcon,
        UpdateChannel,
    };

    fn scratch(tag: &str) -> PathBuf {
        let directory = std::env::temp_dir().join(format!(
            "goodgood-transfer-{tag}-{}-{}",
            std::process::id(),
            now_unix_secs()
        ));
        std::fs::create_dir_all(&directory).unwrap();
        directory
    }

    fn rule(id: &str, name: &str) -> ProcessRule {
        ProcessRule {
            id: id.into(),
            name: name.into(),
            enabled: true,
            priority: Some(goodgood_core::actions::Priority::BelowNormal),
            efficiency: Some(true),
            ..Default::default()
        }
    }

    fn custom_local_settings() -> Settings {
        let mut settings = Settings {
            onboarding: 3,
            seen_version: "0.8.0".into(),
            kernel_sensors: true,
            language: Language::Locale(Locale::JaJp),
            ..Settings::default()
        };
        settings.desktop_monitor.position = Some([-1440, 64]);
        settings
    }

    #[test]
    fn exported_at_is_iso_utc() {
        assert_eq!(format_exported_at(0), "1970-01-01T00:00:00Z");
        assert_eq!(format_exported_at(1_796_875_200), "2026-12-10T04:00:00Z");
    }

    #[test]
    fn traffic_rules_breakpoints_and_rewrites_round_trip_separately() {
        let settings = Settings {
            traffic_rules: vec![json!({"name": "diagnosis"})],
            traffic_breakpoints: vec![json!({"name": "breakpoint"})],
            traffic_rewrites: vec![json!({"name": "rewrite", "rules": []})],
            ..Settings::default()
        };
        let bytes = export(
            &settings,
            &BTreeMap::new(),
            "2099.1.0",
            "2026-12-10T04:00:00Z",
        )
        .unwrap();
        let raw: Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(
            raw["settings"]["trafficRules"].as_array().unwrap(),
            &settings.traffic_rules
        );
        assert_eq!(
            raw["settings"]["trafficBreakpoints"].as_array().unwrap(),
            &settings.traffic_breakpoints
        );
        assert_eq!(
            raw["settings"]["trafficRewrites"].as_array().unwrap(),
            &settings.traffic_rewrites
        );
        let imported = parse(&bytes).unwrap();
        assert_eq!(imported.settings.traffic_rules, settings.traffic_rules);
        assert_eq!(
            imported.settings.traffic_breakpoints,
            settings.traffic_breakpoints
        );
        assert_eq!(
            imported.settings.traffic_rewrites,
            settings.traffic_rewrites
        );
    }

    #[test]
    fn export_uses_the_allow_list_and_hides_local_and_secret_values() {
        let mut settings = custom_local_settings();
        settings.theme = Theme::Dark;
        settings.close_to_tray = false;
        settings.desktop_monitor.enabled = true;
        settings.desktop_monitor.opacity = 80;
        settings.top_processes.desktop = true;
        settings.top_processes.tray_card = true;
        settings.top_processes.metric = TopProcessMetric::Gpu;
        settings.taskbar_monitor.style = TaskbarStyle::Figures;
        settings.taskbar_monitor.place = TaskbarPlace::Start;
        settings.tray_icon = TrayIcon::Number;
        settings.history = false;
        let preferences = BTreeMap::from([
            (HISTORY_KINDS.to_owned(), json!({"apps": ["contoso.exe"]})),
            ("historyPeak".to_owned(), json!(1_700_000)),
            ("navPosition".to_owned(), json!("side")),
            ("".to_owned(), json!("dropped")),
            ("auditBefore".to_owned(), json!("C:/Users/me/report.json")),
            ("watchProcess".to_owned(), json!({"name": "contoso.exe"})),
            ("page".to_owned(), json!("settings")),
            ("settingsSection".to_owned(), json!("data")),
            (
                "rowMarks.services".to_owned(),
                json!({"svc": {"note": "x"}}),
            ),
            ("historyRange".to_owned(), json!("6h")),
            ("update.from".to_owned(), json!("1.0.0")),
            ("star.shown".to_owned(), json!("2026-12-10")),
            ("window".to_owned(), json!({"rect": [0, 0, 800, 600]})),
            (
                "collapsedUsers".to_owned(),
                json!(["user:contoso\\someone"]),
            ),
            (
                "perfHiddenDevices".to_owned(),
                json!(["bat:pack|contoso-serial"]),
            ),
            (
                "perfDeviceOrder".to_owned(),
                json!(["bat:pack|contoso-serial"]),
            ),
            ("processColumns".to_owned(), json!({"selected": ["name"]})),
            (
                "tableSort.services".to_owned(),
                json!({"id": "name", "desc": false}),
            ),
            ("netUnit".to_owned(), json!("bits")),
            ("collapsedSections".to_owned(), json!(["apps"])),
            ("containers.page".to_owned(), json!(true)),
            (
                "processVisibility".to_owned(),
                json!({"keep": ["a.exe"], "hide": []}),
            ),
        ]);
        let bytes = export(&settings, &preferences, "2099.1.0", "2026-12-10T04:00:00Z").unwrap();
        let raw: Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(raw["format"], FORMAT_NAME);
        assert_eq!(raw["formatVersion"], 1);
        assert_eq!(raw["appVersion"], "2099.1.0");
        assert_eq!(raw["exportedAt"], "2026-12-10T04:00:00Z");
        let exported = raw["settings"].as_object().unwrap();
        assert_eq!(exported.len(), ALLOWED_SETTINGS.len());
        for key in ALLOWED_SETTINGS {
            assert!(exported.contains_key(key), "missing {key}");
        }
        for key in EXCLUDED_SETTINGS {
            assert!(!exported.contains_key(key), "leaked {key}");
        }
        assert_eq!(exported["theme"], "dark");
        assert_eq!(exported["closeToTray"], false);
        assert!(exported.get("updateProxy").is_none());
        assert!(exported.get("updateRoute").is_none());
        let text = String::from_utf8_lossy(&bytes);
        assert!(!text.contains("secret"));
        assert!(exported["desktopMonitor"].get("position").is_none());
        assert_eq!(exported["desktopMonitor"]["enabled"], true);
        assert_eq!(exported["desktopMonitor"]["opacity"], 80);
        assert_eq!(exported["topProcesses"]["desktop"], true);
        assert_eq!(exported["topProcesses"]["trayCard"], true);
        assert_eq!(exported["topProcesses"]["metric"], "gpu");
        assert_eq!(exported["taskbarMonitor"]["style"], "figures");
        assert_eq!(exported["taskbarMonitor"]["place"], "start");
        let prefs = raw["preferences"].as_object().unwrap();
        assert_eq!(prefs.len(), 7, "{prefs:?}");
        for key in [
            "navPosition",
            "processColumns",
            "tableSort.services",
            "netUnit",
            "collapsedSections",
            "containers.page",
            "processVisibility",
        ] {
            assert!(prefs.contains_key(key), "missing preference {key}");
        }
        for key in [
            "history.kinds",
            "historyPeak",
            "auditBefore",
            "watchProcess",
            "page",
            "settingsSection",
            "rowMarks.services",
            "historyRange",
            "update.from",
            "star.shown",
            "window",
            "collapsedUsers",
            "perfHiddenDevices",
            "perfDeviceOrder",
        ] {
            assert!(!prefs.contains_key(key), "leaked preference {key}");
        }
        assert!(!text.contains("historyPeak"));
        assert!(!text.contains("contoso"));
        let _ = Metric::Cpu;
    }

    #[test]
    fn update_changes_report_only_the_channel() {
        let before = Settings::default();
        let mut after = before.clone();
        assert!(!update_changes(&after, &before).any());
        after.update_channel = UpdateChannel::Beta;
        let changes = update_changes(&after, &before);
        assert!(changes.channel);
        assert!(changes.any());
    }

    #[test]
    fn import_keeps_local_fields_and_blocks_undeclared_privilege_and_update_checks() {
        let mut local = custom_local_settings();
        local.update_check = false;
        local.close_to_tray = false;
        local.rules = vec![rule("old", "old.exe")];
        local.desktop_monitor.enabled = true;
        local.desktop_monitor.opacity = 70;
        let preferences = BTreeMap::from([
            (HISTORY_KINDS.to_owned(), json!({"apps": ["contoso.exe"]})),
            ("historyPeak".to_owned(), json!(1_700_000)),
            ("navPosition".to_owned(), json!("top")),
            ("page".to_owned(), json!("settings")),
            ("auditBefore".to_owned(), json!("C:/Users/me/report.json")),
            ("watchProcess".to_owned(), json!({"name": "contoso.exe"})),
            (
                "rowMarks.services".to_owned(),
                json!({"svc": {"note": "x"}}),
            ),
        ]);
        let file = json!({
            "format": FORMAT_NAME,
            "formatVersion": 1,
            "appVersion": "2026.12.1",
            "exportedAt": "2026-12-10T04:00:00Z",
            "settings": {
                "theme": "light",
                "onboarding": 99,
                "seenVersion": "9.9.9",
                "kernelSensors": false,
                "updateCheck": true,
                "desktopMonitor": {"enabled": false, "position": [500, 600], "future": 1},
                "rules": [{"id":"r1","name":"game.exe","enabled":true,"priority":"high","efficiency":null}],
                "unknownFutureSetting": "ignored"
            },
            "preferences": {
                "navPosition": "side",
                "history.kinds": {"apps": ["other.exe"]},
                "auditBefore": "C:/other/report.json",
                "page": "history",
                "futurePreference": 3
            }
        });
        let imported = parse(&serde_json::to_vec(&file).unwrap()).unwrap();
        assert_eq!(imported.unknown_keys, 3);
        assert_eq!(imported.rules(), 1);
        assert_eq!(imported.preferences["navPosition"], "side");
        assert!(!imported.preferences.contains_key("futurePreference"));
        assert!(!imported.preferences.contains_key("auditBefore"));
        assert!(!imported.preferences.contains_key("page"));
        let planned = plan(&imported, &local, &preferences);
        assert_eq!(planned.settings.theme, Theme::Light);
        // Local-only fields stay.
        assert_eq!(planned.settings.onboarding, 3);
        assert_eq!(planned.settings.seen_version, "0.8.0");
        assert!(planned.settings.kernel_sensors);
        assert_eq!(planned.settings.desktop_monitor.position, Some([-1440, 64]));
        // Cannot enable the background check that was off locally.
        assert!(!planned.settings.update_check);
        // Omitted portable settings return to defaults.
        assert!(planned.settings.close_to_tray);
        assert_eq!(planned.settings.rules.len(), 1);
        assert_eq!(planned.settings.rules[0].name, "game.exe");
        assert!(!planned.settings.desktop_monitor.enabled);
        assert_eq!(planned.settings.desktop_monitor.opacity, 100);
        // Local-only preferences survive; portable imported ones apply; keys
        // outside the allow-list in the file are ignored.
        assert_eq!(planned.preferences["navPosition"], "side");
        assert_eq!(
            planned.preferences[HISTORY_KINDS]["apps"],
            json!(["contoso.exe"])
        );
        assert_eq!(planned.preferences["historyPeak"], 1_700_000);
        assert_eq!(planned.preferences["page"], "settings");
        assert_eq!(
            planned.preferences["auditBefore"],
            "C:/Users/me/report.json"
        );
        assert_eq!(
            planned.preferences["watchProcess"],
            json!({"name": "contoso.exe"})
        );
        assert_eq!(planned.preferences["rowMarks.services"]["svc"]["note"], "x");
        assert!(!planned.preferences.contains_key("futurePreference"));
        assert_eq!(planned.rules, 1);
        assert_eq!(planned.unknown_keys, 3);
        assert!(planned.changed_settings > 0 && planned.changed_preferences > 0);

        // With the check on locally, the file may keep it on or turn it off.
        local.update_check = true;
        let planned = plan(&imported, &local, &preferences);
        assert!(planned.settings.update_check);
    }

    #[test]
    fn rejects_wrong_format_corrupt_files_and_newer_versions() {
        for other in [
            b"".as_slice(),
            b"not json".as_slice(),
            b"[]".as_slice(),
            br#"{"settings": {}, "preferences": {}}"#.as_slice(),
            br#"{"format": "something-else", "formatVersion": 1, "settings": {}, "preferences": {}}"#.as_slice(),
        ] {
            assert_eq!(
                parse(other).unwrap_err(),
                TransferError::NotGoodGoodSettings,
                "{:?}",
                String::from_utf8_lossy(other)
            );
        }
        for bad in [
            json!({"format": FORMAT_NAME, "formatVersion": 0, "settings": {}, "preferences": {}}),
            json!({"format": FORMAT_NAME, "settings": {}, "preferences": {}}),
            json!({"format": FORMAT_NAME, "formatVersion": 1.5, "settings": {}, "preferences": {}}),
            json!({"format": FORMAT_NAME, "formatVersion": 1, "settings": {}, "preferences": {}})
                .as_object()
                .cloned()
                .map(|mut root| {
                    root.remove("preferences");
                    Value::Object(root)
                })
                .unwrap(),
            json!({"format": FORMAT_NAME, "formatVersion": 1, "settings": {}, "preferences": []}),
            json!({"format": FORMAT_NAME, "formatVersion": 1, "settings": {"theme": 7}, "preferences": {}}),
            json!({"format": FORMAT_NAME, "formatVersion": 1, "appVersion": 5, "settings": {}, "preferences": {}}),
        ] {
            assert_eq!(
                parse(&serde_json::to_vec(&bad).unwrap()).unwrap_err(),
                TransferError::Corrupt,
                "{bad}"
            );
        }
        let newer = json!({
            "format": FORMAT_NAME,
            "formatVersion": 99,
            "settings": {},
            "preferences": {}
        });
        assert_eq!(
            parse(&serde_json::to_vec(&newer).unwrap()).unwrap_err(),
            TransferError::NewerVersion { version: 99 }
        );
        assert_eq!(
            parse(br#"{"format": "goodgood-settings", "formatVersion": 1, "settings": {"#)
                .unwrap_err(),
            TransferError::Corrupt
        );
    }

    #[test]
    fn out_of_range_values_follow_the_existing_validation() {
        let file = json!({
            "format": FORMAT_NAME,
            "formatVersion": 1,
            "settings": {
                "minimizedInterval": 3000,
                "trayInterval": 30000,
                "desktopMonitor": {"opacity": 55, "locked": true},
                "hotkey": "",
                "updateRoute": "proxy",
                "updateProxy": "http://not-https.example/"
            },
            "preferences": {}
        });
        let imported = parse(&serde_json::to_vec(&file).unwrap()).unwrap();
        assert_eq!(imported.settings.minimized_interval, 5000);
        assert_eq!(imported.settings.tray_interval, 30_000);
        assert_eq!(imported.settings.desktop_monitor.opacity, 100);
        assert!(imported.settings.desktop_monitor.locked);
        assert_eq!(imported.settings.hotkey, crate::settings::DEFAULT_HOTKEY);
        assert!(!imported.settings.hotkey_enabled);
        // The removed proxy keys of older files are ignored, not unknown.
        assert_eq!(imported.unknown_keys, 0);
    }

    #[test]
    fn invalid_imported_preferences_are_dropped_by_type_and_range() {
        let file = json!({
            "format": FORMAT_NAME,
            "formatVersion": 1,
            "settings": {},
            "preferences": {
                "uiScale": "크게",
                "fontSize": 999,
                "navPosition": "bogus",
                "navWidth": -10,
                "detailsPanel": "bogus",
                "view": "bogus",
                "networkView": "bogus",
                "interval": 1234,
                "collapsedSections": "apps",
                "memory.releaseHidden": -1,
                "devices.view": "bogus",
                "services.filter": "bogus",
                "sort": {"key": "bogus", "desc": true},
                "tableSort.services": {"id": "bogus", "desc": true},
                "processColumns": {"selected": "name"},
                "processVisibility": {"keep": "a.exe"},
                "gpuEngines": "bogus",
                "gpuEngineShare": 5.0,
                "audit.evidenceMark": "bogus",
                "motion.chartMode": "bogus",
                "startPage": "settings",
                "cpuPage": "bogus"
            }
        });
        let imported = parse(&serde_json::to_vec(&file).unwrap()).unwrap();
        assert!(
            imported.preferences.is_empty(),
            "{:?}",
            imported.preferences
        );
        assert_eq!(imported.unknown_keys, 0);
        let local = Preferences::from([
            ("uiScale".to_owned(), json!(125)),
            ("navPosition".to_owned(), json!("top")),
        ]);
        let planned = plan(&imported, &Settings::default(), &local);
        assert!(!planned.preferences.contains_key("uiScale"));
        assert!(!planned.preferences.contains_key("navPosition"));
        assert_eq!(planned.changed_preferences, 2);
    }

    #[test]
    fn every_allowed_preference_has_a_validated_value() {
        let sort = json!({"key": "cpu", "desc": true});
        let table_sort = json!({"id": "name", "desc": false});
        let samples: Vec<(&str, Value)> = vec![
            ("uiScale", json!(125)),
            ("fontSize", json!(13)),
            ("fontFamily", json!("pretendard")),
            ("navPosition", json!("side")),
            ("navExpanded", json!(true)),
            ("navWidth", json!(184.)),
            ("detailsPanel", json!("auto")),
            ("detailsWidth", json!(400.)),
            ("perfSideWidth", json!(248.)),
            ("inspectHeight", json!(360.)),
            ("trafficDetailWidth", json!(400.)),
            ("trafficPort", json!(4663)),
            ("view", json!("tree")),
            ("networkView", json!("traffic")),
            ("apiDebugSection", json!("rules")),
            ("networkGrouped", json!(true)),
            ("sort", sort.clone()),
            ("tableSort.services", table_sort.clone()),
            ("tableSort.startup", table_sort.clone()),
            ("tableSort.containers", table_sort.clone()),
            ("tableSort.network", json!({"id": "lport", "desc": true})),
            ("tableSort.devices", table_sort),
            ("interval", json!(2000)),
            (
                "processColumns",
                json!({"selected": ["name", "cpu"], "order": ["name", "cpu"],
                    "autoWidth": true, "widths": {"cpu": 70.0}, "overrides": {},
                    "fullWidth": false}),
            ),
            ("processColumnPresets", json!({"items": []})),
            ("processSearchPresets", json!({"items": []})),
            ("processConditions", json!({"active": [], "mode": "hide"})),
            ("pinnedProcesses", json!(["42:1000"])),
            ("processPinnedOnly", json!(false)),
            (
                "processVisibility",
                json!({"keep": ["explorer.exe"], "hide": ["helper.exe"]}),
            ),
            ("hideSystem.processes", json!(true)),
            ("hideSystem.network", json!(false)),
            ("collapsedSections", json!(["apps", "background"])),
            ("groupByUser", json!("off")),
            ("treeDepth", json!("2")),
            ("treeSubtreeSum", json!(true)),
            ("holdOrderOnHover", json!(true)),
            ("processChanges", json!(true)),
            ("netUnit", json!("bits")),
            ("diskUnit", json!("auto")),
            ("motion.ui", json!(false)),
            ("motion.window", Value::Null),
            ("motion.charts", json!(true)),
            ("motion.chartMode", json!("balanced")),
            ("chartGrid", json!(true)),
            ("startPage", json!("history")),
            ("trayPage", json!("default")),
            ("vitalsMode", json!("hide")),
            ("memory.releaseHidden", json!(10)),
            ("containers.page", json!(true)),
            ("aiAccess", json!(true)),
            ("aiAccessProcessSettings", json!(true)),
            ("aiAccessTerminate", json!(false)),
            (
                "aiAccessProtectedProcesses",
                json!(["game.exe", "recorder.exe"]),
            ),
            ("aiAccessTraffic", json!(true)),
            ("aiAccessTrafficScopes", json!(["metadata", "pathQuery"])),
            ("containers.grouped", json!(true)),
            ("audit.page", json!(false)),
            ("logs.page", json!(true)),
            (
                "logPresets",
                json!([{"name": "errors", "ids": ["7031"], "levels": ["error"], "query": ""}]),
            ),
            ("devices.page", json!(true)),
            ("devices.view", json!("tree")),
            ("devices.dropout", json!(true)),
            ("services.filter", json!("running")),
            ("services.kindFilter", json!("drivers")),
            ("startup.locationFilter", json!("advanced")),
            ("connections.protocolFilter", json!("tcp6")),
            ("connections.directionFilter", json!("outbound")),
            ("connections.scopeFilter", json!("private")),
            ("connections.filter", json!("established")),
            ("cpuMode", json!("logical")),
            ("cpuPage", json!("details")),
            ("cpuCoreGrouping", json!("auto")),
            ("memoryView", json!("usage")),
            ("diskPage", json!("details")),
            ("coreFilter", json!("e")),
            ("cpuKernelTime", json!(false)),
            (
                "gpuEngines",
                json!({"GPU 0": {"smart": true, "count": null, "order": ["3D"]}}),
            ),
            ("gpuLayout", json!("focus")),
            ("gpuEngineShare", json!(0.6)),
            ("overviewHardwareVisible", json!(true)),
            ("overviewTipsExpanded", json!(false)),
            ("trafficGuide", json!(true)),
            ("trafficGrouped", json!(false)),
            ("audit.evidenceMark", Value::Null),
            ("star.remind", json!(true)),
            ("notice.trayRate", json!(false)),
            ("notice.minimizedRate", json!(true)),
        ];
        assert_eq!(samples.len(), ALLOWED_PREFERENCES.len());
        for (key, value) in &samples {
            assert!(portable_preference(key), "{key} is not portable");
            assert_eq!(
                validate_preference(key, value).as_ref(),
                Some(value),
                "{key} rejected its valid sample"
            );
        }
        for key in ALLOWED_PREFERENCES {
            assert!(
                samples.iter().any(|(sample, _)| sample == key),
                "missing sample for {key}"
            );
        }
        // Invalid values for any of them are dropped.
        for key in ALLOWED_PREFERENCES {
            assert_eq!(
                validate_preference(key, &json!({"unexpected": true})),
                None,
                "{key} accepted an invalid value"
            );
        }
    }

    #[test]
    fn traffic_ports_accept_legacy_text_and_export_as_numbers() {
        for (raw, expected) in [
            (json!(8080), json!(8080)),
            (json!("8080"), json!(8080)),
            (json!("127.0.0.1:8081"), json!(8081)),
            (json!(" [::1]:4663 "), json!(4663)),
            (json!("65535"), json!(65535)),
        ] {
            let file = json!({
                "format": FORMAT_NAME,
                "formatVersion": 1,
                "settings": {},
                "preferences": {"trafficPort": raw}
            });
            let imported = parse(&serde_json::to_vec(&file).unwrap()).unwrap();
            assert_eq!(imported.preferences["trafficPort"], expected, "{raw}");
        }
        for bad in [
            json!(0),
            json!(65_536),
            json!(-1),
            json!("0"),
            json!("65536"),
            json!("bogus"),
            json!(true),
        ] {
            let file = json!({
                "format": FORMAT_NAME,
                "formatVersion": 1,
                "settings": {},
                "preferences": {"trafficPort": bad}
            });
            let imported = parse(&serde_json::to_vec(&file).unwrap()).unwrap();
            assert!(!imported.preferences.contains_key("trafficPort"), "{bad}");
        }
        let preferences = BTreeMap::from([("trafficPort".to_owned(), json!("127.0.0.1:8080"))]);
        let bytes = export(
            &Settings::default(),
            &preferences,
            "2099.1.0",
            "2026-12-10T04:00:00Z",
        )
        .unwrap();
        let raw: Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(raw["preferences"]["trafficPort"], json!(8080));
    }

    #[test]
    fn valid_imported_preferences_are_normalized_and_counted() {
        let file = json!({
            "format": FORMAT_NAME,
            "formatVersion": 1,
            "settings": {},
            "preferences": {
                "uiScale": 125.0,
                "interval": 500.0,
                "memory.releaseHidden": 30.0,
                "tableSort.services": {"id": "start", "desc": true},
                "sort": {"key": "mem", "desc": false},
                "gpuEngineShare": 0.85,
                "devices.view": "category"
            }
        });
        let imported = parse(&serde_json::to_vec(&file).unwrap()).unwrap();
        assert_eq!(imported.preferences["uiScale"], json!(125));
        assert_eq!(imported.preferences["interval"], json!(500));
        assert_eq!(imported.preferences["memory.releaseHidden"], json!(30));
        assert_eq!(
            imported.preferences["tableSort.services"],
            json!({"id": "start", "desc": true})
        );
        assert_eq!(
            imported.preferences["sort"],
            json!({"key": "mem", "desc": false})
        );
        let local = Preferences::from([
            ("uiScale".to_owned(), json!(125)),
            ("interval".to_owned(), json!(1000)),
        ]);
        let planned = plan(&imported, &Settings::default(), &local);
        assert_eq!(planned.preferences["uiScale"], json!(125));
        assert_eq!(planned.preferences["interval"], json!(500));
        assert!(!planned.preferences.contains_key("navPosition"));
        assert_eq!(planned.changed_preferences, 6);
    }

    #[test]
    fn rejects_files_larger_than_one_mib_and_reads_and_writes_atomically() {
        let oversized = vec![b' '; (MAX_BYTES + 1) as usize];
        assert_eq!(parse(&oversized).unwrap_err(), TransferError::TooLarge);
        let directory = scratch("files");
        let huge = directory.join("huge.json");
        std::fs::write(&huge, &oversized).unwrap();
        assert_eq!(read_file(&huge).unwrap_err(), TransferError::TooLarge);

        let settings = Settings {
            theme: Theme::Dark,
            rules: vec![rule("r", "app.exe")],
            ..Settings::default()
        };
        let preferences = BTreeMap::from([("navPosition".to_owned(), json!("side"))]);
        let bytes = export(&settings, &preferences, "1.0.0", "2026-12-10T04:00:00Z").unwrap();
        let path = directory.join("goodgood-settings.json");
        write_file(&path, &bytes).unwrap();
        let imported = read_file(&path).unwrap();
        assert_eq!(imported.app_version.as_deref(), Some("1.0.0"));
        assert_eq!(
            imported.exported_at.as_deref(),
            Some("2026-12-10T04:00:00Z")
        );
        assert_eq!(imported.settings.theme, Theme::Dark);
        assert_eq!(imported.settings.rules, settings.rules);
        assert_eq!(imported.preferences, preferences);
        let names = std::fs::read_dir(&directory)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect::<Vec<_>>();
        assert!(names.contains(&"goodgood-settings.json".into()));
        assert_eq!(names.len(), 2, "{names:?}");
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn round_trip_preserves_portable_settings_and_preferences() {
        let mut source = Settings {
            language: Language::Locale(Locale::DeDe),
            theme: Theme::Light,
            close_to_tray: false,
            tray_icon: TrayIcon::Share,
            tray_card: false,
            tray_menu: crate::settings::TrayMenu::Menu,
            minimized_interval: 10_000,
            tray_interval: 30_000,
            hotkey: "Ctrl+Shift+KeyM".into(),
            hotkey_enabled: false,
            mic_mute_hotkey: "Ctrl+Alt+KeyM".into(),
            mic_mute_hotkey_enabled: true,
            next_playback_hotkey: "Ctrl+Alt+F9".into(),
            next_playback_hotkey_enabled: true,
            next_recording_hotkey: "Ctrl+Alt+F10".into(),
            next_recording_hotkey_enabled: true,
            history: false,
            update_check: false,
            update_channel: UpdateChannel::Beta,
            whats_new: false,
            hardware_acceleration: false,
            ..Settings::default()
        };
        source.desktop_monitor.enabled = true;
        source.desktop_monitor.metrics = vec![Metric::Cpu.into()];
        source.taskbar_monitor.enabled = true;
        source.taskbar_monitor.style = TaskbarStyle::Capsules;
        source.alerts.sound = false;
        source.alerts.hold_fullscreen = false;
        source.alerts.display_duration = goodgood_core::alerts::AlertDuration::Long;
        source.rules.push(rule("rule-1", "contoso.exe"));
        let preferences = BTreeMap::from([
            ("navPosition".to_owned(), json!("side")),
            ("uiScale".to_owned(), json!(115)),
            (
                "tableSort.services".to_owned(),
                json!({"id":"name","desc":true}),
            ),
            (
                "processVisibility".to_owned(),
                json!({"keep":["a.exe"],"hide":[]}),
            ),
        ]);
        let bytes = export(&source, &preferences, "2026.12.1", "2026-12-10T04:00:00Z").unwrap();
        let imported = parse(&bytes).unwrap();
        let local = Settings {
            onboarding: 2,
            seen_version: "2026.12.0".into(),
            kernel_sensors: true,
            ..Settings::default()
        };
        let local_preferences = BTreeMap::from([(HISTORY_KINDS.to_owned(), json!({"apps":[]}))]);
        let plan = plan(&imported, &local, &local_preferences);
        assert_eq!(plan.settings.language, source.language);
        assert_eq!(plan.settings.theme, source.theme);
        assert_eq!(plan.settings.tray_icon, source.tray_icon);
        assert_eq!(plan.settings.minimized_interval, 10_000);
        assert_eq!(plan.settings.hotkey, "Ctrl+Shift+KeyM");
        assert!(!plan.settings.hotkey_enabled);
        assert_eq!(plan.settings.mic_mute_hotkey, "Ctrl+Alt+KeyM");
        assert!(plan.settings.mic_mute_hotkey_enabled);
        assert_eq!(plan.settings.next_playback_hotkey, "Ctrl+Alt+F9");
        assert!(plan.settings.next_playback_hotkey_enabled);
        assert_eq!(plan.settings.next_recording_hotkey, "Ctrl+Alt+F10");
        assert!(plan.settings.next_recording_hotkey_enabled);
        assert_eq!(plan.settings.rules, source.rules);
        assert!(!plan.settings.alerts.sound);
        assert!(!plan.settings.alerts.hold_fullscreen);
        assert_eq!(
            plan.settings.alerts.display_duration,
            goodgood_core::alerts::AlertDuration::Long
        );
        assert_eq!(
            plan.settings.desktop_monitor.metrics,
            source.desktop_monitor.metrics
        );
        assert_eq!(plan.settings.taskbar_monitor.style, TaskbarStyle::Capsules);
        assert_eq!(plan.preferences["navPosition"], "side");
        assert_eq!(plan.preferences["uiScale"], 115);
        assert_eq!(plan.preferences[HISTORY_KINDS], json!({"apps":[]}));
        assert!(plan.changed_settings > 0);
        assert_eq!(plan.changed_preferences, 4);
    }

    #[test]
    fn profiles_and_active_profile_travel_without_local_monitor_position() {
        let mut source = Settings::default();
        source
            .activate_profile(crate::settings::profiles::GAMING_ID)
            .unwrap();
        source.desktop_monitor.position = Some([120, 80]);
        source.desktop_monitor.enabled = true;
        source.sync_active_profile();
        let custom = source.create_profile("My work").unwrap();
        let preferences = BTreeMap::new();
        let bytes = export(&source, &preferences, "2026.12.1", "2026-12-10T04:00:00Z").unwrap();
        let raw: Value = serde_json::from_slice(&bytes).unwrap();
        let exported_profiles = raw["settings"]["profiles"].as_array().unwrap();
        assert_eq!(exported_profiles.len(), source.profiles.len());
        for profile in exported_profiles {
            assert!(
                profile["values"]["desktopMonitor"]
                    .get("position")
                    .is_none()
            );
        }
        assert_eq!(raw["settings"]["activeProfile"], custom);
        let imported = parse(&bytes).unwrap();
        assert_eq!(imported.settings.active_profile, custom);
        let mut expected = source.profiles.clone();
        for profile in &mut expected {
            profile.values.desktop_monitor.position = None;
        }
        assert_eq!(imported.settings.profiles, expected);
        let user = imported
            .settings
            .profiles
            .iter()
            .find(|profile| profile.id == custom)
            .unwrap();
        assert_eq!(user.name, "My work");
        assert!(user.values.desktop_monitor.enabled);
        assert_eq!(user.values.desktop_monitor.position, None);
        let gaming = imported
            .settings
            .profiles
            .iter()
            .find(|profile| profile.preset == "gaming")
            .unwrap();
        assert!(gaming.values.taskbar_monitor.enabled);
    }

    #[test]
    fn save_import_writes_preferences_first_and_puts_them_back_when_settings_fail() {
        let directory = scratch("save-order");
        let preferences_path = directory.join("preferences.json");
        let local = BTreeMap::from([("navPosition".to_owned(), json!("top"))]);
        crate::preferences::replace(&preferences_path, &local).unwrap();
        let plan = ImportPlan {
            app_version: None,
            exported_at: None,
            settings: Settings::default(),
            preferences: BTreeMap::from([("navPosition".to_owned(), json!("side"))]),
            changed_settings: 0,
            changed_preferences: 1,
            rules: 0,
            unknown_keys: 0,
        };
        let during = preferences_path.clone();
        let error = save_import(&preferences_path, &plan, &local, move |_| {
            assert_eq!(
                crate::preferences::load(&during).unwrap()["navPosition"],
                "side"
            );
            Err(std::io::Error::other("settings write failed"))
        })
        .unwrap_err();
        assert!(matches!(error, ImportSaveError::Settings(_)));
        assert_eq!(crate::preferences::load(&preferences_path).unwrap(), local);

        // A failed preferences write leaves the settings untouched.
        let mut saved_settings = false;
        let error = save_import(&directory, &plan, &local, |_| {
            saved_settings = true;
            Ok(())
        })
        .unwrap_err();
        assert!(matches!(error, ImportSaveError::Preferences(_)));
        assert!(!saved_settings);

        // When the rollback itself fails the caller is told.
        let blocked = preferences_path.clone();
        let error = save_import(&preferences_path, &plan, &local, move |_| {
            std::fs::remove_file(&blocked).unwrap();
            std::fs::create_dir(&blocked).unwrap();
            Err(std::io::Error::other("settings write failed"))
        })
        .unwrap_err();
        assert!(matches!(error, ImportSaveError::Rollback));
        std::fs::remove_dir_all(directory).unwrap();
    }

    fn source_files(directory: &Path, out: &mut Vec<PathBuf>) {
        for entry in std::fs::read_dir(directory).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                source_files(&path, out);
            } else if path.extension().is_some_and(|ext| ext == "rs") {
                out.push(path);
            }
        }
    }

    fn parse_string_arg(bytes: &[u8], mut at: usize) -> Option<(String, usize)> {
        while at < bytes.len() && bytes[at].is_ascii_whitespace() {
            at += 1;
        }
        if bytes.get(at) != Some(&b'"') {
            return None;
        }
        at += 1;
        let mut value = String::new();
        while at < bytes.len() {
            match bytes[at] {
                b'"' => return Some((value, at + 1)),
                b'\\' => {
                    at += 1;
                    if at < bytes.len() {
                        value.push(bytes[at] as char);
                        at += 1;
                    }
                }
                byte => {
                    value.push(byte as char);
                    at += 1;
                }
            }
        }
        None
    }

    fn constants(text: &str) -> Vec<(String, String)> {
        let mut found = Vec::new();
        for line in text.lines() {
            let trimmed = line.trim();
            if let Some(rest) = trimmed
                .strip_prefix("const ")
                .or_else(|| trimmed.split(" const ").nth(1))
            {
                let Some((name, tail)) = rest.split_once(':') else {
                    continue;
                };
                let name = name.trim();
                let Some((_, value)) = tail.split_once("= \"") else {
                    continue;
                };
                let Some((value, _)) = value.split_once('"') else {
                    continue;
                };
                if !name.is_empty() && !value.is_empty() {
                    found.push((name.to_owned(), value.to_owned()));
                }
            }
        }
        found
    }

    fn should_skip_prefix(bytes: &[u8], at: usize) -> bool {
        at > 0
            && (bytes[at - 1].is_ascii_alphanumeric()
                || bytes[at - 1] == b'_'
                || bytes[at - 1] == b':')
    }

    /// Every literal preference key in the interface source must be in the
    /// allow or exclude list, so adding a preference without classifying it
    /// is caught by this test.
    #[test]
    fn preference_keys_used_in_the_code_are_allowed_or_excluded() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../src-gpui/src");
        let mut files = Vec::new();
        source_files(&root, &mut files);
        assert!(
            !files.is_empty(),
            "source tree missing at {}",
            root.display()
        );
        let mut global_consts: BTreeMap<String, Vec<String>> = BTreeMap::new();
        let mut texts = Vec::new();
        for path in &files {
            let text = std::fs::read_to_string(path).unwrap();
            for (name, value) in constants(&text) {
                global_consts.entry(name).or_default().push(value);
            }
            texts.push((path.clone(), text));
        }
        let resolve = |local: &BTreeMap<String, String>, name: &str| -> Option<String> {
            if let Some(value) = local.get(name) {
                return Some(value.clone());
            }
            let values = global_consts.get(name)?;
            let first = values.first()?;
            values.iter().all(|v| v == first).then(|| first.clone())
        };
        let mut used: BTreeMap<String, String> = BTreeMap::new();
        let mut record = |key: String, where_: &str| {
            used.entry(key).or_insert_with(|| where_.to_owned());
        };
        for (path, text) in &texts {
            let where_ = path.strip_prefix(&root).unwrap().to_string_lossy();
            let local: BTreeMap<String, String> = constants(text).into_iter().collect();
            let bytes = text.as_bytes();
            // `prefs.get(...)` and `prefs.set(...)`, with literal or constant keys.
            let mut from = 0;
            while let Some(offset) = text[from..].find("prefs.") {
                let start = from + offset + "prefs.".len();
                from = start;
                if !text[start..].starts_with("get") && !text[start..].starts_with("set") {
                    continue;
                }
                let mut at = start + 3;
                if text[at..].starts_with("::<") {
                    let mut depth = 0usize;
                    let mut cursor = at + 2;
                    while cursor < bytes.len() {
                        match bytes[cursor] {
                            b'<' => depth += 1,
                            b'>' => {
                                depth = depth.saturating_sub(1);
                                if depth == 0 {
                                    cursor += 1;
                                    break;
                                }
                            }
                            _ => {}
                        }
                        cursor += 1;
                    }
                    at = cursor;
                }
                while at < bytes.len() && bytes[at].is_ascii_whitespace() {
                    at += 1;
                }
                if bytes.get(at) != Some(&b'(') {
                    continue;
                }
                at += 1;
                while at < bytes.len() && bytes[at].is_ascii_whitespace() {
                    at += 1;
                }
                if bytes.get(at) == Some(&b'&') {
                    at += 1;
                    while at < bytes.len() && bytes[at].is_ascii_whitespace() {
                        at += 1;
                    }
                }
                if let Some((literal, _)) = parse_string_arg(bytes, at) {
                    record(literal, &where_);
                    continue;
                }
                let ident_start = at;
                while at < bytes.len()
                    && (bytes[at].is_ascii_alphanumeric() || bytes[at] == b'_' || bytes[at] == b':')
                {
                    at += 1;
                }
                let ident = &text[ident_start..at];
                if ident.is_empty() {
                    continue;
                }
                while at < bytes.len() && bytes[at].is_ascii_whitespace() {
                    at += 1;
                }
                if bytes.get(at) == Some(&b'(') {
                    continue;
                }
                let name = ident.rsplit("::").next().unwrap_or(ident);
                if let Some(value) = resolve(&local, name) {
                    record(value, &where_);
                }
            }
            // Action and preference names passed as string literals, and the
            // column filter preferences declared as fields.
            for needle in ["preference(", "Preference(", "preference:"] {
                let mut from = 0;
                while let Some(offset) = text[from..].find(needle) {
                    let at = from + offset;
                    from = at + needle.len();
                    if needle == "preference(" && should_skip_prefix(bytes, at) {
                        continue;
                    }
                    let mut cursor = at + needle.len();
                    while cursor < bytes.len() && bytes[cursor].is_ascii_whitespace() {
                        cursor += 1;
                    }
                    if let Some((literal, _)) = parse_string_arg(bytes, cursor) {
                        record(literal, &where_);
                    }
                }
            }
            if where_.ends_with("appearance.rs") {
                let mut from = 0;
                while let Some(offset) = text[from..].find("key: \"") {
                    let at = from + offset + "key: \"".len();
                    from = at;
                    if let Some((literal, _)) = parse_string_arg(bytes, at) {
                        record(literal, &where_);
                    }
                }
            }
        }
        // Keys built at runtime from the page or table names.
        for key in [
            "hideSystem.processes",
            "hideSystem.network",
            "tableSort.services",
            "tableSort.startup",
            "tableSort.containers",
            "tableSort.network",
            "tableSort.history",
            "tableSort.devices",
            "rowMarks.processes",
            "rowMarks.services",
            "rowMarks.startup",
            "rowMarks.network",
            "rowMarks.connections",
            "rowMarks.containers",
            "rowMarks.history",
            "rowMarks.audit",
            "rowMarks.logs",
            "rowMarks.devices",
            "notice.trayRate",
            "notice.minimizedRate",
            HISTORY_KINDS,
        ] {
            assert!(
                portable_preference(key) || excluded_preference(key),
                "dynamic preference {key} is classified nowhere"
            );
        }
        for key in ["auditBefore", "watchProcess", HISTORY_KINDS] {
            assert!(excluded_preference(key), "{key} must stay local");
        }
        // Actions that only drive an effect and are not stored preferences.
        let action_only = [
            "historyExport",
            "auditPage",
            "audioSetMuted",
            "audioSetVolume",
            "awake",
            "awakeDisplay",
            "clearSearch",
            "clearProcessConditions",
            "columnsCategory",
            "containersPage",
            "copyHistory",
            "copyList",
            "copyMoment",
            "deleteNote",
            "devicesPage",
            "fitProcessColumn",
            "finishOnboarding",
            "goToService",
            "historyLatest",
            "inspectConnections",
            "inspectOpen",
            "inspectTab",
            "logsPage",
            "openDetails",
            "pin",
            "applyColumnPreset",
            "applySearchPreset",
            "deleteColumnPreset",
            "deleteSearchPreset",
            "pinProcess",
            "processColumnsAutoWidth",
            "processColumnsFullWidth",
            "processColumnsReset",
            "processCondition",
            "processConditionMode",
            "processSort",
            "refreshDiskDetails",
            "revealProcess",
            "toggleProcessColumn",
            "uiMotion",
            "unpinAllProcesses",
            "updateChannel",
            "updateCheck",
            "windowMotion",
        ];
        let mut missing = Vec::new();
        for (key, where_) in &used {
            if !portable_preference(key)
                && !excluded_preference(key)
                && !action_only.contains(&key.as_str())
            {
                missing.push(format!("{key} ({where_})"));
            }
        }
        assert!(missing.is_empty(), "unclassified preferences: {missing:?}");
        for key in ALLOWED_PREFERENCES {
            assert!(
                !EXCLUDED_PREFERENCES.contains(key),
                "{key} is in both lists"
            );
        }
    }

    #[test]
    fn device_view_and_dropout_preferences_travel_in_exports() {
        let preferences = BTreeMap::from([
            ("devices.page".to_owned(), json!(false)),
            ("devices.view".to_owned(), json!("tree")),
            ("devices.dropout".to_owned(), json!(true)),
        ]);
        for key in ["devices.page", "devices.view", "devices.dropout"] {
            assert!(portable_preference(key), "{key} missing from allow-list");
        }
        let bytes = export(
            &Settings::default(),
            &preferences,
            "2026.12.1",
            "2026-12-10T04:00:00Z",
        )
        .unwrap();
        let raw: Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(raw["preferences"]["devices.page"], false);
        assert_eq!(raw["preferences"]["devices.view"], "tree");
        assert_eq!(raw["preferences"]["devices.dropout"], true);
        let imported = parse(&bytes).unwrap();
        assert_eq!(imported.preferences, preferences);
    }

    #[test]
    fn traffic_capture_settings_round_trip_through_exports() {
        let settings = Settings {
            traffic_capture_limit: 1200,
            traffic_clear_on_start: true,
            ..Settings::default()
        };
        let bytes = export(
            &settings,
            &Preferences::new(),
            "2026.12.1",
            "2026-12-10T04:00:00Z",
        )
        .unwrap();
        let raw: Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(raw["settings"]["trafficCaptureLimit"], 1200);
        assert_eq!(raw["settings"]["trafficClearOnStart"], true);
        let imported = parse(&bytes).unwrap();
        assert_eq!(imported.settings.traffic_capture_limit, 1200);
        assert!(imported.settings.traffic_clear_on_start);

        let clamped: Value = serde_json::from_str(
            r#"{"format":"goodgood-settings","formatVersion":1,"settings":{"trafficCaptureLimit":5,"trafficClearOnStart":true},"preferences":{}}"#,
        )
        .unwrap();
        let imported = parse(&serde_json::to_vec(&clamped).unwrap()).unwrap();
        assert_eq!(imported.settings.traffic_capture_limit, 100);
        assert!(imported.settings.traffic_clear_on_start);
    }
}
