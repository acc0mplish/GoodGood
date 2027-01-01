//! `--cli settings export|import`: portable settings files for deploying the
//! same configuration to several PCs.

use std::io::Write;
use std::path::{Path, PathBuf};

use goodgood_app::preferences::Preferences;
use goodgood_app::settings::transfer::{self, ImportedConfig, TransferError};
use goodgood_core::tr;
use serde_json::json;

use super::{CliError, write_json, write_text};

/// The application identifier whose config directory and instance mutex the
/// command line uses; it matches what `Options::parse` picks for the same
/// build.
fn identifier() -> String {
    if cfg!(debug_assertions) {
        goodgood_app::config::development_identifier(env!("CARGO_MANIFEST_DIR"))
    } else {
        goodgood_app::config::identifier().into()
    }
}

fn config_dir() -> Result<PathBuf, CliError> {
    std::env::var_os("APPDATA")
        .map(|base| PathBuf::from(base).join(identifier()))
        .ok_or_else(|| CliError::runtime(tr!("cli.settings.noConfigDir")))
}

fn local_data_dir() -> Option<PathBuf> {
    std::env::var_os("LOCALAPPDATA").map(|base| PathBuf::from(base).join(identifier()))
}

/// The local app data directory that belongs to `config` (`%APPDATA%\<id>`);
/// none for a configuration directory outside APPDATA, as in isolated tests.
fn local_data_for(config: &Path) -> Option<PathBuf> {
    let appdata = PathBuf::from(std::env::var_os("APPDATA")?);
    config.starts_with(appdata).then(local_data_dir).flatten()
}

fn error_text(error: &TransferError) -> String {
    match error {
        TransferError::TooLarge => tr!("cli.settings.error.tooLarge"),
        TransferError::NotGoodGoodSettings => tr!("cli.settings.error.notGoodGoodSettings"),
        TransferError::NewerVersion { version } => {
            tr!("cli.settings.error.newerVersion", version = version)
        }
        TransferError::Corrupt => tr!("cli.settings.error.corrupt"),
        TransferError::Io { kind, code } => {
            let detail = match code {
                Some(code) => format!("OS error {code}"),
                None => format!("{kind:?}"),
            };
            tr!("cli.settings.error.io", error = detail)
        }
    }
}

fn io_error(error: std::io::Error) -> CliError {
    CliError::runtime(tr!("cli.settings.error.io", error = error.to_string()))
}

fn read_import(path: &Path) -> Result<ImportedConfig, CliError> {
    let mut imported =
        transfer::read_file(path).map_err(|error| CliError::runtime(error_text(&error)))?;
    crate::settings::check_imported_hotkey(&mut imported.settings)
        .map_err(|_| CliError::runtime(tr!("cli.settings.hotkeyInvalid")))?;
    Ok(imported)
}

/// Writes an exported configuration from `config` to `target`.
fn export_dir(config: &Path, target: &Path) -> Result<usize, CliError> {
    let settings =
        crate::settings::SettingsStore::load_read_only(config.join("settings.json")).get();
    let preferences =
        goodgood_app::preferences::load(&config.join("preferences.json")).unwrap_or_default();
    let bytes = transfer::export(
        &settings,
        &preferences,
        env!("GOODGOOD_VERSION"),
        &transfer::format_exported_at(transfer::now_unix_secs()),
    )
    .map_err(|_| CliError::runtime(tr!("cli.settings.error.corrupt")))?;
    transfer::write_file(target, &bytes).map_err(|error| CliError::runtime(error_text(&error)))?;
    Ok(bytes.len())
}

struct ImportSummary {
    changed_settings: usize,
    changed_preferences: usize,
    rules: usize,
    unknown_keys: usize,
}

