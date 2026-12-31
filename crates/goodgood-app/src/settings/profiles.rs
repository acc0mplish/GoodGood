//! Named configuration profiles and the built-in work, gaming, power-saving
//! and server presets. A profile owns only the settings that describe how
//! GoodGood observes and alerts; language, theme, shortcuts, updates and
//! installation choices stay global.

use super::*;
use goodgood_core::alerts::AlertsSettings;
use goodgood_core::thresholds::UsageThresholds;

pub const WORK_ID: &str = "preset-work";
pub const GAMING_ID: &str = "preset-gaming";
pub const POWER_ID: &str = "preset-power";
pub const SERVER_ID: &str = "preset-server";
pub const DEFAULT_ACTIVE: &str = WORK_ID;
/// Four built-in presets and at most twenty user profiles.
pub const MAX_PROFILES: usize = 24;
/// The longest profile name, in characters.
pub const MAX_NAME_CHARS: usize = 40;

/// A profile operation the caller asked for that cannot be done.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProfileError {
    NotFound,
    Builtin,
    Limit,
    Name,
}

impl ProfileError {
    /// A stable code the interface translates to its own message.
    pub fn code(self) -> &'static str {
        match self {
            ProfileError::NotFound => "profileNotFound",
            ProfileError::Builtin => "profileBuiltin",
            ProfileError::Limit => "profileLimit",
            ProfileError::Name => "profileName",
        }
    }
}

/// The settings a profile owns. Switching profiles replaces these and only
/// these fields.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ProfileValues {
    pub close_to_tray: bool,
    pub tray_icon: TrayIcon,
    pub tray_metric: TrayMetric,
    pub tray_card: bool,
    pub tray_menu: TrayMenu,
    pub minimized_interval: u64,
    pub tray_interval: u64,
    #[serde(deserialize_with = "super::lenient_monitor")]
    pub desktop_monitor: DesktopMonitor,
    #[serde(deserialize_with = "super::lenient_monitor")]
    pub taskbar_monitor: TaskbarMonitor,
    #[serde(deserialize_with = "super::lenient_alerts")]
    pub alerts: AlertsSettings,
    #[serde(deserialize_with = "super::lenient_thresholds")]
    pub thresholds: UsageThresholds,
    pub rules: Vec<ProcessRule>,
    pub history: bool,
}

impl Default for ProfileValues {
    fn default() -> Self {
        Self {
            close_to_tray: true,
            tray_icon: TrayIcon::default(),
            tray_metric: TrayMetric::default(),
            tray_card: true,
            tray_menu: TrayMenu::default(),
            minimized_interval: DEFAULT_BACKGROUND_INTERVAL,
            tray_interval: DEFAULT_BACKGROUND_INTERVAL,
            desktop_monitor: DesktopMonitor::default(),
            taskbar_monitor: TaskbarMonitor::default(),
            alerts: AlertsSettings::default(),
            thresholds: UsageThresholds::default(),
            rules: Vec::new(),
            history: true,
        }
    }
}

impl ProfileValues {
    /// The profile-managed fields currently active in `settings`.
    pub fn from_settings(settings: &Settings) -> Self {
        Self {
            close_to_tray: settings.close_to_tray,
            tray_icon: settings.tray_icon,
            tray_metric: settings.tray_metric.clone(),
            tray_card: settings.tray_card,
            tray_menu: settings.tray_menu,
            minimized_interval: settings.minimized_interval,
            tray_interval: settings.tray_interval,
            desktop_monitor: settings.desktop_monitor.clone(),
            taskbar_monitor: settings.taskbar_monitor.clone(),
            alerts: settings.alerts.clone(),
            thresholds: settings.thresholds.clone(),
            rules: settings.rules.clone(),
            history: settings.history,
        }
    }

    /// Writes these values into the profile-managed fields of `settings`.
    pub fn apply_to(&self, settings: &mut Settings) {
        settings.close_to_tray = self.close_to_tray;
        settings.tray_icon = self.tray_icon;
        settings.tray_metric = self.tray_metric.clone();
        settings.tray_card = self.tray_card;
        settings.tray_menu = self.tray_menu;
        settings.minimized_interval = self.minimized_interval;
        settings.tray_interval = self.tray_interval;
        settings.desktop_monitor = self.desktop_monitor.clone();
        settings.taskbar_monitor = self.taskbar_monitor.clone();
        settings.alerts = self.alerts.clone();
        settings.thresholds = self.thresholds.clone();
        settings.rules = self.rules.clone();
        settings.history = self.history;
    }

