//! Printing the audit report from the page, and the save button that opens the
//! unified report save dialog (`audit_evidence`): the printer chooser and the
//! job run in the host (`audit_print`), and the last print result is shown in
//! the page's banner.
use super::super::*;
use super::AuditAction;
use super::evidence::narrow;
use gpui_kit::component::ActiveTheme;
use widgets::{ButtonExt, Tone};

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Notice {
    Printed {
        pages: usize,
        output: Option<String>,
    },
    PrintCancelled,
    PrintTimedOut,
    Problems(Vec<String>),
}

/// The print result kept while the page is on.
#[derive(Default)]
pub(super) struct ReportSave {
    pub notice: Option<Notice>,
}

impl Desktop {
    fn audit_printing(&self) -> bool {
        self.pending
            .values()
            .any(|pending| pending.command == "audit_print")
    }

    fn audit_report_busy(&self) -> bool {
        self.audit_running()
            || self.audit_changing()
            || self.audit_saving()
            || self.audit_printing()
    }

    /// Whether there is a finished report to print now.
    fn audit_report_ready(&self) -> bool {
        self.audit_report().is_some() && !self.audit_report_busy()
    }

    pub(super) fn audit_print(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.audit_enabled() || !self.audit_report_ready() {
            return;
        }
        self.audit_exception_flush(cx);
        self.audit.report.notice = None;
        // The printer chooser and the job run in one worker thread.
        let args = json!({
            "checkedAt": self.audit_checked_at(),
            "attachments": self.audit.evidence.attachments_payload(false),
            "exceptions": self.audit_exceptions_value(),
        });
        self.request("audit_print", args, None, window, cx);
        cx.notify();
    }

    /// The answers of the printer chooser and the print request.
    pub(in crate::frontend) fn audit_report_arrived(
        &mut self,
        command: &str,
        _args: &Value,
        result: Result<Value, Value>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.audit_enabled() {
            return;
        }
        if command == "audit_print" {
            self.audit_print_finished(result);
        }
        window.refresh();
        cx.notify();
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

    /// "Save report…" in the title row: opens the unified report dialog that
    /// saves the report folder with every format and the evidence.
    pub(in crate::frontend) fn audit_save_button(
        &self,
        window: &Window,
        cx: &Context<Self>,
    ) -> Option<(Button, Pixels)> {
        if self.page != "audit" || self.audit_report().is_none() || narrow(window) {
            return None;
        }
        let busy = !self.audit_can_prepare();
        let text = label("auditPage.report.buttonSave");
        let width = theme::text_width(&text, cx.theme().font_size, window, cx).ceil()
            + px(2. * 12. + 2. + 8.);
        let button = self
            .tool_button(
                "audit-save",
                text,
                None,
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

    /// The save and print buttons where the title row has no room for them.
    pub(in crate::frontend) fn audit_save_footer(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<(Button, Button)> {
        if !narrow(window) || self.audit_report().is_none() {
            return None;
        }
        let busy = !self.audit_can_prepare();
        let save = self
            .btn_small(
                "audit-save",
                label("auditPage.report.buttonSave"),
                Some("SaveFolderIcon"),
                Tone::Plain,
            )
            .inert_dimmed(busy)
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
        Some((save, print))
    }

    /// The running print, or how the last one ended.
    pub(in crate::frontend) fn audit_report_banner(
        &self,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let p = self.palette;
        let printing = self.audit_printing();
        let notice = self.audit.report.notice.as_ref();
        let mut lines = div().flex_1().min_w_0().flex().flex_col();
        let color = match notice {
            _ if printing => {
                lines = lines.child(label("auditPage.report.printing"));
                p.accent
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
        let busy = printing;
        let successful = matches!(notice, Some(Notice::Printed { .. }));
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
}
