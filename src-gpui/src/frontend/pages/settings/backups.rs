//! Settings backups: the local snapshots written before profile switches,
//! imports, updates and manual backups, with restore and delete controls.

use super::*;
use crate::frontend::widgets::Tone;

/// A snapshot time in the local time zone: `YYYY-MM-DD HH:MM`.
fn backup_time(secs: u64) -> String {
    let Ok(value) = time::OffsetDateTime::from_unix_timestamp(secs as i64) else {
        return label("format.missing");
    };
    let offset = time::UtcOffset::current_local_offset().unwrap_or(time::UtcOffset::UTC);
    let value = value.to_offset(offset);
    format!(
        "{:04}-{:02}-{:02} {:02}:{:02}",
        value.year(),
        u8::from(value.month()),
        value.day(),
        value.hour(),
        value.minute()
    )
}

fn reason_text(key: &str) -> String {
    let locale_key = format!("settings.backups.reasons.{key}");
    let text = label(&locale_key);
    if text != locale_key {
        text
    } else {
        label("settings.backups.reasons.unknown")
    }
}

/// Words a backup or restore error code; codes shared with import/export use
/// the same texts there.
pub(super) fn backup_error_text(code: &str, fallback: &str) -> String {
    let key = format!("settings.backups.errors.{code}");
    let text = label(&key);
    if text != key {
        text
    } else {
        Desktop::transfer_error_text(code, fallback)
    }
}

#[derive(Clone)]
struct BackupView {
    id: String,
    created_at: u64,
    reason: String,
    app_version: String,
    error: Option<String>,
}

fn backup_view(entry: &Value) -> BackupView {
    BackupView {
        id: text(entry, "id").to_owned(),
        created_at: number(entry, "createdAt").max(0.) as u64,
        reason: reason_text(text(entry, "reason")),
        app_version: text(entry, "appVersion").to_owned(),
        error: entry["error"].as_str().map(str::to_owned),
    }
}

impl Desktop {
    /// The settings backups card: "Back up now", the snapshot list with each
    /// snapshot's time, reason and version, and restore/delete controls.
    pub(super) fn backup_cards(
        &mut self,
        cards: &mut Vec<(CardWidth, AnyElement)>,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let p = self.palette;
        let busy = self.ui.busy.contains("settingsBackup");
        let entries = self
            .data
            .get("settingsBackups")
            .and_then(Value::as_array)
            .cloned();
        let create = self
            .btn(
                "settings-backup-now",
                label("settings.backups.create"),
                Some("SaveFolderIcon"),
                Tone::Plain,
            )
            .inert(busy)
            .on_click(cx.listener(|this, _, window, cx| this.create_backup(window, cx)))
            .into_any_element();
        let mut controls = div().flex().flex_col().gap(px(8.)).w_full();
        let header = div()
            .flex()
            .items_center()
            .justify_between()
            .gap(px(12.))
            .w_full()
            .child(
                div()
                    .text_size(theme::font(12.))
                    .text_color(p.muted)
                    .when_some(entries.as_ref().map(Vec::len), |d, count| {
                        d.child(tr!("settings.backups.count", count = count))
                    }),
            )
            .child(create);
        controls = controls.child(header);
        match entries {
            None => {
                controls = controls.child(
                    div()
                        .text_size(theme::font(12.5))
                        .text_color(p.muted)
                        .child(label("settings.backups.loading")),
                );
            }
            Some(list) if list.is_empty() => {
                controls = controls.child(
                    div()
                        .text_size(theme::font(12.5))
                        .text_color(p.muted)
                        .child(label("settings.backups.empty")),
                );
            }
            Some(list) => {
                let rows = list
                    .iter()
                    .map(|entry| self.backup_row(&backup_view(entry), busy, cx))
                    .collect::<Vec<_>>();
                controls = controls.children(rows);
            }
        }
        cards.push((
            CardWidth::Full,
            self.setting_wrapping(
                "settingsBackups",
                self.glyph("SaveFolderIcon"),
                label("settings.backups.title"),
                Some(label("settings.backups.desc").into_any_element()),
                self.ui.errors.get("backups").cloned(),
                vec![controls.into_any_element()],
            ),
        ));
    }