/// Applies `source` to `config`, keeping the machine-local fields and the
/// preferences that stay on this computer. Nothing is written when the file or
/// its hotkey is invalid; the preference replacement is put back if saving
/// the settings fails, and a failed put-back is reported.
fn import_dir(config: &Path, source: &Path) -> Result<ImportSummary, CliError> {
    let imported = read_import(source)?;
    let settings_path = config.join("settings.json");
    let store = crate::settings::SettingsStore::load(settings_path);
    let local_settings = store.get();
    let preferences_path = config.join("preferences.json");
    let local_preferences: Preferences =
        goodgood_app::preferences::load(&preferences_path).unwrap_or_default();
    let plan = transfer::plan(&imported, &local_settings, &local_preferences);
    if let Some(local) = local_data_for(config) {
        let _ = goodgood_app::settings::backup::automatic(
            &goodgood_app::settings::backup::folder(&local),
            &local_settings,
            &local_preferences,
            env!("GOODGOOD_VERSION"),
            goodgood_app::settings::backup::BackupReason::Import,
            transfer::now_unix_secs(),
        );
    }
    transfer::save_import(&preferences_path, &plan, &local_preferences, |settings| {
        store
            .update(|current| *current = settings.clone())
            .map(|_| ())
    })
    .map_err(|error| match error {
        transfer::ImportSaveError::Preferences(error)
        | transfer::ImportSaveError::Settings(error) => io_error(error),
        transfer::ImportSaveError::Rollback => {
            CliError::runtime(tr!("cli.settings.error.rollbackFailed"))
        }
    })?;
    Ok(ImportSummary {
        changed_settings: plan.changed_settings,
        changed_preferences: plan.changed_preferences,
        rules: plan.rules,
        unknown_keys: plan.unknown_keys,
    })
}

