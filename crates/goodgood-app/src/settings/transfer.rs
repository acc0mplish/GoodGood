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
use crate::config::{ProxyError, normalize_proxy, strip_proxy_credentials};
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
    "navPosition",
    "navExpanded",
    "navWidth",
    "detailsPanel",
    "detailsWidth",
    "perfSideWidth",
    "trafficDetailWidth",
    "view",
    "networkView",
    "sort",
    "tableSort.services",
    "tableSort.startup",
    "tableSort.containers",
    "tableSort.network",
    "tableSort.devices",
    "interval",
    "processColumns",
    "processVisibility",
    "hideSystem.processes",
    "hideSystem.network",
    "collapsedSections",
    "groupByUser",
    "holdOrderOnHover",
    "netUnit",
    "motion.ui",
    "motion.window",
    "motion.charts",
    "motion.chartMode",
    "startPage",
    "trayPage",
    "vitalsMode",
    "memory.releaseHidden",
    "containers.page",
    "audit.page",
    "logs.page",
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
    "trafficPort",
];

/// Whether an interface preference belongs in the portable file.
pub fn portable_preference(key: &str) -> bool {
    ALLOWED_PREFERENCES.contains(&key)
}

fn excluded_preference(key: &str) -> bool {
    EXCLUDED_PREFERENCES.contains(&key)
}

/// Settings fields that travel with the configuration, in file order.
const ALLOWED_SETTINGS: [&str; 20] = [
    "language",
    "theme",
    "closeToTray",
    "trayIcon",
    "trayCard",
    "trayMenu",
    "minimizedInterval",
    "trayInterval",
    "desktopMonitor",
    "taskbarMonitor",
    "hotkey",
    "hotkeyEnabled",
    "rules",
    "history",
    "updateCheck",
    "updateChannel",
    "updateRoute",
    "updateProxy",
    "whatsNew",
    "hardwareAcceleration",
];
/// Settings fields kept on the local machine and left out of the file.
const EXCLUDED_SETTINGS: [&str; 3] = ["onboarding", "seenVersion", "kernelSensors"];
const ALLOWED_DESKTOP_MONITOR: [&str; 6] = [
    "enabled",
    "metrics",
    "topmost",
    "locked",
    "clickThrough",
    "opacity",
];
const ALLOWED_TASKBAR_MONITOR: [&str; 4] = ["enabled", "metrics", "place", "style"];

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
    Proxy(ProxyError),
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
            Self::Proxy(ProxyError::Invalid) => "proxyInvalid",
            Self::Proxy(ProxyError::NotHttps) => "proxyNotHttps",
            Self::Proxy(ProxyError::Query) => "proxyQuery",
        }
    }
}

/// A validated configuration file; nothing local has changed yet.
#[derive(Debug, Clone)]
pub struct ImportedConfig {
    pub app_version: Option<String>,
    pub exported_at: Option<String>,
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

/// The update settings an import changes, for the confirmation box. The proxy
/// is reduced to its host name so a confirmation never shows its path.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateChanges {
    pub channel: bool,
    pub route: bool,
    pub proxy_changed: bool,
    pub proxy_host: Option<String>,
}

impl UpdateChanges {
    pub fn any(&self) -> bool {
        self.channel || self.route || self.proxy_changed
    }
}

