//! Automatic snapshots of portable settings and interface preferences, kept
//! in the local application data directory.
//!
//! A snapshot is a regular GoodGood settings export file (see
//! [`super::transfer`]) with a `reason` field, so import validation and the
//! rollback of a failed save are reused. Snapshots never leave this computer.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::Settings;
use super::transfer::{ImportPlan, ImportSaveError, ImportedConfig, TransferError};
use crate::preferences::Preferences;

/// The folder name under the local application data directory.
pub const FOLDER: &str = "settings-backups";
/// The number of snapshots kept; older ones are pruned.
pub const MAX_BACKUPS: usize = 20;
/// Snapshots older than this many days are pruned.
pub const MAX_AGE_SECS: u64 = 30 * 24 * 60 * 60;

/// Why a snapshot was written.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum BackupReason {
    /// Just before a profile switch or a preset reset.
    ProfileSwitch,
    /// Just before an imported configuration is applied.
    Import,
    /// When a new version first reads settings saved by an older one.
    Update,
    /// When the user chooses "Back up now".
    Manual,
    /// Just before a snapshot is restored.
    BeforeRestore,
}

impl BackupReason {
    pub const ALL: [Self; 5] = [
        Self::ProfileSwitch,
        Self::Import,
        Self::Update,
        Self::Manual,
        Self::BeforeRestore,
    ];

    /// Its stable key in the file and in the locale catalogs.
    pub fn key(self) -> &'static str {
        match self {
            Self::ProfileSwitch => "profileSwitch",
            Self::Import => "import",
            Self::Update => "update",
            Self::Manual => "manual",
            Self::BeforeRestore => "beforeRestore",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|reason| reason.key() == key)
    }
}

/// One snapshot as the settings page lists it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BackupEntry {
    /// The file name inside the backup folder.
    pub id: String,
    /// Seconds since the Unix epoch, from the file name or file time.
    pub created_at: u64,
    pub exported_at: Option<String>,
    /// A [`BackupReason::key`], or `unknown` for a file without a known reason.
    pub reason: String,
    pub app_version: Option<String>,
    pub size: u64,
    /// A transfer error code when the snapshot cannot be restored.
    pub error: Option<String>,
}

impl BackupEntry {
    pub fn restorable(&self) -> bool {
        self.error.is_none()
    }
}

/// Why writing, reading or deleting a snapshot failed.
#[derive(Debug)]
pub enum BackupError {
    InvalidId,
    Transfer(TransferError),
    Io(std::io::Error),
}

impl BackupError {
    /// A stable code the interface translates to its own message.
    pub fn code(&self) -> &'static str {
        match self {
            Self::InvalidId => "invalidId",
            Self::Transfer(error) => error.code(),
            Self::Io(_) => "io",
        }
    }
}

/// Why restoring a snapshot failed. The local settings and preferences stay
/// as they were unless the failure is a rollback failure.
#[derive(Debug)]
pub enum RestoreError {
    InvalidId,
    Transfer(TransferError),
    Backup(BackupError),
    /// The snapshot read fine but a setting, such as a shortcut, is invalid.
    Invalid(&'static str),
    Preferences(std::io::Error),
    Settings(std::io::Error),
    Rollback,
}

impl RestoreError {
    pub fn code(&self) -> &'static str {
        match self {
            Self::InvalidId => "invalidId",
            Self::Transfer(error) => error.code(),
            Self::Backup(error) => error.code(),
            Self::Invalid(code) => code,
            Self::Preferences(_) => "preferences",
            Self::Settings(_) => "settings",
            Self::Rollback => "rollback",
        }
    }
}

/// A restoration that reached both files.
#[derive(Debug)]
pub struct Restored {
    pub plan: ImportPlan,
    /// The snapshot of the state replaced by the restore.
    pub pre_backup: BackupEntry,
}

/// The snapshot folder inside the local application data directory.
pub fn folder(local_data: &Path) -> PathBuf {
    local_data.join(FOLDER)
}

