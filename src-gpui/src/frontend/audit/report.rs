//! The save buttons for the audit page: opening the unified report save
//! dialog (`audit_evidence`) that writes the report folder with every format
//! and the evidence.
use super::super::*;
use super::AuditAction;
use super::evidence::narrow;
use gpui_kit::component::ActiveTheme;
use widgets::{ButtonExt, Tone};

impl Desktop {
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

    /// The save button where the title row has no room for it.
    pub(in crate::frontend) fn audit_save_footer(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<Button> {
        if !narrow(window) || self.audit_report().is_none() {
            return None;
        }
        let busy = !self.audit_can_prepare();
        Some(
            self.btn_small(
                "audit-save",
                label("auditPage.report.buttonSave"),
                Some("SaveFolderIcon"),
                Tone::Plain,
            )
            .inert_dimmed(busy)
            .on_click(cx.listener(|this, _, window, cx| {
                this.act(Action::Audit(AuditAction::Report), window, cx)
            })),
        )
    }
}