/// Compares the update check settings after an import with the local ones.
pub fn update_changes(after: &Settings, before: &Settings) -> UpdateChanges {
    let proxy_changed = after.update_proxy != before.update_proxy;
    let proxy_host = proxy_changed
        .then(|| {
            url::Url::parse(&after.update_proxy)
                .ok()
                .and_then(|url| url.host_str().map(str::to_owned))
        })
        .flatten();
    UpdateChanges {
        channel: after.update_channel != before.update_channel,
        route: after.update_route != before.update_route,
        proxy_changed,
        proxy_host,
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

/// The settings as they enter an export: only allow-listed fields, without
/// the desktop monitor's screen position or proxy credentials.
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
            "updateProxy" => {
                let Some(proxy) = value.as_str() else {
                    continue;
                };
                let stripped = strip_proxy_credentials(proxy);
                match normalize_proxy(&stripped) {
                    Ok(proxy) => Value::String(proxy),
                    Err(_) => continue,
                }
            }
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
        .map(|(key, value)| (key.clone(), value.clone()))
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
    let payload = ExportedFile {
        format: FORMAT_NAME,
        format_version: FORMAT_VERSION,
        app_version,
        exported_at,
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
    let proxy = strip_proxy_credentials(&settings.update_proxy);
    settings.update_proxy = normalize_proxy(&proxy).map_err(TransferError::Proxy)?;
    Ok(settings)
}

fn parse_preferences(raw: &Value, unknown: &mut usize) -> Result<Preferences, TransferError> {
    let Some(object) = raw.as_object() else {
        return Err(TransferError::Corrupt);
    };
    let mut preferences = Preferences::new();
    for (key, value) in object {
        if valid_key(key) && portable_preference(key) {
            preferences.insert(key.clone(), value.clone());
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
        if let Some(value) = imported.get(*key) {
            merged.insert((*key).to_owned(), value.clone());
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
        Language, Metric, TaskbarPlace, TaskbarStyle, Theme, TrayIcon, UpdateChannel,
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
    fn export_uses_the_allow_list_and_hides_local_and_secret_values() {
        let mut settings = custom_local_settings();
        settings.theme = Theme::Dark;
        settings.close_to_tray = false;
        settings.update_proxy = "https://user:secret@proxy.example/gh/".into();
        settings.desktop_monitor.enabled = true;
        settings.desktop_monitor.opacity = 80;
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
        assert_eq!(exported["updateProxy"], "https://proxy.example/gh/");
        let text = String::from_utf8_lossy(&bytes);
        assert!(!text.contains("secret"));
        assert!(exported["desktopMonitor"].get("position").is_none());
        assert_eq!(exported["desktopMonitor"]["enabled"], true);
        assert_eq!(exported["desktopMonitor"]["opacity"], 80);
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
    fn export_omits_an_update_proxy_that_is_not_a_valid_url() {
        for bad in [
            "",
            "not a url",
            "http://proxy.example/",
            "https://p.example/?x=1",
        ] {
            let settings = Settings {
                update_proxy: bad.into(),
                ..Settings::default()
            };
            let bytes = export(
                &settings,
                &Preferences::new(),
                "1.0.0",
                "2026-12-10T04:00:00Z",
            )
            .unwrap();
            let raw: Value = serde_json::from_slice(&bytes).unwrap();
            assert!(
                raw["settings"].get("updateProxy").is_none(),
                "exported {bad}"
            );
        }
        // A valid proxy still travels without its credentials and normalized.
        let settings = Settings {
            update_proxy: "https://user:secret@proxy.example/gh".into(),
            ..Settings::default()
        };
        let bytes = export(
            &settings,
            &Preferences::new(),
            "1.0.0",
            "2026-12-10T04:00:00Z",
        )
        .unwrap();
        let raw: Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(raw["settings"]["updateProxy"], "https://proxy.example/gh/");
    }

    #[test]
    fn update_changes_names_the_proxy_by_host_only() {
        let before = Settings::default();
        let mut after = before.clone();
        assert!(!update_changes(&after, &before).any());
        after.update_channel = UpdateChannel::Beta;
        after.update_route = crate::settings::UpdateRoute::Proxy;
        after.update_proxy = "https://user:secret@proxy.example/private/path/".into();
        let changes = update_changes(&after, &before);
        assert!(changes.channel);
        assert!(changes.route);
        assert!(changes.proxy_changed);
        assert_eq!(changes.proxy_host.as_deref(), Some("proxy.example"));
        assert!(changes.any());
        // Turning the proxy off still reports the change, without a host.
        after.update_proxy = String::new();
        let changes = update_changes(&after, &before);
        assert!(changes.proxy_changed);
        assert_eq!(changes.proxy_host, None);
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
                "navPosition": "left",
                "history.kinds": {"apps": ["other.exe"]},
                "auditBefore": "C:/other/report.json",
                "page": "history",
                "futurePreference": 3
            }
        });
        let imported = parse(&serde_json::to_vec(&file).unwrap()).unwrap();
        assert_eq!(imported.unknown_keys, 3);
        assert_eq!(imported.rules(), 1);
        assert_eq!(imported.preferences["navPosition"], "left");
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
        assert_eq!(planned.preferences["navPosition"], "left");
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
                "updateProxy": "http://not-https.example/"
            },
            "preferences": {}
        });
        let error = parse(&serde_json::to_vec(&file).unwrap()).unwrap_err();
        assert_eq!(error, TransferError::Proxy(ProxyError::NotHttps));
        let file = json!({
            "format": FORMAT_NAME,
            "formatVersion": 1,
            "settings": {
                "minimizedInterval": 3000,
                "trayInterval": 30000,
                "desktopMonitor": {"opacity": 55, "locked": true},
                "hotkey": ""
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
        // Proxy credentials in a hand-edited file are not kept either.
        let file = json!({
            "format": FORMAT_NAME,
            "formatVersion": 1,
            "settings": {"updateProxy": "https://user:secret@proxy.example"},
            "preferences": {}
        });
        let imported = parse(&serde_json::to_vec(&file).unwrap()).unwrap();
        assert_eq!(imported.settings.update_proxy, "https://proxy.example/");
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
            history: false,
            update_check: false,
            update_channel: UpdateChannel::Beta,
            update_route: crate::settings::UpdateRoute::Proxy,
            update_proxy: "https://proxy.example/gh/".into(),
            whats_new: false,
            hardware_acceleration: false,
            ..Settings::default()
        };
        source.desktop_monitor.enabled = true;
        source.desktop_monitor.metrics = vec![Metric::Cpu.into()];
        source.taskbar_monitor.enabled = true;
        source.taskbar_monitor.style = TaskbarStyle::Capsules;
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
        assert_eq!(plan.settings.rules, source.rules);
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
            "clearSearch",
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
            "inspectTab",
            "logsPage",
            "openDetails",
            "pin",
            "processColumnsAutoWidth",
            "processColumnsFullWidth",
            "processColumnsReset",
            "processSort",
            "refreshDiskDetails",
            "revealProcess",
            "toggleProcessColumn",
            "uiMotion",
            "updateChannel",
            "updateCheck",
            "updateRoute",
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
}