fn valid_id(id: &str) -> bool {
    id.starts_with("backup-")
        && id.ends_with(".json")
        && id.len() <= 200
        && !id.contains('/')
        && !id.contains('\\')
        && !id.contains("..")
        && !id.chars().any(char::is_control)
}

fn timestamp_of_name(name: &str) -> Option<u64> {
    let rest = name.strip_prefix("backup-")?;
    let stamp = rest.split('-').next()?;
    stamp.parse::<u64>().ok()
}

fn modified_secs(path: &Path) -> Option<u64> {
    std::fs::metadata(path)
        .ok()?
        .modified()
        .ok()?
        .duration_since(std::time::UNIX_EPOCH)
        .ok()
        .map(|duration| duration.as_secs())
}

fn write_snapshot(
    dir: &Path,
    settings: &Settings,
    preferences: &Preferences,
    app_version: &str,
    exported_at: &str,
    reason: BackupReason,
    now_secs: u64,
) -> Result<BackupEntry, BackupError> {
    std::fs::create_dir_all(dir).map_err(BackupError::Io)?;
    let bytes = super::transfer::export_with_reason(
        settings,
        preferences,
        app_version,
        exported_at,
        Some(reason.key()),
    )
    .map_err(|_| BackupError::Transfer(TransferError::Corrupt))?;
    for attempt in 0..1000u32 {
        let name = format!("backup-{now_secs:010}-{}-{attempt}.json", reason.key());
        let path = dir.join(&name);
        if path.exists() {
            continue;
        }
        super::transfer::write_file(&path, &bytes).map_err(BackupError::Transfer)?;
        prune(dir, now_secs);
        return Ok(BackupEntry {
            id: name,
            created_at: now_secs,
            exported_at: Some(exported_at.to_owned()),
            reason: reason.key().to_owned(),
            app_version: Some(app_version.to_owned()),
            size: bytes.len() as u64,
            error: None,
        });
    }
    Err(BackupError::Transfer(TransferError::Corrupt))
}

/// Writes a snapshot and prunes old ones. `now_secs` is the snapshot's time
/// and the reference for retention.
pub fn create(
    dir: &Path,
    settings: &Settings,
    preferences: &Preferences,
    app_version: &str,
    exported_at: &str,
    reason: BackupReason,
    now_secs: u64,
) -> Result<BackupEntry, BackupError> {
    write_snapshot(
        dir,
        settings,
        preferences,
        app_version,
        exported_at,
        reason,
        now_secs,
    )
}

/// Writes an automatic snapshot, logging a failure by reason and error code
/// only (never settings values) so the caller can continue.
pub fn automatic(
    dir: &Path,
    settings: &Settings,
    preferences: &Preferences,
    app_version: &str,
    reason: BackupReason,
    now_secs: u64,
) -> Option<BackupEntry> {
    let exported_at = super::transfer::format_exported_at(now_secs);
    match write_snapshot(
        dir,
        settings,
        preferences,
        app_version,
        &exported_at,
        reason,
        now_secs,
    ) {
        Ok(entry) => Some(entry),
        Err(error) => {
            goodgood_core::diagnostics::warn(
                "create settings backup",
                format!(
                    "reason={}; error={}; path={}",
                    reason.key(),
                    error.code(),
                    goodgood_core::diagnostics::path(dir)
                ),
            );
            None
        }
    }
}

/// Writes the backup of the settings an update first reads, once per
/// application version; an existing update snapshot of the same version is
/// reused instead of adding another.
pub fn ensure_update_backup(
    dir: &Path,
    settings: &Settings,
    preferences: &Preferences,
    app_version: &str,
    now_secs: u64,
) -> Option<BackupEntry> {
    let existing = list(dir);
    if existing.iter().any(|entry| {
        entry.restorable()
            && entry.reason == BackupReason::Update.key()
            && entry.app_version.as_deref() == Some(app_version)
    }) {
        return None;
    }
    automatic(
        dir,
        settings,
        preferences,
        app_version,
        BackupReason::Update,
        now_secs,
    )
}