    fn sanitized(mut self) -> Self {
        for ms in [&mut self.minimized_interval, &mut self.tray_interval] {
            if !BACKGROUND_INTERVALS.contains(ms) {
                *ms = DEFAULT_BACKGROUND_INTERVAL;
            }
        }
        if !MONITOR_OPACITIES.contains(&self.desktop_monitor.opacity) {
            self.desktop_monitor.opacity = 100;
        }
        for monitor in [
            &mut self.desktop_monitor.styles,
            &mut self.taskbar_monitor.styles,
        ] {
            for style in monitor.values_mut() {
                let sanitized = std::mem::take(style).sanitized();
                *style = sanitized;
            }
            monitor.retain(|_, style| !style.is_empty());
        }
        self.taskbar_monitor.text_color =
            normalize_hex_color(self.taskbar_monitor.text_color.take());
        self.taskbar_monitor.background_color =
            normalize_hex_color(self.taskbar_monitor.background_color.take());
        self.taskbar_monitor.background_opacity = self.taskbar_monitor.background_opacity.min(100);
        self.alerts = std::mem::take(&mut self.alerts).sanitized();
        self.thresholds = std::mem::take(&mut self.thresholds).sanitized();
        self.thresholds.apply_to_alerts(&mut self.alerts);
        self
    }
}

/// One named profile. Built-in presets have a fixed `id` and `preset`; user
/// profiles have an empty `preset`. An empty `name` on a preset means its
/// localized name.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Profile {
    pub id: String,
    pub preset: String,
    pub name: String,
    pub values: ProfileValues,
}

/// Reads saved profiles leniently: a broken entry is dropped and rebuilt by
/// the migration instead of discarding the whole settings file.
pub(super) fn lenient_profiles<'de, D>(deserializer: D) -> Result<Vec<Profile>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let value = serde_json::Value::deserialize(deserializer)?;
    Ok(value
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|item| serde_json::from_value::<Profile>(item.clone()).ok())
        .collect())
}

fn reading(metric: Metric) -> Reading {
    Reading::from(metric)
}

fn gaming_values() -> ProfileValues {
    ProfileValues {
        taskbar_monitor: TaskbarMonitor {
            enabled: true,
            metrics: vec![
                reading(Metric::Gpu),
                reading(Metric::Cpu),
                reading(Metric::Memory),
            ],
            ..TaskbarMonitor::default()
        },
        tray_icon: TrayIcon::Number,
        tray_metric: TrayMetric::GPU,
        alerts: AlertsSettings {
            enabled: false,
            ..AlertsSettings::default()
        },
        ..ProfileValues::default()
    }
}

fn power_values() -> ProfileValues {
    let interval = *BACKGROUND_INTERVALS.last().unwrap_or(&30_000);
    ProfileValues {
        minimized_interval: interval,
        tray_interval: interval,
        desktop_monitor: DesktopMonitor {
            enabled: false,
            ..DesktopMonitor::default()
        },
        history: false,
        ..ProfileValues::default()
    }
}

fn server_values() -> ProfileValues {
    ProfileValues {
        close_to_tray: true,
        tray_icon: TrayIcon::Number,
        tray_metric: TrayMetric::CPU,
        desktop_monitor: DesktopMonitor {
            enabled: false,
            ..DesktopMonitor::default()
        },
        taskbar_monitor: TaskbarMonitor {
            enabled: true,
            metrics: vec![
                reading(Metric::Cpu),
                reading(Metric::Memory),
                reading(Metric::Disk),
                reading(Metric::Network),
            ],
            ..TaskbarMonitor::default()
        },
        alerts: AlertsSettings {
            enabled: true,
            history: true,
            ..AlertsSettings::default()
        },
        history: true,
        ..ProfileValues::default()
    }
}

fn preset_values(preset: &str) -> Option<ProfileValues> {
    match preset {
        "work" => Some(ProfileValues::default()),
        "gaming" => Some(gaming_values()),
        "power" => Some(power_values()),
        "server" => Some(server_values()),
        _ => None,
    }
}

