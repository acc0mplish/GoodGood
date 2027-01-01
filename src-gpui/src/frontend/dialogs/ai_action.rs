//! The confirmation dialog for a process action proposed by an AI client.
//!
//! It shows the action and its value, the process identity GoodGood read from
//! its snapshot (name, path, publisher, PID), the requesting client and the
//! AI-written reason marked as such. Accept or Reject sends the decision to
//! the host; closing the dialog any other way rejects too. The proposal is
//! valid only for its host-provided deadline: the dialog shows the remaining
//! time, closes by itself at expiry and reports that the action was rejected.
use super::*;
use goodgood_app::automation::actions::{CurrentAffinity, ProposalPrompt};
use goodgood_app::automation::format::now_ms;
use goodgood_app::automation::protocol::{ActionPriority, ProcessAction};

/// How long before expiry a hidden window is told about the proposal again.
const RENOTIFY_BEFORE_MS: i64 = 30_000;

fn priority_key(priority: ActionPriority) -> &'static str {
    match priority {
        ActionPriority::Idle => "idle",
        ActionPriority::BelowNormal => "belowNormal",
        ActionPriority::Normal => "normal",
        ActionPriority::AboveNormal => "aboveNormal",
        ActionPriority::High => "high",
    }
}

/// The priority class key for a Windows base priority, as the process table
/// labels it; None when the process's base priority lies between classes.
fn priority_class(base: i32) -> Option<&'static str> {
    Some(match base {
        4 => "idle",
        6 => "belowNormal",
        8 => "normal",
        10 => "aboveNormal",
        13 => "high",
        24 => "realtime",
        _ => return None,
    })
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

fn on_off(enabled: bool) -> String {
    label(if enabled {
        "aiAccess.action.on"
    } else {
        "aiAccess.action.off"
    })
}

fn affinity_text(group: u16, mask: u64) -> String {
    tr!(
        "aiAccess.action.affinityValue",
        group = group,
        processors = cpus_text(mask)
    )
}

fn action_text(
    action: &ProcessAction,
    current_efficiency: Option<bool>,
    current_priority: Option<i32>,
    current_affinity: Option<CurrentAffinity>,
) -> String {
    match action {
        ProcessAction::EfficiencyMode { enabled } => tr!(
            "aiAccess.action.efficiency",
            current = current_efficiency
                .map(on_off)
                .unwrap_or_else(|| label("aiAccess.action.currentUnknown")),
            target = on_off(*enabled)
        ),
        ProcessAction::Priority { priority } => tr!(
            "aiAccess.action.priority",
            current = current_priority
                .and_then(priority_class)
                .map(|class| label(&format!("processes.priority.{class}")))
                .unwrap_or_else(|| label("aiAccess.action.currentUnknown")),
            priority = label(&format!("processes.priority.{}", priority_key(*priority)))
        ),
        ProcessAction::Affinity { group, mask } => tr!(
            "aiAccess.action.affinity",
            current = current_affinity
                .map(|affinity| affinity_text(affinity.group, affinity.mask))
                .unwrap_or_else(|| label("aiAccess.action.currentUnknown")),
            group = *group,
            processors = cpus_text(*mask)
        ),
        ProcessAction::Terminate => label("aiAccess.action.terminate"),
    }
}

/// The proposal prompt in the modal args; the dialog's own `decided` flag
/// stays beside the prompt and is not part of it.
pub(super) fn proposal_prompt(args: &Value) -> Option<ProposalPrompt> {
    let mut args = args.clone();
    if let Some(map) = args.as_object_mut() {
        map.remove("decided");
    }
    serde_json::from_value(args).ok()
}

/// Whether Enter with the dialog itself focused accepts the proposal. Ending
/// a process waits for the Accept button to be focused or clicked.
pub(super) fn accepts_by_default(args: &Value) -> bool {
    proposal_prompt(args).is_none_or(|prompt| !matches!(prompt.action, ProcessAction::Terminate))
}