/// Lists snapshots newest first. Damaged or newer-format files are listed with
/// the transfer error code that keeps them from being restored.
pub fn list(dir: &Path) -> Vec<BackupEntry> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for entry in entries.flatten() {
        let Ok(name) = entry.file_name().into_string() else {
            continue;
        };
        if !valid_id(&name) {
            continue;
        }
        let path = entry.path();
        let size = entry.metadata().map(|meta| meta.len()).unwrap_or(0);
        let created_at = timestamp_of_name(&name)
            .or_else(|| modified_secs(&path))
            .unwrap_or(0);
        match super::transfer::read_file(&path) {
            Ok(imported) => {
                let reason = imported
                    .reason
                    .as_deref()
                    .and_then(BackupReason::from_key)
                    .map(BackupReason::key)
                    .unwrap_or("unknown");
                out.push(BackupEntry {
                    id: name,
                    created_at,
                    exported_at: imported.exported_at,
                    reason: reason.to_owned(),
                    app_version: imported.app_version,
                    size,
                    error: None,
                });
            }
            Err(error) => out.push(BackupEntry {
                id: name,
                created_at,
                exported_at: None,
                reason: "unknown".to_owned(),
                app_version: None,
                size,
                error: Some(error.code().to_owned()),
            }),
        }
    }
    out.sort_by(|left, right| {
        right
            .created_at
            .cmp(&left.created_at)
            .then_with(|| right.id.cmp(&left.id))
    });
    out
}

/// Deletes snapshots beyond the newest [`MAX_BACKUPS`] or older than
/// [`MAX_AGE_SECS`]. Only files named like snapshots are touched.
pub fn prune(dir: &Path, now_secs: u64) -> usize {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return 0;
    };
    let mut files: Vec<(u64, PathBuf)> = entries
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name().into_string().ok()?;
            if !name.starts_with("backup-") || !name.ends_with(".json") {
                return None;
            }
            let path = entry.path();
            let stamp = timestamp_of_name(&name)
                .or_else(|| modified_secs(&path))
                .unwrap_or(0);
            Some((stamp, path))
        })
        .collect();
    files.sort_by(|left, right| right.0.cmp(&left.0).then_with(|| right.1.cmp(&left.1)));
    let cutoff = now_secs.saturating_sub(MAX_AGE_SECS);
    let mut removed = 0;
    for (index, (stamp, path)) in files.into_iter().enumerate() {
        if index < MAX_BACKUPS && stamp >= cutoff {
            continue;
        }
        match std::fs::remove_file(&path) {
            Ok(()) => removed += 1,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => goodgood_core::diagnostics::warn(
                "prune settings backups",
                format!(
                    "{}; path={}",
                    goodgood_core::diagnostics::io(&error),
                    goodgood_core::diagnostics::path(&path)
                ),
            ),
        }
    }
    removed
}

/// Reads and validates one snapshot by its id.
pub fn read_backup(dir: &Path, id: &str) -> Result<ImportedConfig, RestoreError> {
    if !valid_id(id) {
        return Err(RestoreError::InvalidId);
    }
    super::transfer::read_file(&dir.join(id)).map_err(RestoreError::Transfer)
}

/// Deletes a snapshot. Missing files are treated as already deleted.
pub fn delete(dir: &Path, id: &str) -> Result<(), BackupError> {
    if !valid_id(id) {
        return Err(BackupError::InvalidId);
    }
    match std::fs::remove_file(dir.join(id)) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(BackupError::Io(error)),
    }
}

