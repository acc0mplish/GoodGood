//! The confirmation dialog for a process action proposed by an AI client.
//!
//! It shows the action and its value, the process identity GoodGood read from
//! its snapshot (name, path, publisher, PID), the requesting client and the
//! AI-written reason marked as such. Accept or Reject sends the decision to
//! the host; closing the dialog any other way rejects too.
use super::*;
use goodgood_app::automation::actions::ProposalPrompt;
use goodgood_app::automation::protocol::{ActionPriority, ProcessAction};

fn priority_key(priority: ActionPriority) -> &'static str {
    match priority {
        ActionPriority::Idle => "idle",
        ActionPriority::BelowNormal => "belowNormal",
        ActionPriority::Normal => "normal",
        ActionPriority::AboveNormal => "aboveNormal",
        ActionPriority::High => "high",
    }
}

/// The processors a mask names, as runs: `0–3, 6`.
fn cpus_text(mask: u64) -> String {
    let mut runs: Vec<(u8, u8)> = Vec::new();
    for bit in 0..64u8 {
        if mask & (1u64 << bit) == 0 {
            continue;
        }
        match runs.last_mut() {
            Some((_, last)) if *last + 1 == bit => *last = bit,
            _ => runs.push((bit, bit)),
        }
    }
    runs.into_iter()
        .map(|(first, last)| match last - first {
            0 => first.to_string(),
            1 => format!("{first}, {last}"),
            _ => format!("{first}–{last}"),
        })
        .collect::<Vec<_>>()
        .join(", ")
}

fn action_text(action: &ProcessAction) -> String {
    match action {
        ProcessAction::EfficiencyMode { enabled } => label(if *enabled {
            "aiAccess.action.efficiencyOn"
        } else {
            "aiAccess.action.efficiencyOff"
        }),
        ProcessAction::Priority { priority } => tr!(
            "aiAccess.action.priority",
            priority = label(&format!("processes.priority.{}", priority_key(*priority)))
        ),
        ProcessAction::Affinity { group, mask } => tr!(
            "aiAccess.action.affinity",
            group = *group,
            processors = cpus_text(*mask)
        ),
        ProcessAction::Terminate => label("aiAccess.action.terminate"),
    }
}

/// A plain text line for display: control and bidi formatting characters are
/// dropped so AI-written text cannot reorder the dialog around it.
fn plain_text(value: &str) -> String {
    value
        .chars()
        .filter(|c| {
            !c.is_control()
                && !matches!(
                    c,
                    '\u{061c}'
                        | '\u{200e}'
                        | '\u{200f}'
                        | '\u{202a}'..='\u{202e}'
                        | '\u{2066}'..='\u{2069}'
                )
        })
        .collect()
}

impl Desktop {
    fn ai_action_field(&self, title: String, value: String) -> AnyElement {
        let p = self.palette;
        div()
            .flex()
            .flex_col()
            .gap(px(2.))
            .child(
                div()
                    .text_size(theme::font(11.))
                    .text_color(p.muted)
                    .child(title),
            )
            .child(
                div()
                    .min_w_0()
                    .text_size(theme::font(13.))
                    .text_color(p.ink)
                    .whitespace_normal()
                    .child(value),
            )
            .into_any_element()
    }