fn builtin(id: &str, preset: &str) -> Profile {
    Profile {
        id: id.into(),
        preset: preset.into(),
        name: String::new(),
        values: preset_values(preset).unwrap_or_default(),
    }
}

/// The four built-in presets, in display order: work, gaming, power-saving
/// and server.
pub fn builtin_presets() -> Vec<Profile> {
    vec![
        builtin(WORK_ID, "work"),
        builtin(GAMING_ID, "gaming"),
        builtin(POWER_ID, "power"),
        builtin(SERVER_ID, "server"),
    ]
}

/// Collapses whitespace and limits the length; none when a required name is
/// empty or any name is too long.
fn clean_name(value: &str, allow_empty: bool) -> Option<String> {
    let name = value.split_whitespace().collect::<Vec<_>>().join(" ");
    if name.is_empty() {
        return allow_empty.then(String::new);
    }
    (name.chars().count() <= MAX_NAME_CHARS).then_some(name)
}

fn next_user_id(profiles: &[Profile]) -> String {
    for n in 1..=MAX_PROFILES * 10 {
        let id = format!("profile-{n}");
        if !profiles.iter().any(|profile| profile.id == id) {
            return id;
        }
    }
    format!("profile-{}", profiles.len() + 1)
}

impl Settings {
    /// Keeps the active profile's saved copy equal to the settings currently
    /// in effect, so edits survive switching to another profile.
    pub fn sync_active_profile(&mut self) {
        let active = self.active_profile.clone();
        let values = ProfileValues::from_settings(self);
        if let Some(profile) = self.profiles.iter_mut().find(|p| p.id == active) {
            profile.values = values;
        }
    }

    /// Switches to the named profile after saving edits made to the active
    /// one, and applies the target's values to the managed settings.
    pub fn activate_profile(&mut self, id: &str) -> Result<(), ProfileError> {
        self.sync_active_profile();
        let target = self
            .profiles
            .iter()
            .find(|profile| profile.id == id)
            .cloned()
            .ok_or(ProfileError::NotFound)?;
        target.values.apply_to(self);
        self.active_profile = target.id;
        Ok(())
    }

    /// Creates a user profile from the settings in effect and makes it active.
    pub fn create_profile(&mut self, name: &str) -> Result<String, ProfileError> {
        let name = clean_name(name, false).ok_or(ProfileError::Name)?;
        if self.profiles.len() >= MAX_PROFILES {
            return Err(ProfileError::Limit);
        }
        self.sync_active_profile();
        let values = ProfileValues::from_settings(self);
        let id = next_user_id(&self.profiles);
        self.profiles.push(Profile {
            id: id.clone(),
            preset: String::new(),
            name,
            values,
        });
        self.active_profile = id.clone();
        Ok(id)
    }

    /// Copies another profile into a new user profile without switching.
    pub fn duplicate_profile(&mut self, source: &str, name: &str) -> Result<String, ProfileError> {
        let name = clean_name(name, false).ok_or(ProfileError::Name)?;
        if self.profiles.len() >= MAX_PROFILES {
            return Err(ProfileError::Limit);
        }
        self.sync_active_profile();
        let values = self
            .profiles
            .iter()
            .find(|profile| profile.id == source)
            .map(|profile| profile.values.clone())
            .ok_or(ProfileError::NotFound)?;
        let id = next_user_id(&self.profiles);
        self.profiles.push(Profile {
            id: id.clone(),
            preset: String::new(),
            name,
            values,
        });
        Ok(id)
    }

    /// Renames the active profile. A built-in preset with an empty name goes
    /// back to its localized name.
    pub fn rename_active_profile(&mut self, name: &str) -> Result<(), ProfileError> {
        let active = self.active_profile.clone();
        let position = self
            .profiles
            .iter()
            .position(|profile| profile.id == active)
            .ok_or(ProfileError::NotFound)?;
        let builtin = !self.profiles[position].preset.is_empty();
        let cleaned = clean_name(name, builtin).ok_or(ProfileError::Name)?;
        self.profiles[position].name = cleaned;
        Ok(())
    }

