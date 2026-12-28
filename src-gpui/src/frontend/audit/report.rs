//! Saving a report file from the audit page and printing it: the dialog's
//! format and original-values choices, the destination file, overwriting and
//! what came of the save or print. The host encodes and writes the file
//! (`audit_report`) and draws the print pages (`audit_print_job`).
use super::super::dialogs::Modal;
use super::super::*;
use super::AuditAction;
use super::evidence::narrow;
use goodgood_app::report::Format;
use gpui_kit::component::{ActiveTheme, dialog::Dialog};
use widgets::{ButtonExt, Field, Tone};

pub(in crate::frontend) const REPORT_WIDTH: f32 = 560.;
pub(in crate::frontend) const REPORT_EDGE: f32 = 24.;

/// The formats on offer, in the order they are shown; PDF is the default.
pub(super) const FORMATS: [Format; 6] = [
    Format::Html,
    Format::Json,
    Format::Csv,
    Format::Pdf,
    Format::Hwpx,
    Format::Xlsx,
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Notice {
    Saved {
        path: String,
        sensitive: bool,
        missing_glyphs: usize,
    },
    Printed {
        pages: usize,
        output: Option<String>,
    },
    PrintCancelled,
    PrintTimedOut,
    Problems(Vec<String>),
}

/// Choices and outcome of the report save dialog, kept in memory only.
pub(super) struct ReportSave {
    format: Format,
    sensitive: bool,
    asset_id: String,
    path: Option<String>,
    /// Whether the chosen path was there when it was picked.
    exists: bool,
    pub notice: Option<Notice>,
}

impl Default for ReportSave {
    fn default() -> Self {
        Self {
            format: Format::Pdf,
            sensitive: false,
            asset_id: String::new(),
            path: None,
            exists: false,
            notice: None,
        }
    }
}

fn file_name(path: &str) -> String {
    std::path::Path::new(path).file_name().map_or_else(
        || path.to_owned(),
        |name| name.to_string_lossy().into_owned(),
    )
}

impl ReportSave {
    /// Starts over with the defaults; the last notice belongs to the page's
    /// banner and stays until a new action clears it.
    pub(super) fn reset(&mut self) {
        let notice = self.notice.take();
        *self = Self {
            notice,
            ..Self::default()
        };
    }

    pub(super) fn format(&self) -> Format {
        self.format
    }

    pub(super) fn sensitive(&self) -> bool {
        self.sensitive
    }

    pub(super) fn path(&self) -> Option<&str> {
        self.path.as_deref()
    }

    pub(super) fn exists(&self) -> bool {
        self.exists
    }

    pub(super) fn can_save(&self) -> bool {
        self.path.is_some()
    }

    /// Choosing another format forgets the file picked for the old one, so
    /// the extension and filter always match the format sent.
    pub(super) fn choose_format(&mut self, format: Format) {
        if self.format != format {
            self.format = format;
            self.path = None;
            self.exists = false;
        }
    }

    pub(super) fn toggle_sensitive(&mut self) {
        self.sensitive = !self.sensitive;
    }

    pub(super) fn set_asset_id(&mut self, asset_id: String) {
        self.asset_id = asset_id;
    }

    pub(super) fn set_path(&mut self, path: Option<String>, exists: bool) {
        self.path = path;
        self.exists = exists;
    }

    /// The arguments of `audit_report_pick` for the chosen format.
    pub(super) fn pick_request(&self, checked_at: i64) -> Value {
        json!({
            "checkedAt": checked_at,
            "format": self.format.extension(),
        })
    }

    /// The arguments of `audit_report`. `overwrite` is true only after the
    /// user confirmed replacing an existing file.
    pub(super) fn save_request(&self, checked_at: i64, overwrite: bool) -> Value {
        let asset_id = self.asset_id.trim();
        json!({
            "path": self.path.clone().unwrap_or_default(),
            "format": self.format.extension(),
            "sensitive": self.sensitive,
            "assetId": (!asset_id.is_empty()).then_some(asset_id),
            "checkedAt": checked_at,
            "overwrite": overwrite,
        })
    }
}

impl Desktop {
    fn audit_report_saving(&self) -> bool {
        self.pending
            .values()
            .any(|pending| pending.command == "audit_report")
    }

    fn audit_printing(&self) -> bool {
        self.pending
            .values()
            .any(|pending| pending.command == "audit_print_job")
    }

    fn audit_report_busy(&self) -> bool {
        self.audit_running()
            || self.audit_changing()
            || self.audit_saving()
            || self.audit_report_saving()
            || self.audit_printing()
    }

    /// Whether there is a finished report to save or print now.
    fn audit_report_ready(&self) -> bool {
        self.audit_report().is_some() && !self.audit_report_busy()
    }

    pub(super) fn audit_report_open(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.audit_enabled() && self.audit_report_ready() {
            self.open_dialog("auditReport", json!({}), window, cx);
        }
    }

    pub(in crate::frontend) fn audit_report_prepare(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.audit.report.reset();
        self.audit.report.notice = None;
        let asset_id = self.audit.report.asset_id.clone();
        self.form("value", &asset_id, window, cx);
        if let Some(input) = self.forms.get("value").cloned() {
            self.ui.input_subscriptions.push(cx.subscribe_in(
                &input,
                window,
                |this, input, event, window, cx| {
                    if matches!(event, InputEvent::Change) {
                        this.audit
                            .report
                            .set_asset_id(input.read(cx).value().to_string());
                        window.refresh();
                    }
                },
            ));
        }
    }

    fn audit_report_pick_path(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.audit_enabled() {
            return;
        }
        let checked_at = self.audit_checked_at();
        let args = self.audit.report.pick_request(checked_at);
        self.request(
            "audit_report_pick",
            args,
            Some("auditReportPick"),
            window,
            cx,
        );
        cx.notify();
    }

    fn audit_report_save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.audit_enabled() || !self.audit_can_save() {
            return;
        }
        if let Some(input) = self.forms.get("value") {
            self.audit
                .report
                .set_asset_id(input.read(cx).value().to_string());
        }
        let checked_at = self.audit_checked_at();
        let needs_confirm = self.audit.report.exists();
        let args = self.audit.report.save_request(checked_at, needs_confirm);
        self.audit.report.notice = None;
        self.close_overlay(window, cx);
        if needs_confirm {
            let name = file_name(self.audit.report.path().unwrap_or_default());
            let title = label("auditPage.report.overwriteTitle");
            let body = tr!("auditPage.report.overwriteBody", name = name);
            let confirm = label("auditPage.report.overwrite");
            self.ask(
                title,
                body,
                confirm,
                false,
                move |this, window, cx| {
                    this.request(
                        "audit_report",
                        args.clone(),
                        Some("auditReport"),
                        window,
                        cx,
                    );
                },
                window,
                cx,
            );
        } else {
            self.request("audit_report", args, Some("auditReport"), window, cx);
        }
        cx.notify();
    }

    pub(super) fn audit_print(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.audit_enabled() || !self.audit_report_ready() {
            return;
        }
        self.audit.report.notice = None;
        // The printer chooser runs on the interface thread; the job it hands
        // over runs on a worker thread.
        self.request("audit_print_setup", json!({}), None, window, cx);
        cx.notify();
    }

    /// The answers of the printer chooser and the report save requests.
    pub(in crate::frontend) fn audit_report_arrived(
        &mut self,
        command: &str,
        args: &Value,
        result: Result<Value, Value>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.audit_enabled() {
            return;
        }
        match command {
            "audit_report_pick" => match result {
                Ok(Value::Null) => {}
                Ok(value) if value.is_object() => {
                    // A format chosen while the dialog was open makes the
                    // picked file belong to the old format.
                    let requested = args["format"].as_str();
                    if requested
                        .is_none_or(|requested| requested == self.audit.report.format().extension())
                    {
                        self.audit.report.set_path(
                            Some(text(&value, "path").to_owned()),
                            boolean(&value, "exists"),
                        );
                    }
                }
                Err(_) => {}
                _ => {}
            },
            "audit_report" => self.audit_report_finished(args, result, window, cx),
            "audit_print_job" => self.audit_print_finished(result),
            _ => {}
        }
        window.refresh();
        cx.notify();
    }

    /// The chooser runs on the interface thread. When a printer was chosen,
    /// hand its device context to a worker for the drawing.
    pub(in crate::frontend) fn audit_print_setup_arrived(
        &mut self,
        result: Result<Value, Value>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.audit_enabled() {
            return;
        }
        match result {
            Ok(value) if text(&value, "state") == "selected" => {
                let args = json!({
                    "dc": value["dc"],
                    "printer": value["printer"],
                    "checkedAt": self.audit_checked_at(),
                });
                self.request("audit_print_job", args, Some("auditPrint"), window, cx);
            }
            Ok(value) if text(&value, "state") == "failed" => {
                self.audit.report.notice = Some(Notice::Problems(vec![tr!(
                    "auditPage.report.printFailed",
                    error = text(&value, "error")
                )]));
            }
            // Cancelled at the printer chooser: nothing is printed or said.
            Ok(_) => {}
            Err(error) => {
                self.audit.report.notice = Some(Notice::Problems(vec![tr!(
                    "auditPage.report.printFailed",
                    error = error.as_str().unwrap_or_default()
                )]));
            }
        }
        window.refresh();
        cx.notify();
    }

    fn audit_report_finished(
        &mut self,
        args: &Value,
        result: Result<Value, Value>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let outcome = match result {
            Ok(value) => value,
            Err(error) => {
                self.audit.report.notice = Some(Notice::Problems(vec![tr!(
                    "auditPage.report.failed",
                    error = error.as_str().unwrap_or_default()
                )]));
                return;
            }
        };
        match text(&outcome, "state") {
            "saved" => {
                self.audit.report.notice = Some(Notice::Saved {
                    path: text(&outcome, "path").to_owned(),
                    sensitive: boolean(&outcome, "sensitive"),
                    missing_glyphs: outcome["missingGlyphs"].as_u64().unwrap_or(0) as usize,
                });
            }
            "exists" => {
                // The file appeared between picking and saving and was not
                // agreed to be replaced: ask, and send `overwrite` on yes.
                if boolean(args, "overwrite") {
                    self.audit.report.notice = Some(Notice::Problems(vec![tr!(
                        "auditPage.report.failed",
                        error = text(&outcome, "path")
                    )]));
                    return;
                }
                let path = text(&outcome, "path").to_owned();
                let name = file_name(&path);
                let mut retry = args.clone();
                retry["overwrite"] = json!(true);
                self.ask(
                    label("auditPage.report.overwriteTitle"),
                    tr!("auditPage.report.overwriteBody", name = name),
                    label("auditPage.report.overwrite"),
                    false,
                    move |this, window, cx| {
                        this.request(
                            "audit_report",
                            retry.clone(),
                            Some("auditReport"),
                            window,
                            cx,
                        );
                    },
                    window,
                    cx,
                );
            }
            "refused" => {
                self.audit.report.notice =
                    Some(Notice::Problems(vec![text(&outcome, "reason").to_owned()]));
            }
            _ => {
                self.audit.report.notice = Some(Notice::Problems(vec![tr!(
                    "auditPage.report.failed",
                    error = text(&outcome, "error")
                )]));
            }
        }
    }

    fn audit_print_finished(&mut self, result: Result<Value, Value>) {
        let outcome = match result {
            Ok(value) => value,
            Err(error) => {
                self.audit.report.notice = Some(Notice::Problems(vec![tr!(
                    "auditPage.report.printFailed",
                    error = error.as_str().unwrap_or_default()
                )]));
                return;
            }
        };
        match text(&outcome, "state") {
            "printed" => {
                self.audit.report.notice = Some(Notice::Printed {
                    pages: outcome["pages"].as_u64().unwrap_or(0) as usize,
                    output: outcome["output"].as_str().map(str::to_owned),
                });
            }
            "cancelled" => self.audit.report.notice = Some(Notice::PrintCancelled),
            "timedOut" => self.audit.report.notice = Some(Notice::PrintTimedOut),
            _ => {
                self.audit.report.notice = Some(Notice::Problems(vec![tr!(
                    "auditPage.report.printFailed",
                    error = text(&outcome, "error")
                )]));
            }
        }
    }

    /// "Save report…" in the title row.
    pub(in crate::frontend) fn audit_report_button(
        &self,
        window: &Window,
        cx: &Context<Self>,
    ) -> Option<(Button, Pixels)> {
        if self.page != "audit" || self.audit_report().is_none() || narrow(window) {
            return None;
        }
        let busy = !self.audit_report_ready();
        let text = label("auditPage.report.buttonSave");
        let width = theme::text_width(&text, cx.theme().font_size, window, cx).ceil()
            + px(16. + 6. + 2. * 12. + 2. + 8.);
        let button = self
            .tool_button(
                "audit-report",
                text,
                Some("DocumentIcon"),
                Action::Audit(AuditAction::Report),
                false,
                cx,
            )
            .disabled(busy)
            .when(busy, |b| b.opacity(0.6));
        Some((button, width))
    }

    /// "Print" in the title row.
    pub(in crate::frontend) fn audit_print_button(
        &self,
        window: &Window,
        cx: &Context<Self>,
    ) -> Option<(Button, Pixels)> {
        if self.page != "audit" || self.audit_report().is_none() || narrow(window) {
            return None;
        }
        let busy = !self.audit_report_ready();
        let text = label("auditPage.report.buttonPrint");
        let width = theme::text_width(&text, cx.theme().font_size, window, cx).ceil()
            + px(2. * 12. + 2. + 8.);
        let button = self
            .tool_button(
                "audit-print",
                text,
                None,
                Action::Audit(AuditAction::Print),
                false,
                cx,
            )
            .disabled(busy)
            .when(busy, |b| b.opacity(0.6));
        Some((button, width))
    }

    /// The same buttons where the title row has no room for them.
    pub(in crate::frontend) fn audit_report_footer(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<(Button, Button)> {
        narrow(window).then(|| {
            let save = self
                .btn_small(
                    "audit-report-footer",
                    label("auditPage.report.buttonSave"),
                    Some("DocumentIcon"),
                    Tone::Plain,
                )
                .inert_dimmed(!self.audit_report_ready())
                .on_click(cx.listener(|this, _, window, cx| {
                    this.act(Action::Audit(AuditAction::Report), window, cx)
                }));
            let print = self
                .btn_small(
                    "audit-print-footer",
                    label("auditPage.report.buttonPrint"),
                    None,
                    Tone::Plain,
                )
                .inert_dimmed(!self.audit_report_ready())
                .on_click(cx.listener(|this, _, window, cx| {
                    this.act(Action::Audit(AuditAction::Print), window, cx)
                }));
            (save, print)
        })
    }

    /// The running save or print, or how the last one ended.
    pub(in crate::frontend) fn audit_report_banner(
        &self,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let p = self.palette;
        let saving = self.audit_report_saving();
        let printing = self.audit_printing();
        let notice = self.audit.report.notice.as_ref();
        let mut lines = div().flex_1().min_w_0().flex().flex_col();
        let color = match notice {
            _ if saving => {
                lines = lines.child(label("auditPage.report.saving"));
                p.accent
            }
            _ if printing => {
                lines = lines.child(label("auditPage.report.printing"));
                p.accent
            }
            Some(Notice::Saved {
                path,
                sensitive,
                missing_glyphs,
            }) => {
                lines = lines.child(tr!("auditPage.report.saved", path = path));
                if *sensitive {
                    lines = lines.child(
                        div()
                            .text_color(p.caution)
                            .child(label("audit.report.sensitiveShown")),
                    );
                }
                if *missing_glyphs > 0 {
                    lines = lines.child(
                        div()
                            .text_color(p.caution)
                            .child(tr!("cli.audit.glyphsMissing", count = *missing_glyphs)),
                    );
                }
                p.good
            }
            Some(Notice::Printed { pages, output }) => {
                lines = lines.child(tr!("auditPage.report.printed", count = *pages));
                if let Some(path) = output {
                    lines = lines.child(tr!("auditPage.report.output", path = path));
                }
                p.good
            }
            Some(Notice::PrintCancelled) => {
                lines = lines.child(label("auditPage.report.printCancelled"));
                p.muted
            }
            Some(Notice::PrintTimedOut) => {
                lines = lines.child(label("auditPage.report.printTimeout"));
                p.caution
            }
            Some(Notice::Problems(problems)) => {
                for problem in problems {
                    lines = lines.child(div().child(problem.clone()));
                }
                p.caution
            }
            None => return None,
        };
        let busy = saving || printing;
        let successful = matches!(notice, Some(Notice::Saved { .. } | Notice::Printed { .. }));
        let icon_name = if successful {
            "ResultGoodIcon"
        } else if matches!(notice, Some(Notice::PrintCancelled)) {
            "InfoIcon"
        } else {
            "WarningIcon"
        };
        Some(
            div()
                .flex_shrink_0()
                .mx(px(12.))
                .px(px(12.))
                .py(px(7.))
                .flex()
                .items_center()
                .gap(px(8.))
                .border_1()
                .border_color(color.opacity(0.5))
                .rounded(px(6.))
                .bg(color.opacity(0.08))
                .when(busy, |d| d.child(self.spinner(12., p.accent)))
                .when(!busy, |d| d.child(icon(icon_name, color).size(px(16.))))
                .child(lines)
                .when(!busy, |d| {
                    d.child(
                        self.btn_small(
                            "audit-report-dismiss",
                            label("common.close"),
                            Some("DismissIcon"),
                            Tone::Plain,
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.audit.report.notice = None;
                            cx.notify();
                        })),
                    )
                })
                .into_any_element(),
        )
    }

    pub(in crate::frontend) fn audit_report_dialog(
        &self,
        dialog: Dialog,
        modal: &Modal,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Dialog {
        let p = self.palette;
        let id = modal.id;
        let report = &self.audit.report;
        let heading = |key: &str| {
            div()
                .pt(px(4.))
                .font_weight(theme::LABEL_WEIGHT)
                .child(label(key))
        };
        let note = |color: Hsla, key: &str| {
            div()
                .text_size(theme::font(12.))
                .text_color(color)
                .child(label(key))
        };
        let mut body = div()
            .pt(px(22.))
            .px(px(24.))
            .pb(px(20.))
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(self.dialog_title(modal.title.clone(), cx))
            .child(heading("auditPage.report.format"));
        let mut formats = div().flex().flex_wrap().gap_x(px(12.)).px(px(4.));
        for format in FORMATS {
            let extension = format.extension();
            let name = label(&format!("auditPage.report.formats.{extension}"));
            let chosen = report.format() == format;
            formats = formats.child(
                self.audit_radio(
                    SharedString::from(format!("audit-report-format-{extension}")),
                    chosen,
                    name,
                )
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.audit.report.choose_format(format);
                    window.refresh();
                    cx.notify();
                })),
            );
        }
        body = body
            .child(formats)
            .child(heading("auditPage.evidence.assetId"));
        if let Some(input) = self.forms.get("value") {
            body = body.child(self.text_field(
                input,
                widgets::input(input),
                Field::Boxed,
                label("auditPage.evidence.assetIdHint").into(),
                true,
                window,
                cx,
            ));
        }
        let path_text = report.path().map_or_else(
            || note(p.muted, "auditPage.report.pathHint"),
            |path| div().flex_1().min_w_0().truncate().child(file_name(path)),
        );
        body = body.child(heading("auditPage.report.path")).child(
            div()
                .flex()
                .items_center()
                .gap(px(10.))
                .px(px(4.))
                .child(path_text)
                .child(
                    self.btn_small(
                        format!("modal-{id}-report-pick"),
                        label("auditPage.report.pickPath"),
                        Some("OpenFolderIcon"),
                        Tone::Plain,
                    )
                    .on_click(
                        cx.listener(|this, _, window, cx| this.audit_report_pick_path(window, cx)),
                    ),
                ),
        );
        let sensitive = report.sensitive();
        body = body.child(self.audit_check(
            "audit-report-sensitive",
            sensitive,
            label("auditPage.evidence.sensitive"),
            cx,
            |this| this.audit.report.toggle_sensitive(),
        ));
        if sensitive {
            body = body.child(note(p.caution, "audit.report.sensitiveShown"));
        } else {
            body = body.child(note(p.muted, "audit.report.sensitiveHidden"));
        }
        dialog.child(self.dialog_body(id).child(body)).footer(
            self.measure(id, 1).child(
                self.dialog_footer()
                    .child(
                        self.btn(
                            format!("modal-{id}-cancel"),
                            label("common.cancel"),
                            None,
                            Tone::Plain,
                        )
                        .min_w(px(96.))
                        .track_focus(&self.primary_focus(id, cx))
                        .on_click(
                            cx.listener(|this, _, window, cx| this.close_overlay(window, cx)),
                        ),
                    )
                    .child(
                        self.btn(
                            format!("modal-{id}-save"),
                            label("auditPage.report.save"),
                            Some("DocumentIcon"),
                            Tone::Accent,
                        )
                        .min_w(px(96.))
                        .inert_dimmed(!self.audit.report.can_save() || !self.audit_can_save())
                        .on_click(
                            cx.listener(|this, _, window, cx| this.audit_report_save(window, cx)),
                        ),
                    ),
            ),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::{FORMATS, ReportSave};
    use goodgood_app::report::Format;
    use serde_json::json;

    #[test]
    fn pdf_is_the_default_and_each_format_names_its_extension() {
        let save = ReportSave::default();
        assert_eq!(save.format(), Format::Pdf);
        assert_eq!(save.save_request(10, false)["format"], "pdf");
        assert_eq!(
            FORMATS.map(Format::extension),
            ["html", "json", "csv", "pdf", "hwpx", "xlsx"]
        );
    }

    #[test]
    fn changing_the_format_forgets_the_file_of_the_old_one() {
        let mut save = ReportSave::default();
        save.set_path(Some("a.pdf".into()), true);
        save.choose_format(Format::Pdf);
        assert_eq!(save.path(), Some("a.pdf"));
        save.choose_format(Format::Xlsx);
        assert_eq!(save.path(), None);
        assert!(!save.exists());
        assert!(!save.can_save());
    }

    #[test]
    fn the_pick_request_and_the_save_request_carry_the_choices() {
        let mut save = ReportSave::default();
        save.choose_format(Format::Xlsx);
        save.toggle_sensitive();
        save.set_asset_id("  SRV-1 ".into());
        save.set_path(Some("report.xlsx".into()), true);
        assert_eq!(
            save.pick_request(42),
            json!({"checkedAt": 42, "format": "xlsx"})
        );
        assert_eq!(
            save.save_request(42, false),
            json!({
                "path": "report.xlsx",
                "format": "xlsx",
                "sensitive": true,
                "assetId": "SRV-1",
                "checkedAt": 42,
                "overwrite": false,
            })
        );
        // Overwrite is only sent after the confirmation.
        assert_eq!(save.save_request(42, true)["overwrite"], true);
        save.set_asset_id("   ".into());
        assert_eq!(save.save_request(42, false)["assetId"], json!(null));
    }

    #[test]
    fn overwriting_is_asked_only_when_the_picked_file_exists() {
        let mut save = ReportSave::default();
        save.set_path(Some("new.pdf".into()), false);
        assert!(save.can_save());
        assert!(!save.exists());
        save.set_path(Some("old.pdf".into()), true);
        assert!(save.exists());
        save.choose_format(Format::Pdf);
        assert!(save.exists(), "same format keeps the path");
    }
}