/// The whole seconds left before `expires_at` at `now`, never negative.
pub(super) fn remaining_seconds(expires_at: i64, now: i64) -> u64 {
    let remaining = expires_at.saturating_sub(now).max(0) as u64;
    remaining.div_ceil(1000)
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

    /// Whether the main window is visible and not minimized.
    pub(in crate::frontend) fn main_window_visible(&self) -> bool {
        self.host.get_window("main").is_some_and(|window| {
            window.is_visible().unwrap_or(false) && !window.is_minimized().unwrap_or(false)
        })
    }

    fn ai_action_notice(&self, prompt: &ProposalPrompt) {
        let title = label("aiAccess.action.title");
        let body = tr!(
            "aiAccess.action.notifyBody",
            name = plain_text(&prompt.name),
            action = action_text(
                &prompt.action,
                prompt.current_efficiency,
                prompt.current_priority,
                prompt.current_affinity
            )
        );
        let settings = self.alerts_settings();
        let conditions = self.notification_conditions(&settings);
        let plan = goodgood_core::alerts::notification_plan(
            goodgood_core::alerts::NotificationKind::AiProposal,
            &settings,
            conditions,
        );
        if plan.sound {
            crate::shell::play_notification_sound();
        }
        if plan.show {
            crate::shell::notify_ai_proposal(&title, &body, settings.display_duration.millis());
        }
    }

    /// A proposal event arrived: open its confirmation dialog, and when the
    /// window is hidden or minimized tell the notification area without
    /// taking the foreground.
    pub(in crate::frontend) fn ai_action_proposal(
        &mut self,
        args: Value,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let hidden = !self.main_window_visible();
        let prompt = proposal_prompt(&args);
        let near_expiry = prompt
            .as_ref()
            .is_some_and(|prompt| prompt.expires_at.saturating_sub(now_ms()) <= RENOTIFY_BEFORE_MS);
        self.ui.ai_action_renotified = None;
        self.ui.ai_action_shown_seconds = None;
        self.open_dialog("aiAction", args, window, cx);
        if hidden && let Some(prompt) = prompt {
            self.ai_action_notice(&prompt);
            if near_expiry {
                self.ui.ai_action_renotified = self
                    .modal
                    .as_ref()
                    .filter(|modal| modal.kind == "aiAction")
                    .map(|modal| modal.id);
            }
        }
    }

    /// Advances the dialog's countdown, closes it when the proposal expires
    /// and repeats the notification while the window stays hidden near expiry.
    pub(in crate::frontend) fn tick_ai_action(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(modal) = self
            .modal
            .as_ref()
            .filter(|modal| modal.kind == "aiAction")
            .cloned()
        else {
            self.ui.ai_action_shown_seconds = None;
            return false;
        };
        if boolean(&modal.args, "decided") {
            return false;
        }
        let Some(prompt) = proposal_prompt(&modal.args) else {
            return false;
        };
        let now = now_ms();
        if now >= prompt.expires_at {
            self.ui.ai_action_shown_seconds = None;
            self.ai_action_answer(modal.id, false, window, cx);
            return true;
        }
        let seconds = remaining_seconds(prompt.expires_at, now);
        let mut changed = false;
        if self.ui.ai_action_shown_seconds != Some(seconds) {
            self.ui.ai_action_shown_seconds = Some(seconds);
            changed = true;
        }
        if !self.main_window_visible()
            && prompt.expires_at.saturating_sub(now) <= RENOTIFY_BEFORE_MS
            && self.ui.ai_action_renotified != Some(modal.id)
        {
            self.ui.ai_action_renotified = Some(modal.id);
            self.ai_action_notice(&prompt);
            changed = true;
        } else if self.main_window_visible() && self.ui.ai_action_renotified == Some(modal.id) {
            self.ui.ai_action_renotified = None;
        }
        changed
    }

    pub(super) fn ai_action_dialog(
        &self,
        dialog: Dialog,
        modal: &Modal,
        cx: &mut Context<Self>,
    ) -> Dialog {
        let p = self.palette;
        let id = modal.id;
        let Some(prompt) = proposal_prompt(&modal.args) else {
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
        let action = action_text(
            &prompt.action,
            prompt.current_efficiency,
            prompt.current_priority,
            prompt.current_affinity,
        );
        let remaining = remaining_seconds(prompt.expires_at, now_ms());
        let accept_label = if danger {
            label("aiAccess.action.acceptIrreversible")
        } else {
            label("aiAccess.action.accept")
        };
        let accept = self
            .btn(
                format!("modal-{id}-accept"),
                accept_label,
                None,
                if danger { Tone::Danger } else { Tone::Accent },
            )
            .min_w(px(96.));
        let accept = if danger {
            accept.track_focus(&self.focus_for(&format!("modal-{id}-accept"), cx))
        } else {
            accept.track_focus(&self.primary_focus(id, cx))
        };
        let accept = accept.on_click(cx.listener(move |this, _, window, cx| {
            this.ai_action_answer(id, true, window, cx);
        }));
        let reject = self
            .btn(
                format!("modal-{id}-reject"),
                label("aiAccess.action.reject"),
                None,
                Tone::Plain,
            )
            .min_w(px(96.));
        let reject = if danger {
            reject.track_focus(&self.primary_focus(id, cx))
        } else {
            reject
        };
        let reject = reject.on_click(cx.listener(move |this, _, window, cx| {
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
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap(px(8.))
                                .child(
                                    div()
                                        .text_size(theme::font(12.))
                                        .text_color(p.muted)
                                        .child(label("aiAccess.action.expires")),
                                )
                                .child(
                                    div()
                                        .text_size(theme::font(12.))
                                        .text_color(if remaining <= 10 {
                                            p.danger
                                        } else {
                                            p.muted
                                        })
                                        .child(tr!(
                                            "aiAccess.action.timeLeft",
                                            seconds = remaining
                                        )),
                                ),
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
        if modal.kind != "aiAction" {
            return;
        }
        crate::shell::clear_ai_proposal();
        if boolean(&modal.args, "decided") {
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
        crate::shell::clear_ai_proposal();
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
    use super::{
        accepts_by_default, action_text, cpus_text, plain_text, priority_class, proposal_prompt,
        remaining_seconds,
    };
    use goodgood_app::automation::protocol::{ActionPriority, ProcessAction};
    use serde_json::json;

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
            assert!(!action_text(&action, None, None, None).is_empty());
        }
    }

    #[test]
    fn base_priorities_name_their_priority_classes() {
        assert_eq!(priority_class(4), Some("idle"));
        assert_eq!(priority_class(8), Some("normal"));
        assert_eq!(priority_class(13), Some("high"));
        assert_eq!(priority_class(24), Some("realtime"));
        assert_eq!(priority_class(0), None);
        assert_eq!(priority_class(9), None);
    }

    #[test]
    fn remaining_time_rounds_up_to_whole_seconds_and_stops_at_expiry() {
        assert_eq!(remaining_seconds(10_000, 0), 10);
        assert_eq!(remaining_seconds(10_000, 1), 10);
        assert_eq!(remaining_seconds(10_000, 1000), 9);
        assert_eq!(remaining_seconds(10_000, 9_001), 1);
        assert_eq!(remaining_seconds(10_000, 10_000), 0);
        assert_eq!(remaining_seconds(10_000, 20_000), 0);
    }

    #[test]
    fn the_dialog_keeps_its_prompt_after_being_answered() {
        let mut args = json!({
            "id": "p",
            "action": {"action": "terminate"},
            "pid": 100,
            "name": "app.exe",
            "path": "C:\\Apps\\app.exe",
            "publisher": null,
            "client": null,
            "reason": "test",
            "expiresInMs": 90_000,
            "expiresAt": 1_000,
            "currentEfficiency": null,
            "currentPriority": null,
            "currentAffinity": null,
        });
        args["decided"] = json!(true);
        let prompt = proposal_prompt(&args).expect("prompt");
        assert_eq!(prompt.id, "p");
        assert_eq!(prompt.expires_at, 1_000);
    }

    #[test]
    fn ending_a_process_does_not_accept_on_enter() {
        let prompt = |action: serde_json::Value| {
            json!({
                "id": "p",
                "action": action,
                "pid": 100,
                "name": "app.exe",
                "path": "C:\\Apps\\app.exe",
                "publisher": null,
                "client": null,
                "reason": "test",
                "expiresInMs": 90_000,
                "expiresAt": 1_000,
                "currentEfficiency": null,
                "currentPriority": null,
                "currentAffinity": null,
            })
        };
        assert!(!accepts_by_default(&prompt(json!({"action": "terminate"}))));
        assert!(accepts_by_default(&prompt(
            json!({"action": "efficiencyMode", "enabled": true})
        )));
        assert!(accepts_by_default(&prompt(
            json!({"action": "priority", "priority": "high"})
        )));
        assert!(accepts_by_default(&prompt(
            json!({"action": "affinity", "group": 0, "mask": 3})
        )));
    }
}