    /// Deletes a user profile. Deleting the active profile switches to the
    /// work preset so the managed settings stay defined.
    pub fn delete_profile(&mut self, id: &str) -> Result<(), ProfileError> {
        let position = self
            .profiles
            .iter()
            .position(|profile| profile.id == id)
            .ok_or(ProfileError::NotFound)?;
        if !self.profiles[position].preset.is_empty() {
            return Err(ProfileError::Builtin);
        }
        self.profiles.remove(position);
        if self.active_profile == id {
            let work = self
                .profiles
                .iter()
                .find(|profile| profile.id == WORK_ID)
                .cloned()
                .ok_or(ProfileError::NotFound)?;
            work.values.apply_to(self);
            self.active_profile = work.id;
            self.sync_active_profile();
        } else {
            self.sync_active_profile();
        }
        Ok(())
    }

    /// Restores a built-in preset's initial values and localized name, or a
    /// user profile's values to the balanced defaults while keeping its name.
    pub fn reset_profile(&mut self, id: &str) -> Result<(), ProfileError> {
        let position = self
            .profiles
            .iter()
            .position(|profile| profile.id == id)
            .ok_or(ProfileError::NotFound)?;
        let preset = self.profiles[position].preset.clone();
        let values = if preset.is_empty() {
            ProfileValues::default()
        } else {
            preset_values(&preset).ok_or(ProfileError::NotFound)?
        };
        self.profiles[position].values = values.clone();
        if !preset.is_empty() {
            self.profiles[position].name.clear();
        }
        if self.active_profile == id {
            values.apply_to(self);
            self.sync_active_profile();
        } else {
            self.sync_active_profile();
        }
        Ok(())
    }
}