    fn backup_row(&self, backup: &BackupView, busy: bool, cx: &mut Context<Self>) -> AnyElement {
        let p = self.palette;
        let date = backup_time(backup.created_at);
        let version = if backup.app_version.is_empty() {
            label("settings.backups.versionNone")
        } else {
            tr!("settings.backups.version", version = backup.app_version)
        };
        let mut details = div()
            .flex()
            .flex_col()
            .gap(px(2.))
            .min_w_0()
            .child(
                div()
                    .font_weight(theme::LABEL_WEIGHT)
                    .text_color(p.ink)
                    .child(date.clone()),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_x(px(10.))
                    .text_size(theme::font(12.))
                    .text_color(p.muted)
                    .child(backup.reason.clone())
                    .child(version),
            );
        if let Some(code) = &backup.error {
            details = details.child(
                div()
                    .text_size(theme::font(12.))
                    .text_color(p.danger)
                    .child(tr!(
                        "settings.backups.statusError",
                        error = backup_error_text(code, "settings.backups.errors.restoreFailed")
                    )),
            );
        }
        let restore = {
            let entry = backup.clone();
            self.btn_small(
                format!("backup-restore-{}", backup.id),
                label("settings.backups.restore"),
                Some("ResetIcon"),
                Tone::Plain,
            )
            .accessibility_label(tr!("settings.backups.restoreLabel", date = date.clone()))
            .inert(busy || backup.error.is_some())
            .on_click(cx.listener(move |this, _, window, cx| {
                this.confirm_restore_backup(entry.clone(), window, cx)
            }))
            .into_any_element()
        };
        let delete = {
            let entry = backup.clone();
            self.btn_small(
                format!("backup-delete-{}", backup.id),
                label("settings.backups.delete"),
                Some("TrashIcon"),
                Tone::Ghost,
            )
            .accessibility_label(tr!("settings.backups.deleteLabel", date = date.clone()))
            .inert(busy)
            .on_click(cx.listener(move |this, _, window, cx| {
                this.confirm_delete_backup(entry.clone(), window, cx)
            }))
            .into_any_element()
        };
        div()
            .flex()
            .items_center()
            .justify_between()
            .gap(px(12.))
            .w_full()
            .p(px(10.))
            .rounded(px(6.))
            .border_1()
            .border_color(p.stroke)
            .child(details)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .flex_shrink_0()
                    .child(restore)
                    .child(delete),
            )
            .into_any_element()
    }

    fn create_backup(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.ui.busy.contains("settingsBackup") {
            return;
        }
        self.ui.busy.insert("settingsBackup".into());
        self.ui.errors.remove("backups");
        self.request(
            "create_settings_backup",
            json!({"preferences": self.settings_preferences_json()}),
            Some("settingsBackups"),
            window,
            cx,
        );
        cx.notify();
    }

    fn confirm_restore_backup(
        &mut self,
        backup: BackupView,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let date = backup_time(backup.created_at);
        let body = if backup.app_version.is_empty() {
            tr!(
                "settings.backups.restoreBodyNoVersion",
                date = date,
                reason = backup.reason
            )
        } else {
            tr!(
                "settings.backups.restoreBody",
                date = date,
                reason = backup.reason,
                version = backup.app_version
            )
        };
        let id = backup.id;
        self.ask(
            label("settings.backups.restoreTitle"),
            body,
            label("settings.backups.restoreAccept"),
            false,
            move |this, window, cx| {
                if this.ui.busy.contains("settingsBackup") {
                    return;
                }
                this.ui.busy.insert("settingsBackup".into());
                this.ui.errors.remove("backups");
                this.request(
                    "restore_settings_backup",
                    json!({
                        "id": id.clone(),
                        "preferences": this.settings_preferences_json(),
                    }),
                    None,
                    window,
                    cx,
                );
                cx.notify();
            },
            window,
            cx,
        );
    }

    fn confirm_delete_backup(
        &mut self,
        backup: BackupView,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let date = backup_time(backup.created_at);
        let body = tr!(
            "settings.backups.deleteBody",
            date = date,
            reason = backup.reason
        );
        let id = backup.id;
        self.ask(
            label("settings.backups.deleteTitle"),
            body,
            label("settings.backups.deleteAccept"),
            true,
            move |this, window, cx| {
                if this.ui.busy.contains("settingsBackup") {
                    return;
                }
                this.ui.busy.insert("settingsBackup".into());
                this.ui.errors.remove("backups");
                this.request(
                    "delete_settings_backup",
                    json!({"id": id.clone()}),
                    Some("settingsBackups"),
                    window,
                    cx,
                );
                cx.notify();
            },
            window,
            cx,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::{backup_time, backup_view, reason_text};
    use serde_json::json;

    #[test]
    fn backup_rows_read_their_metadata_and_errors() {
        let entry = json!({
            "id": "backup-0000000001-manual-0.json",
            "createdAt": 1_796_875_200u64,
            "reason": "manual",
            "appVersion": "2099.1.0",
            "size": 123,
            "error": null
        });
        let view = backup_view(&entry);
        assert_eq!(view.id, "backup-0000000001-manual-0.json");
        assert_eq!(view.created_at, 1_796_875_200);
        assert_eq!(view.app_version, "2099.1.0");
        assert!(view.error.is_none());
        let broken = json!({
            "id": "backup-0000000002-manual-0.json",
            "createdAt": 1_796_875_300u64,
            "reason": "unknown",
            "appVersion": null,
            "size": 12,
            "error": "corrupt"
        });
        let view = backup_view(&broken);
        assert_eq!(view.error.as_deref(), Some("corrupt"));
        assert!(view.app_version.is_empty());
        assert!(!backup_time(1_796_875_200).is_empty());
        assert!(!reason_text("manual").is_empty());
    }
}