pub(super) fn cmd_settings(
    args: &[String],
    mut json: bool,
    out: &mut dyn Write,
) -> Result<(), CliError> {
    let mut action = None;
    let mut path = None;
    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
            "--json" => {
                json = true;
                index += 1;
            }
            arg if arg.starts_with("--") => {
                return Err(CliError::usage(tr!("cli.unknownOption", option = arg)));
            }
            arg if action.is_none() => {
                action = Some(arg);
                index += 1;
            }
            arg if path.is_none() => {
                path = Some(PathBuf::from(arg));
                index += 1;
            }
            arg => {
                return Err(CliError::usage(tr!("cli.unknownOption", option = arg)));
            }
        }
    }
    let action = action.ok_or_else(|| CliError::usage(tr!("cli.settings.actionRequired")))?;
    let path = path.ok_or_else(|| CliError::usage(tr!("cli.settings.pathRequired")))?;
    let config = config_dir()?;
    match action {
        "export" => {
            let bytes = export_dir(&config, &path)?;
            if json {
                write_json(
                    out,
                    &json!({
                        "exported": true,
                        "path": path.to_string_lossy(),
                        "bytes": bytes,
                    }),
                )
            } else {
                write_text(
                    out,
                    &tr!("cli.settings.exported", path = path.to_string_lossy()),
                )
            }
        }
        "import" => {
            if crate::instance::is_running(&identifier()) {
                return Err(CliError::runtime(tr!("cli.settings.appRunning")));
            }
            let summary = import_dir(&config, &path)?;
            if json {
                write_json(
                    out,
                    &json!({
                        "imported": true,
                        "changedSettings": summary.changed_settings,
                        "changedPreferences": summary.changed_preferences,
                        "rules": summary.rules,
                        "unknownKeys": summary.unknown_keys,
                    }),
                )
            } else {
                write_text(
                    out,
                    &tr!(
                        "cli.settings.imported",
                        settings = summary.changed_settings,
                        preferences = summary.changed_preferences
                    ),
                )?;
                if summary.rules > 0 {
                    write_text(
                        out,
                        &tr!("cli.settings.importedRules", count = summary.rules),
                    )?;
                }
                if summary.unknown_keys > 0 {
                    write_text(
                        out,
                        &tr!("cli.settings.importedUnknown", count = summary.unknown_keys),
                    )?;
                }
                Ok(())
            }
        }
        other => Err(CliError::usage(tr!(
            "cli.settings.unknownAction",
            action = other
        ))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::SettingsStore;
    use serde_json::Value;

    fn scratch(tag: &str) -> PathBuf {
        let directory = std::env::temp_dir().join(format!(
            "goodgood-cli-settings-{tag}-{}-{}",
            std::process::id(),
            transfer::now_unix_secs()
        ));
        std::fs::create_dir_all(&directory).unwrap();
        directory
    }

    #[test]
    fn export_and_import_round_trip_through_the_config_directory() {
        let root = scratch("roundtrip");
        let source = root.join("source");
        let target = root.join("target");
        std::fs::create_dir_all(&source).unwrap();
        std::fs::create_dir_all(&target).unwrap();
        let store = SettingsStore::load(source.join("settings.json"));
        store
            .update(|settings| {
                settings.theme = crate::settings::Theme::Dark;
                settings.close_to_tray = false;
                settings.update_check = false;
                settings.rules = vec![goodgood_core::rules::ProcessRule {
                    id: "r1".into(),
                    name: "game.exe".into(),
                    enabled: true,
                    priority: Some(goodgood_core::actions::Priority::High),
                    efficiency: None,
                    ..Default::default()
                }];
            })
            .unwrap();
        goodgood_app::preferences::replace(
            &source.join("preferences.json"),
            &Preferences::from([("navPosition".to_owned(), json!("side"))]),
        )
        .unwrap();
        let file = root.join("settings.json");
        let bytes = export_dir(&source, &file).unwrap();
        assert!(bytes > 0);
        let raw: Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
        assert_eq!(raw["format"], transfer::FORMAT_NAME);
        assert_eq!(raw["formatVersion"], 1);
        assert_eq!(raw["appVersion"], env!("GOODGOOD_VERSION"));
        assert_eq!(raw["settings"]["theme"], "dark");
        assert!(raw["settings"].get("onboarding").is_none());

        // The target keeps its local-only fields and its remembered program
        // kinds even though the file could not carry them.
        let target_store = SettingsStore::load(target.join("settings.json"));
        target_store
            .update(|settings| {
                settings.onboarding = 2;
                settings.seen_version = "2026.12.0".into();
                settings.kernel_sensors = true;
            })
            .unwrap();
        goodgood_app::preferences::replace(
            &target.join("preferences.json"),
            &Preferences::from([
                ("history.kinds".to_owned(), json!({"apps": ["local.exe"]})),
                ("navPosition".to_owned(), json!("top")),
            ]),
        )
        .unwrap();
        let summary = import_dir(&target, &file).unwrap();
        assert_eq!(summary.changed_settings, 5);
        assert_eq!(summary.changed_preferences, 1);
        assert_eq!(summary.rules, 1);
        assert_eq!(summary.unknown_keys, 0);
        let imported = SettingsStore::load(target.join("settings.json")).get();
        assert_eq!(imported.theme, crate::settings::Theme::Dark);
        assert!(!imported.close_to_tray);
        assert_eq!(imported.rules.len(), 1);
        assert_eq!(imported.active_profile, "preset-work");
        assert_eq!(imported.profiles.len(), 4);
        assert_eq!(imported.onboarding, 2);
        assert_eq!(imported.seen_version, "2026.12.0");
        assert!(imported.kernel_sensors);
        let prefs = goodgood_app::preferences::load(&target.join("preferences.json")).unwrap();
        assert_eq!(prefs["navPosition"], "side");
        assert_eq!(prefs["history.kinds"]["apps"], json!(["local.exe"]));
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn invalid_files_change_nothing_and_invalid_hotkeys_are_refused() {
        let root = scratch("invalid");
        let config = root.join("config");
        std::fs::create_dir_all(&config).unwrap();
        let store = SettingsStore::load(config.join("settings.json"));
        store
            .update(|settings| settings.theme = crate::settings::Theme::Light)
            .unwrap();
        goodgood_app::preferences::replace(
            &config.join("preferences.json"),
            &Preferences::from([("navPosition".to_owned(), json!("side"))]),
        )
        .unwrap();
        let settings_before = std::fs::read(config.join("settings.json")).unwrap();
        let prefs_before = std::fs::read(config.join("preferences.json")).unwrap();

        let bad = root.join("bad.json");
        std::fs::write(&bad, b"{not json").unwrap();
        assert!(import_dir(&config, &bad).is_err());
        let other = root.join("other.json");
        std::fs::write(&other, br#"{"format":"other"}"#).unwrap();
        assert!(import_dir(&config, &other).is_err());
        let hotkey = root.join("hotkey.json");
        std::fs::write(
            &hotkey,
            br#"{"format":"goodgood-settings","formatVersion":1,"settings":{"hotkey":"Ctrl+"},"preferences":{}}"#,
        )
        .unwrap();
        assert!(import_dir(&config, &hotkey).is_err());
        assert_eq!(
            std::fs::read(config.join("settings.json")).unwrap(),
            settings_before
        );
        assert_eq!(
            std::fs::read(config.join("preferences.json")).unwrap(),
            prefs_before
        );
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn export_leaves_a_damaged_settings_file_in_place() {
        let root = scratch("damaged-export");
        let config = root.join("config");
        std::fs::create_dir_all(&config).unwrap();
        let damaged = b"{\"onboarding\": 1, \"lang";
        std::fs::write(config.join("settings.json"), damaged).unwrap();
        let target = root.join("out.json");
        let bytes = export_dir(&config, &target).unwrap();
        assert!(bytes > 0);
        assert_eq!(
            std::fs::read(config.join("settings.json")).unwrap(),
            damaged
        );
        assert!(!config.join("settings.json.bad").exists());
        assert!(target.exists());
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn command_reports_usage_errors_and_json_output() {
        let root = scratch("command");
        let config = root.join("config");
        let target = root.join("out.json");
        let mut out = Vec::new();
        let error = cmd_settings(&[], false, &mut out).unwrap_err();
        assert!(error.message.contains("settings") || !error.message.is_empty());
        let error = cmd_settings(&["export".into()], false, &mut out).unwrap_err();
        assert!(!error.message.is_empty());
        let error = cmd_settings(&["bogus".into(), "p".into()], false, &mut out).unwrap_err();
        assert!(!error.message.is_empty());
        // Use the real config directory only for a path that must fail early
        // with an unknown option before touching it.
        let error = cmd_settings(
            &[
                "export".into(),
                target.to_string_lossy().into_owned(),
                "--nope".into(),
            ],
            true,
            &mut out,
        )
        .unwrap_err();
        assert!(!error.message.is_empty());
        let _ = config;
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_settings_write_failure_puts_the_preferences_back() {
        let root = scratch("rollback");
        let config = root.join("config");
        std::fs::create_dir_all(&config).unwrap();
        // A directory where settings.json should be makes the settings write fail.
        std::fs::create_dir(config.join("settings.json")).unwrap();
        let preferences = Preferences::from([
            ("navPosition".to_owned(), json!("top")),
            ("auditBefore".to_owned(), json!("C:/Users/me/report.json")),
        ]);
        goodgood_app::preferences::replace(&config.join("preferences.json"), &preferences).unwrap();
        let before = std::fs::read(config.join("preferences.json")).unwrap();
        let file = root.join("settings.json");
        std::fs::write(
            &file,
            br#"{"format":"goodgood-settings","formatVersion":1,"settings":{"theme":"dark"},"preferences":{"navPosition":"side"}}"#,
        )
        .unwrap();
        assert!(import_dir(&config, &file).is_err());
        assert_eq!(
            std::fs::read(config.join("preferences.json")).unwrap(),
            before
        );
        assert_eq!(
            goodgood_app::preferences::load(&config.join("preferences.json")).unwrap(),
            preferences
        );
        std::fs::remove_dir_all(root).unwrap();
    }
}