/// Restores the named snapshot: validates it, backs up the current settings
/// and preferences first, then writes preferences and settings with the
/// import flow's rollback. `validate` checks the merged settings (such as its
/// shortcut combination) before anything is written; `save_settings`
/// persists the merged settings.
#[allow(clippy::too_many_arguments)]
pub fn restore(
    dir: &Path,
    id: &str,
    local_settings: &Settings,
    local_preferences: &Preferences,
    preferences_path: &Path,
    app_version: &str,
    now_secs: u64,
    validate: impl FnOnce(&mut Settings) -> Result<(), &'static str>,
    save_settings: impl FnOnce(&Settings) -> std::io::Result<()>,
) -> Result<Restored, RestoreError> {
    let imported = read_backup(dir, id)?;
    let mut plan = super::transfer::plan(&imported, local_settings, local_preferences);
    validate(&mut plan.settings).map_err(RestoreError::Invalid)?;
    let exported_at = super::transfer::format_exported_at(now_secs);
    let pre_backup = create(
        dir,
        local_settings,
        local_preferences,
        app_version,
        &exported_at,
        BackupReason::BeforeRestore,
        now_secs,
    )
    .map_err(RestoreError::Backup)?;
    super::transfer::save_import(preferences_path, &plan, local_preferences, save_settings)
        .map_err(|error| match error {
            ImportSaveError::Preferences(error) => RestoreError::Preferences(error),
            ImportSaveError::Settings(error) => RestoreError::Settings(error),
            ImportSaveError::Rollback => RestoreError::Rollback,
        })?;
    Ok(Restored { plan, pre_backup })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::{Language, Settings, Theme};
    use goodgood_core::i18n::Locale;
    use serde_json::json;

    fn scratch(tag: &str) -> PathBuf {
        let directory = std::env::temp_dir().join(format!(
            "goodgood-backup-{tag}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&directory).unwrap();
        directory
    }

    fn custom_settings() -> Settings {
        Settings {
            theme: Theme::Dark,
            close_to_tray: false,
            rules: vec![goodgood_core::rules::ProcessRule {
                id: "r1".into(),
                name: "game.exe".into(),
                enabled: true,
                ..Default::default()
            }],
            ..Settings::default()
        }
    }

    fn custom_preferences() -> Preferences {
        Preferences::from([
            ("navPosition".to_owned(), json!("side")),
            ("fontSize".to_owned(), json!(15)),
        ])
    }

    #[test]
    fn snapshots_share_the_export_format_and_keep_their_metadata() {
        let dir = scratch("metadata");
        let settings = custom_settings();
        let preferences = custom_preferences();
        let entry = create(
            &dir,
            &settings,
            &preferences,
            "2099.1.0",
            "2026-12-10T04:00:00Z",
            BackupReason::ProfileSwitch,
            1_796_875_200,
        )
        .unwrap();
        assert_eq!(entry.reason, "profileSwitch");
        assert_eq!(entry.app_version.as_deref(), Some("2099.1.0"));
        assert_eq!(entry.created_at, 1_796_875_200);
        assert!(entry.restorable());
        assert!(entry.id.starts_with("backup-"));
        assert!(entry.id.ends_with(".json"));

        let listed = list(&dir);
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0], entry);
        // An ordinary settings import accepts the snapshot and ignores the
        // extra reason field.
        let imported = super::super::transfer::read_file(&dir.join(&entry.id)).unwrap();
        assert_eq!(imported.reason.as_deref(), Some("profileSwitch"));
        assert_eq!(imported.settings.theme, Theme::Dark);
        assert!(!imported.settings.close_to_tray);
        assert_eq!(imported.settings.rules, settings.rules);
        assert_eq!(imported.preferences, preferences);
        // A portable export drops the machine-local fields, as an export does.
        assert!(!imported.settings.kernel_sensors);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn retention_prunes_old_snapshots_by_count_and_age() {
        let dir = scratch("retention");
        let settings = Settings::default();
        let preferences = Preferences::new();
        for step in 0..(MAX_BACKUPS + 4) as u64 {
            create(
                &dir,
                &settings,
                &preferences,
                "1.0.0",
                "2026-12-10T04:00:00Z",
                BackupReason::Manual,
                1_000_000 + step,
            )
            .unwrap();
        }
        let listed = list(&dir);
        assert_eq!(listed.len(), MAX_BACKUPS);
        let stamps: Vec<u64> = listed.iter().map(|entry| entry.created_at).collect();
        let expected: Vec<u64> = (1_000_000 + 4..1_000_000 + MAX_BACKUPS as u64 + 4)
            .rev()
            .collect();
        assert_eq!(stamps, expected);

        // Age: a snapshot beyond 30 days is removed even within the count.
        let dir = scratch("age");
        create(
            &dir,
            &settings,
            &preferences,
            "1.0.0",
            "2026-12-10T04:00:00Z",
            BackupReason::Manual,
            100,
        )
        .unwrap();
        create(
            &dir,
            &settings,
            &preferences,
            "1.0.0",
            "2026-12-10T04:00:00Z",
            BackupReason::Manual,
            100 + MAX_AGE_SECS + 1,
        )
        .unwrap();
        let listed = list(&dir);
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].created_at, 100 + MAX_AGE_SECS + 1);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn damaged_newer_and_invalid_ids_are_handled_safely() {
        let dir = scratch("damaged");
        assert!(list(&dir).is_empty());
        assert!(list(&dir.join("missing")).is_empty());
        let wrong_stamp = {
            let name = "backup-0000000001-manual-0.json";
            std::fs::write(
                dir.join(name),
                b"{\"format\":\"goodgood-settings\",\"formatVersion\":1",
            )
            .unwrap();
            name
        };
        let newer = "backup-0000000002-manual-0.json";
        std::fs::write(
            dir.join(newer),
            r#"{"format":"goodgood-settings","formatVersion":99,"settings":{},"preferences":{}}"#,
        )
        .unwrap();
        let listed = list(&dir);
        assert_eq!(listed.len(), 2);
        let newer_entry = listed.iter().find(|entry| entry.id == newer).unwrap();
        assert_eq!(newer_entry.error.as_deref(), Some("newerVersion"));
        let corrupt_entry = listed.iter().find(|entry| entry.id == wrong_stamp).unwrap();
        assert_eq!(corrupt_entry.error.as_deref(), Some("corrupt"));
        assert!(!corrupt_entry.restorable());

        // Restoring damaged files fails with a code and touches nothing.
        assert_eq!(read_backup(&dir, newer).unwrap_err().code(), "newerVersion");
        assert_eq!(
            read_backup(&dir, wrong_stamp).unwrap_err().code(),
            "corrupt"
        );
        assert_eq!(
            read_backup(&dir, "../settings.json").unwrap_err().code(),
            "invalidId"
        );
        assert_eq!(delete(&dir, "../x").unwrap_err().code(), "invalidId");
        delete(&dir, wrong_stamp).unwrap();
        delete(&dir, wrong_stamp).unwrap();
        assert!(!dir.join(wrong_stamp).exists());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn restore_backs_up_the_current_state_first_and_rolls_back_on_failure() {
        let root = scratch("restore");
        let backups = root.join("backups");
        let preferences_path = root.join("preferences.json");
        let target = custom_settings();
        let target_preferences = custom_preferences();
        let entry = create(
            &backups,
            &target,
            &target_preferences,
            "1.0.0",
            "2026-12-10T04:00:00Z",
            BackupReason::Manual,
            1_000,
        )
        .unwrap();

        let local = Settings {
            language: Language::Locale(Locale::EnUs),
            theme: Theme::Light,
            ..Settings::default()
        };
        let local_preferences = Preferences::from([("fontSize".to_owned(), json!(18))]);
        crate::preferences::replace(&preferences_path, &local_preferences).unwrap();
        let saved = std::cell::RefCell::new(None);
        let restored = restore(
            &backups,
            &entry.id,
            &local,
            &local_preferences,
            &preferences_path,
            "2099.1.0",
            2_000,
            |_| Ok(()),
            |settings| {
                *saved.borrow_mut() = Some(settings.clone());
                Ok(())
            },
        )
        .unwrap();
        assert_eq!(restored.plan.settings.theme, Theme::Dark);
        assert_eq!(
            restored.plan.preferences.get("navPosition"),
            Some(&json!("side"))
        );
        // The portable settings from the backup return; machine-local fields
        // such as onboarding stay as they were.
        assert_eq!(restored.plan.settings.language, Language::default());
        assert_eq!(restored.plan.settings.onboarding, local.onboarding);
        assert_eq!(saved.borrow().as_ref().unwrap().theme, Theme::Dark);
        let on_disk = crate::preferences::load(&preferences_path).unwrap();
        assert_eq!(on_disk.get("navPosition"), Some(&json!("side")));
        // The state replaced by the restore was backed up first.
        let listed = list(&backups);
        let pre = listed
            .iter()
            .find(|backup| backup.id == restored.pre_backup.id)
            .unwrap();
        assert_eq!(pre.reason, "beforeRestore");
        let previous = read_backup(&backups, &pre.id).unwrap();
        assert_eq!(previous.settings.theme, Theme::Light);
        assert_eq!(previous.preferences, local_preferences);

        // A failed settings save rolls the preference file back and leaves
        // the caller's settings untouched.
        crate::preferences::replace(&preferences_path, &local_preferences).unwrap();
        let failure = restore(
            &backups,
            &entry.id,
            &local,
            &local_preferences,
            &preferences_path,
            "2099.1.0",
            3_000,
            |_| Ok(()),
            |_| Err(std::io::Error::other("disk full")),
        );
        assert!(matches!(failure, Err(RestoreError::Settings(_))));
        assert_eq!(
            crate::preferences::load(&preferences_path).unwrap(),
            local_preferences
        );
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn automatic_snapshots_record_their_reason_and_validation_guards_restore() {
        let dir = scratch("automatic");
        let settings = custom_settings();
        let preferences = custom_preferences();
        for (index, reason) in [
            BackupReason::ProfileSwitch,
            BackupReason::Import,
            BackupReason::Manual,
        ]
        .into_iter()
        .enumerate()
        {
            let entry = automatic(
                &dir,
                &settings,
                &preferences,
                "2099.1.0",
                reason,
                5_000 + index as u64,
            )
            .unwrap();
            assert_eq!(entry.reason, reason.key());
            let imported = read_backup(&dir, &entry.id).unwrap();
            assert_eq!(imported.reason.as_deref(), Some(reason.key()));
        }
        let listed = list(&dir);
        assert_eq!(listed.len(), 3);
        for reason in ["profileSwitch", "import", "manual"] {
            assert!(listed.iter().any(|entry| entry.reason == reason));
        }

        // An invalid shortcut refuses the restore before anything is backed
        // up or written.
        let root = scratch("validate");
        let backups = root.join("backups");
        let preferences_path = root.join("preferences.json");
        crate::preferences::replace(&preferences_path, &preferences).unwrap();
        let entry = create(
            &backups,
            &custom_settings(),
            &preferences,
            "1.0.0",
            "2026-12-10T04:00:00Z",
            BackupReason::Manual,
            1_000,
        )
        .unwrap();
        let rejected = restore(
            &backups,
            &entry.id,
            &Settings::default(),
            &Preferences::new(),
            &preferences_path,
            "2099.1.0",
            2_000,
            |_| Err("hotkeyInvalid"),
            |_| Ok(()),
        );
        assert!(matches!(
            rejected,
            Err(RestoreError::Invalid("hotkeyInvalid"))
        ));
        assert_eq!(list(&backups).len(), 1);
        assert_eq!(
            crate::preferences::load(&preferences_path).unwrap(),
            preferences
        );
        std::fs::remove_dir_all(root).unwrap();
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn update_snapshots_are_written_once_per_version_and_failures_are_not_fatal() {
        let dir = scratch("update");
        let settings = Settings::default();
        let preferences = Preferences::new();
        let first = ensure_update_backup(&dir, &settings, &preferences, "2099.1.0", 1_000).unwrap();
        assert_eq!(first.reason, "update");
        assert!(ensure_update_backup(&dir, &settings, &preferences, "2099.1.0", 1_100).is_none());
        let next = ensure_update_backup(&dir, &settings, &preferences, "2099.2.0", 1_200).unwrap();
        assert_eq!(next.app_version.as_deref(), Some("2099.2.0"));
        assert_eq!(list(&dir).len(), 2);

        // A directory that cannot be created logs and returns none instead of
        // failing the caller.
        let blocker = dir.join("blocked");
        std::fs::write(&blocker, b"file").unwrap();
        assert!(
            automatic(
                &blocker.join("nested"),
                &settings,
                &preferences,
                "2099.1.0",
                BackupReason::ProfileSwitch,
                1_000,
            )
            .is_none()
        );
        std::fs::remove_dir_all(dir).unwrap();
    }
}