    pub(super) fn ai_action_dialog(
        &self,
        dialog: Dialog,
        modal: &Modal,
        cx: &mut Context<Self>,
    ) -> Dialog {
        let p = self.palette;
        let id = modal.id;
        let Ok(prompt) = serde_json::from_value::<ProposalPrompt>(modal.args.clone()) else {
            return self.confirm_view(dialog, modal, cx);
        };
        let danger = matches!(prompt.action, ProcessAction::Terminate);
        let publisher = prompt
            .publisher
            .as_deref()
            .map(plain_text)
            .filter(|value| !value.is_empty())
            .unwrap_or_else(|| label("aiAccess.action.unknown"));
        let client = prompt
            .client
            .as_deref()
            .map(plain_text)
            .filter(|value| !value.is_empty())
            .unwrap_or_else(|| label("aiAccess.action.unknown"));
        let reason = plain_text(&prompt.reason);
        let action = action_text(&prompt.action);
        let accept = self
            .btn(
                format!("modal-{id}-accept"),
                label("aiAccess.action.accept"),
                None,
                if danger { Tone::Danger } else { Tone::Accent },
            )
            .min_w(px(96.))
            .track_focus(&self.primary_focus(id, cx))
            .on_click(cx.listener(move |this, _, window, cx| {
                this.ai_action_answer(id, true, window, cx);
            }));
        let reject = self
            .btn(
                format!("modal-{id}-reject"),
                label("aiAccess.action.reject"),
                None,
                Tone::Plain,
            )
            .min_w(px(96.))
            .on_click(cx.listener(move |this, _, window, cx| {
                this.ai_action_answer(id, false, window, cx);
            }));
        let reason_box = div()
            .flex()
            .flex_col()
            .gap(px(4.))
            .p(px(10.))
            .border_1()
            .border_color(p.stroke)
            .rounded(px(6.))
            .bg(p.layer_strong)
            .child(
                div()
                    .text_size(theme::font(11.))
                    .text_color(p.muted)
                    .child(label("aiAccess.action.aiWritten")),
            )
            .child(
                div()
                    .text_size(theme::font(13.))
                    .text_color(p.ink)
                    .whitespace_normal()
                    .child(reason),
            );
        let details = div()
            .flex()
            .flex_col()
            .gap(px(10.))
            .p(px(12.))
            .border_1()
            .border_color(p.stroke)
            .rounded(px(6.))
            .bg(p.layer)
            .child(self.ai_action_field(label("aiAccess.action.name"), plain_text(&prompt.name)))
            .child(self.ai_action_field(label("aiAccess.action.path"), plain_text(&prompt.path)))
            .child(self.ai_action_field(label("aiAccess.action.publisher"), publisher))
            .child(self.ai_action_field(label("aiAccess.action.pid"), prompt.pid.to_string()))
            .child(self.ai_action_field(label("aiAccess.action.client"), client));
        let close = self
            .btn(
                format!("modal-{id}-dismiss"),
                "",
                Some("DismissIcon"),
                Tone::Plain,
            )
            .mt(px(-8.))
            .mr(px(-8.))
            .accessibility_label(label("common.close"))
            .on_click(cx.listener(|this, _, window, cx| this.close_overlay(window, cx)));
        dialog
            .child(
                self.dialog_body(id).child(
                    div()
                        .pt(px(22.))
                        .px(px(24.))
                        .pb(px(20.))
                        .flex()
                        .flex_col()
                        .gap(px(10.))
                        .child(
                            div()
                                .flex()
                                .items_start()
                                .justify_between()
                                .gap(px(8.))
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .child(self.dialog_title(modal.title.clone(), cx)),
                                )
                                .child(close),
                        )
                        .child(
                            div()
                                .text_size(theme::font(13.))
                                .text_color(p.ink)
                                .font_weight(theme::LABEL_WEIGHT)
                                .whitespace_normal()
                                .child(action),
                        )
                        .child(reason_box)
                        .child(details)
                        .child(
                            div()
                                .text_size(theme::font(12.))
                                .text_color(if danger { p.danger } else { p.muted })
                                .child(label("aiAccess.action.warning")),
                        )
                        .child(
                            div()
                                .text_size(theme::font(12.))
                                .text_color(p.muted)
                                .child(label("aiAccess.action.expires")),
                        ),
                ),
            )
            .footer(
                self.measure(id, 1)
                    .child(self.dialog_footer().child(accept).child(reject)),
            )
    }

    /// A proposal dialog closed without Accept or Reject (the close button,
    /// Escape, a click outside, or another dialog replacing it) counts as a
    /// rejection. A dialog already answered sends nothing more.
    pub(super) fn ai_action_dismissed(
        &mut self,
        modal: &Modal,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if modal.kind != "aiAction" || boolean(&modal.args, "decided") {
            return;
        }
        let proposal = text(&modal.args, "id").to_owned();
        if !proposal.is_empty() {
            self.request(
                "ai_action_decide",
                json!({"id": proposal, "accepted": false}),
                None,
                window,
                cx,
            );
        }
    }

    /// Sends the user's decision once and closes the dialog. A second click
    /// while the dialog fades out sends nothing more.
    pub(super) fn ai_action_answer(
        &mut self,
        id: u64,
        accepted: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(modal) = self.modal.as_ref().filter(|modal| modal.id == id) else {
            return;
        };
        if boolean(&modal.args, "decided") {
            return;
        }
        let proposal = text(&modal.args, "id").to_owned();
        if let Some(modal) = self.modal.as_mut() {
            modal.args["decided"] = json!(true);
        }
        if !proposal.is_empty() {
            self.request(
                "ai_action_decide",
                json!({"id": proposal, "accepted": accepted}),
                None,
                window,
                cx,
            );
        }
        self.close_overlay(window, cx);
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::{action_text, cpus_text, plain_text};
    use goodgood_app::automation::protocol::{ActionPriority, ProcessAction};

    #[test]
    fn processor_masks_are_shown_as_runs() {
        assert_eq!(cpus_text(0b1), "0");
        assert_eq!(cpus_text(0b11), "0, 1");
        assert_eq!(cpus_text(0b1111), "0–3");
        assert_eq!(cpus_text(0b100_1101), "0, 2, 3, 6");
        assert_eq!(cpus_text(1u64 << 63), "63");
    }

    #[test]
    fn ai_text_has_controls_and_bidi_marks_removed() {
        assert_eq!(
            plain_text("Please\tclose\u{0007} \u{202e}this"),
            "Pleaseclose this"
        );
    }

    #[test]
    fn action_text_covers_every_action_without_asserting_wording() {
        for action in [
            ProcessAction::Priority {
                priority: ActionPriority::AboveNormal,
            },
            ProcessAction::Affinity {
                group: 0,
                mask: 0b11,
            },
            ProcessAction::Terminate,
            ProcessAction::EfficiencyMode { enabled: false },
        ] {
            assert!(!action_text(&action).is_empty());
        }
    }
}