/// Brings saved profiles to the current shape before settings are used:
/// fills missing presets, keeps user profiles, makes ids and names safe,
/// validates the active profile and saves the active managed settings.
pub(super) fn migrate_profiles(settings: &mut Settings) {
    let mut existing = std::mem::take(&mut settings.profiles);
    let mut profiles: Vec<Profile> = Vec::new();
    for default in builtin_presets() {
        if let Some(position) = existing.iter().position(|p| p.id == default.id) {
            let mut profile = existing.remove(position);
            profile.preset = default.preset;
            profile.name = clean_name(&profile.name, true).unwrap_or_default();
            profile.values = profile.values.sanitized();
            profiles.push(profile);
        } else {
            profiles.push(default);
        }
    }
    for mut profile in existing {
        if profiles.len() >= MAX_PROFILES {
            break;
        }
        profile.preset.clear();
        profile.name = clean_name(&profile.name, false).unwrap_or_else(|| "Profile".into());
        profile.values = profile.values.sanitized();
        if profile.id.trim().is_empty() || profiles.iter().any(|p| p.id == profile.id) {
            profile.id = next_user_id(&profiles);
        }
        profiles.push(profile);
    }
    settings.profiles = profiles;
    if !settings
        .profiles
        .iter()
        .any(|profile| profile.id == settings.active_profile)
    {
        settings.active_profile = DEFAULT_ACTIVE.into();
    }
    settings.sync_active_profile();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn presets_cover_the_four_situations_and_differ_in_their_managed_fields() {
        let settings = Settings::default();
        let ids: Vec<&str> = settings.profiles.iter().map(|p| p.id.as_str()).collect();
        assert_eq!(ids, [WORK_ID, GAMING_ID, POWER_ID, SERVER_ID]);
        let gaming = settings
            .profiles
            .iter()
            .find(|p| p.preset == "gaming")
            .unwrap();
        let gaming = &gaming.values;
        assert!(gaming.taskbar_monitor.enabled);
        assert_eq!(gaming.taskbar_monitor.metrics[0].metric, Metric::Gpu);
        assert!(!gaming.alerts.enabled);

        let power = &settings
            .profiles
            .iter()
            .find(|p| p.preset == "power")
            .unwrap()
            .values;
        assert_eq!(power.minimized_interval, 30_000);
        assert_eq!(power.tray_interval, 30_000);
        assert!(!power.desktop_monitor.enabled);
        assert!(!power.history);
        assert_eq!(power.alerts.enabled, settings.alerts.enabled);

        let server = &settings
            .profiles
            .iter()
            .find(|p| p.preset == "server")
            .unwrap()
            .values;
        assert!(server.close_to_tray);
        assert!(!server.desktop_monitor.enabled);
        assert!(server.taskbar_monitor.enabled);
        let metrics: Vec<Metric> = server
            .taskbar_monitor
            .metrics
            .iter()
            .map(|r| r.metric)
            .collect();
        assert_eq!(
            metrics,
            [Metric::Cpu, Metric::Memory, Metric::Disk, Metric::Network]
        );
        assert!(server.alerts.enabled);
        assert!(server.history);
        assert_ne!(
            gaming.taskbar_monitor.metrics[0],
            power.taskbar_monitor.metrics[0]
        );
    }

    #[test]
    fn switching_a_profile_changes_only_managed_fields_and_keeps_edits() {
        let mut settings = Settings {
            language: Language::from("ko-KR".to_owned()),
            theme: Theme::Dark,
            hotkey: "Ctrl+Alt+H".into(),
            kernel_sensors: true,
            update_channel: UpdateChannel::Beta,
            ..Settings::default()
        };
        let globals = (
            settings.language,
            settings.theme,
            settings.hotkey.clone(),
            settings.kernel_sensors,
            settings.update_channel,
        );
        settings.activate_profile(GAMING_ID).unwrap();
        assert_eq!(settings.active_profile, GAMING_ID);
        assert_eq!(settings.tray_icon, TrayIcon::Number);
        assert!(settings.taskbar_monitor.enabled);
        settings.tray_card = false;
        settings.sync_active_profile();
        settings.activate_profile(WORK_ID).unwrap();
        assert!(!settings.taskbar_monitor.enabled);
        settings.activate_profile(GAMING_ID).unwrap();
        assert!(!settings.tray_card);
        assert_eq!(
            (
                settings.language,
                settings.theme,
                settings.hotkey.clone(),
                settings.kernel_sensors,
                settings.update_channel,
            ),
            globals
        );
        assert!(settings.activate_profile("missing").is_err());
        assert_eq!(settings.active_profile, GAMING_ID);
    }

    #[test]
    fn user_profiles_create_duplicate_rename_delete_and_reset() {
        let mut settings = Settings::default();
        settings.activate_profile(GAMING_ID).unwrap();
        let id = settings.create_profile("  My   Game  ").unwrap();
        assert_eq!(settings.active_profile, id);
        assert_eq!(settings.profiles.last().unwrap().name, "My Game");
        assert!(settings.taskbar_monitor.enabled);
        settings.history = false;
        settings.sync_active_profile();
        let copy_id = settings.duplicate_profile(&id, "Copy").unwrap();
        assert_eq!(settings.active_profile, id);
        let copy = settings.profiles.iter().find(|p| p.id == copy_id).unwrap();
        assert!(!copy.values.history);
        settings.rename_active_profile("Renamed").unwrap();
        assert_eq!(settings.active_profile, id);
        assert!(
            settings
                .profiles
                .iter()
                .any(|p| p.id == id && p.name == "Renamed")
        );
        assert!(settings.rename_active_profile("   ").is_err());
        assert!(settings.delete_profile(WORK_ID).is_err());
        settings.delete_profile(&id).unwrap();
        assert_eq!(settings.active_profile, WORK_ID);
        assert!(!settings.profiles.iter().any(|p| p.id == id));
        let copy_pos = settings
            .profiles
            .iter()
            .position(|p| p.id == copy_id)
            .unwrap();
        settings.profiles[copy_pos].values.history = false;
        settings.reset_profile(&copy_id).unwrap();
        assert!(settings.profiles[copy_pos].values.history);
        settings.profiles[copy_pos].values.history = false;
        settings.reset_profile(GAMING_ID).unwrap();
        assert!(
            settings
                .profiles
                .iter()
                .any(|p| p.id == GAMING_ID && p.values.history)
        );
    }

    #[test]
    fn profile_names_ids_and_limit_are_checked() {
        let mut settings = Settings::default();
        assert_eq!(
            settings.activate_profile("").unwrap_err(),
            ProfileError::NotFound
        );
        assert_eq!(
            settings.create_profile("  ").unwrap_err(),
            ProfileError::Name
        );
        assert_eq!(
            settings
                .create_profile(&"x".repeat(MAX_NAME_CHARS + 1))
                .unwrap_err(),
            ProfileError::Name
        );
        for _ in 0..(MAX_PROFILES - settings.profiles.len()) {
            settings.create_profile("p").unwrap();
        }
        assert_eq!(
            settings.create_profile("full").unwrap_err(),
            ProfileError::Limit
        );
        assert!(
            settings
                .profiles
                .iter()
                .map(|p| &p.id)
                .collect::<std::collections::BTreeSet<_>>()
                .len()
                == MAX_PROFILES
        );
        settings.profiles[1].name = "x".repeat(MAX_NAME_CHARS + 1);
        settings.migrate();
        assert!(settings.profiles[1].name.chars().count() <= MAX_NAME_CHARS);
    }

    #[test]
    fn old_settings_get_presets_without_losing_current_values() {
        let json = r#"{
            "closeToTray": false,
            "trayIcon": "number",
            "history": false,
            "minimizedInterval": 10000,
            "rules": [{"id":"r1","name":"a.exe","enabled":true}],
            "language": "en-US"
        }"#;
        let mut settings: Settings = serde_json::from_str(json).unwrap();
        settings.migrate();
        assert_eq!(settings.profiles.len(), 4);
        assert_eq!(settings.active_profile, WORK_ID);
        assert!(!settings.close_to_tray);
        assert!(!settings.history);
        assert_eq!(settings.minimized_interval, 10_000);
        assert_eq!(settings.rules.len(), 1);
        let work = &settings.profiles[0];
        assert_eq!(work.preset, "work");
        assert!(!work.values.history);
        assert_eq!(work.values.rules.len(), 1);
        assert_eq!(settings.language, Language::from("en-US".to_owned()));
    }

    #[test]
    fn damaged_profile_entries_are_rebuilt_or_dropped() {
        let mut settings = Settings {
            profiles: vec![
                Profile {
                    id: WORK_ID.into(),
                    preset: "other".into(),
                    name: "Custom".into(),
                    values: ProfileValues {
                        minimized_interval: 123,
                        ..ProfileValues::default()
                    },
                },
                Profile {
                    id: "profile-1".into(),
                    preset: "gaming".into(),
                    name: "  ".into(),
                    values: ProfileValues::default(),
                },
                Profile {
                    id: "profile-1".into(),
                    preset: String::new(),
                    name: "dup".into(),
                    values: ProfileValues::default(),
                },
            ],
            ..Settings::default()
        };
        settings.active_profile = "missing".into();
        settings.migrate();
        let ids: Vec<&str> = settings.profiles.iter().map(|p| p.id.as_str()).collect();
        assert_eq!(
            ids,
            [
                WORK_ID,
                GAMING_ID,
                POWER_ID,
                SERVER_ID,
                "profile-1",
                "profile-2"
            ]
        );
        assert_eq!(settings.active_profile, WORK_ID);
        let work = &settings.profiles[0];
        assert_eq!(work.name, "Custom");
        assert_eq!(work.values.minimized_interval, DEFAULT_BACKGROUND_INTERVAL);
        let user = settings
            .profiles
            .iter()
            .find(|p| p.id == "profile-2")
            .unwrap();
        assert!(user.preset.is_empty());
    }

    #[test]
    fn active_profile_and_edits_survive_restart_and_export() {
        let directory =
            std::env::temp_dir().join(format!("goodgood-settings-profiles-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&directory);
        std::fs::create_dir_all(&directory).unwrap();
        let path = directory.join("settings.json");
        let store = SettingsStore::load(path.clone());
        store
            .update(|s| {
                s.activate_profile(GAMING_ID).unwrap();
            })
            .unwrap();
        store.update(|s| s.tray_card = false).unwrap();
        let reloaded = SettingsStore::load(path.clone()).get();
        assert_eq!(reloaded.active_profile, GAMING_ID);
        assert!(!reloaded.tray_card);
        let gaming = reloaded
            .profiles
            .iter()
            .find(|profile| profile.id == GAMING_ID)
            .unwrap();
        assert!(!gaming.values.tray_card);
        let bytes = crate::settings::transfer::export(
            &reloaded,
            &Default::default(),
            "2026.12.1",
            "2026-12-10T04:00:00Z",
        )
        .unwrap();
        let imported = crate::settings::transfer::parse(&bytes).unwrap();
        assert_eq!(imported.settings.active_profile, GAMING_ID);
        assert!(
            !imported
                .settings
                .profiles
                .iter()
                .find(|profile| profile.id == GAMING_ID)
                .unwrap()
                .values
                .tray_card
        );
        let _ = std::fs::remove_dir_all(&directory);
    }
}
