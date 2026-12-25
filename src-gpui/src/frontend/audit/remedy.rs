//! Reviewing, applying and undoing remedies from the audit page. The plan is
//! read by `audit_plan`; settings are changed only by the elevated command line
//! that `audit_apply` and `audit_rollback` start.
use super::super::dialogs::Modal;
use super::super::*;
use super::AuditAction;
use goodgood_core::audit::{catalog, report};
use gpui_kit::component::{ActiveTheme, dialog::Dialog};
use std::{collections::BTreeSet, rc::Rc};
use widgets::{ButtonExt, Tone};

/// The review dialog's width, and its room to the window's edges.
pub(in crate::frontend) const REVIEW_WIDTH: f32 = 720.;
pub(in crate::frontend) const REVIEW_EDGE: f32 = 24.;
/// The room of each of the two value columns.
const VALUE: f32 = 150.;
/// Items whose values a program cannot decide: only a policy file gives them.
const NEEDS_POLICY: [&str; 4] = ["W-18", "PC-05", "W-41", "W-57"];

#[derive(Default)]
pub(in crate::frontend) struct Remedy {
    /// The open review dialog.
    review: Option<Review>,
    /// What the running change was asked to do.
    sent: Sent,
    /// How the last apply or rollback ended, shown over the page.
    pub(super) outcome: Option<Outcome>,
}

/// A plan as `audit_plan` answered it.
type Plan = Result<Rc<Value>, ()>;

/// The review dialog's plans and what is chosen of them.
#[derive(Default)]
struct Review {
    /// Every item that can be offered. None while it is being read.
    offered: Option<Plan>,
    /// The plan of the chosen items alone, which is what applying them does,
    /// with the choice it was read for.
    preview: Option<(Vec<String>, Plan)>,
    chosen: BTreeSet<String>,
    /// The check box for changes that cannot be undone.
    confirmed: bool,
}

/// The items of a change and those of them that take effect later.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct Sent {
    items: Vec<String>,
    restart: Vec<String>,
    sign_in: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Outcome {
    rollback: bool,
    end: End,
    sent: Sent,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum End {
    Done,
    /// The command line's exit code (`ErrorKind` in `cli.rs`).
    Failed(u64),
    /// The administrator prompt was turned down.
    Cancelled,
    NotStarted(u64),
    /// Started, but how it ended could not be learned.
    Unknown(u64),
}

const NEEDS_ADMINISTRATOR: u64 = 3;
/// Some of it was not done.
const INCOMPLETE: u64 = 4;
/// A change failed and could not be put back.
const INCONSISTENT: u64 = 5;
/// The plan is no longer the one shown; nothing was written.
const PLAN_CHANGED: u64 = 6;
const NOTHING_TO_UNDO: u64 = 7;
/// The folder of the saved values is refused or does not open.
const STORE_UNUSABLE: u64 = 8;

impl End {
    /// Whether settings may have been written.
    fn may_have_changed(self) -> bool {
        match self {
            Self::Done | Self::Unknown(_) => true,
            // 2 is a command line that was not understood.
            Self::Failed(code) => !matches!(
                code,
                2 | NEEDS_ADMINISTRATOR | PLAN_CHANGED | NOTHING_TO_UNDO | STORE_UNUSABLE
            ),
            Self::Cancelled | Self::NotStarted(_) => false,
        }
    }
}

fn failure_key(code: u64, rollback: bool) -> &'static str {
    match (code, rollback) {
        (INCONSISTENT, _) => "auditPage.change.inconsistent",
        (INCOMPLETE, false) => "auditPage.change.applyIncomplete",
        (INCOMPLETE, true) => "auditPage.change.rollbackIncomplete",
        (PLAN_CHANGED, _) => "auditPage.change.planChanged",
        (NOTHING_TO_UNDO, _) => "auditPage.change.nothingToUndo",
        (STORE_UNUSABLE, _) => "auditPage.change.storage",
        _ => "auditPage.change.failed",
    }
}

fn ending(result: &Result<Value, Value>) -> End {
    let Ok(run) = result else {
        // ERROR_INVALID_PARAMETER: the request itself was refused.
        return End::NotStarted(87);
    };
    let code = run["code"].as_u64().unwrap_or_default();
    match text(run, "state") {
        "done" => End::Done,
        "failed" => End::Failed(code),
        "cancelled" => End::Cancelled,
        "unknown" => End::Unknown(code),
        _ => End::NotStarted(code),
    }
}

/// Whether the step of the item can be chosen.
fn selectable(step: &Value) -> bool {
    !NEEDS_POLICY.contains(&text(step, "item"))
}

fn irreversible(step: &Value) -> bool {
    values(&step["changes"])
        .iter()
        .any(|change| change["reversible"] == false)
}

impl Review {
    fn offered_steps(&self) -> &[Value] {
        match &self.offered {
            Some(Ok(plan)) => values(&plan["steps"]),
            _ => &[],
        }
    }

    /// The preview, only while it is the one of the present choice.
    fn current(&self) -> Option<&Plan> {
        self.preview
            .as_ref()
            .filter(|(items, _)| items.iter().eq(self.chosen.iter()))
            .map(|(_, plan)| plan)
    }

    /// What is to be read next: `Some(None)` everything that can be offered,
    /// `Some(Some(items))` the plan of the choice.
    fn wanted(&self) -> Option<Option<Vec<String>>> {
        match &self.offered {
            None => Some(None),
            Some(Ok(_)) if !self.chosen.is_empty() && self.current().is_none() => {
                Some(Some(self.chosen.iter().cloned().collect()))
            }
            Some(_) => None,
        }
    }

    /// Takes the answer for `items`. Everything offered starts with the
    /// automatic items chosen, never what cannot be undone. The plan of an
    /// earlier choice is dropped.
    fn arrived(&mut self, items: Option<Vec<String>>, plan: Result<Value, Value>) {
        let plan = plan.map(Rc::new).map_err(|_| ());
        let Some(items) = items else {
            self.offered = Some(plan);
            self.preview = None;
            self.confirmed = false;
            self.chosen = self
                .offered_steps()
                .iter()
                .filter(|step| selectable(step) && !irreversible(step))
                .filter(|step| {
                    catalog::find(text(step, "item"))
                        .is_some_and(|item| item.grade == goodgood_core::audit::Grade::Auto)
                })
                .map(|step| text(step, "item").to_owned())
                .collect();
            return;
        };
        if items.iter().eq(self.chosen.iter()) {
            self.preview = Some((items, plan));
        }
    }

    fn choose(&mut self, id: &str) {
        let Some(step) = self
            .offered_steps()
            .iter()
            .find(|step| text(step, "item") == id && selectable(step))
        else {
            return;
        };
        let asks_again = irreversible(step);
        if !self.chosen.remove(id) {
            self.chosen.insert(id.to_owned());
        }
        // Confirming stands for the changes it was given for.
        if asks_again {
            self.confirmed = false;
        }
    }

    /// The step an item's row shows and the plan that says what of it is left
    /// alone: the preview's for a chosen item once it is there (which may have
    /// no step for it), else what was offered.
    fn shown<'a>(&'a self, id: &str) -> Option<(Option<&'a Value>, &'a Value)> {
        let plan: &Value = match self.current() {
            Some(Ok(preview)) if self.chosen.contains(id) => preview,
            _ => self.offered.as_ref()?.as_ref().ok()?,
        };
        let step = values(&plan["steps"])
            .iter()
            .find(|step| text(step, "item") == id);
        Some((step, plan))
    }

    fn needs_confirmation(&self) -> bool {
        self.offered_steps()
            .iter()
            .any(|step| irreversible(step) && self.chosen.contains(text(step, "item")))
    }

    /// What applying sends and does; None while the values of the present
    /// choice are not shown, or are not confirmed.
    fn to_apply(&self) -> Option<(Value, Sent)> {
        if self.needs_confirmation() && !self.confirmed {
            return None;
        }
        let Some(Ok(plan)) = self.current() else {
            return None;
        };
        let steps = values(&plan["steps"]);
        let with = |effect: Option<&str>| -> Vec<String> {
            steps
                .iter()
                .filter(|step| effect.is_none_or(|effect| text(step, "effect") == effect))
                .map(|step| text(step, "item").to_owned())
                .collect()
        };
        let digest = text(plan, "digest");
        if steps.is_empty() || digest.is_empty() {
            return None;
        }
        // The whole choice, as the plan was read for it.
        let args = json!({"items": self.chosen, "plan": digest});
        let sent = Sent {
            items: with(None),
            restart: with(Some("restart")),
            sign_in: with(Some("nextSignIn")),
        };
        Some((args, sent))
    }
}

/// Why parts of the item are left alone. An item can be planned in part: it is
/// listed once, with its step.
fn left_of<'a>(plan: &'a Value, item: &'a str) -> impl Iterator<Item = &'a Value> {
    values(&plan["skipped"])
        .iter()
        .filter(move |skip| text(skip, "item") == item)
}

/// What is left alone of items that have no step.
fn left_alone(plan: &Value) -> Vec<&Value> {
    values(&plan["skipped"])
        .iter()
        .filter(|skip| {
            !values(&plan["steps"])
                .iter()
                .any(|step| text(step, "item") == text(skip, "item"))
        })
        .collect()
}

/// A text that another part of the catalog may not have: its key's last part
/// stands in.
fn named(prefix: &str, name: &str) -> String {
    let key = format!("{prefix}.{name}");
    let found = label(&key);
    if found == key { name.to_owned() } else { found }
}

/// A plan's setting as text, in the unit of its target.
fn setting_text(setting: &Value, unit: &str) -> String {
    let value = &setting["value"];
    match text(setting, "type") {
        "missing" => label("audit.unset"),
        "secret" => label("auditPage.value.secret"),
        "text" => value.as_str().unwrap_or_default().to_owned(),
        "service" => format!(
            "{} · {}",
            named("services.startType", text(value, "start")),
            label(if boolean(value, "running") {
                "services.filter.running"
            } else {
                "services.filter.stopped"
            })
        ),
        "number" => {
            let number = value.as_u64().unwrap_or_default();
            match unit {
                // TIMEQ_FOREVER.
                "days" | "minutes" if number == u64::from(u32::MAX) => {
                    label("auditPage.value.never")
                }
                "days" => tr!("auditPage.value.days", count = number / 86_400),
                "minutes" => tr!("auditPage.value.minutes", count = number / 60),
                "bytes" => tr!(
                    "auditPage.value.kilobytes",
                    size = theme::count((number / 1024) as f64)
                ),
                "audit" => label(match number {
                    0 => "auditPage.value.auditNone",
                    1 => "auditPage.value.auditSuccess",
                    2 => "auditPage.value.auditFailure",
                    _ => "auditPage.value.auditBoth",
                }),
                "switch" if number <= 1 => label(if number == 1 {
                    "auditPage.yes"
                } else {
                    "auditPage.no"
                }),
                _ => theme::count(number as f64),
            }
        }
        _ => String::new(),
    }
}

/// What a change leaves: a removed secret is not merely "not set".
fn after_text(change: &Value) -> String {
    if change["before"]["type"] == "secret" && change["after"]["type"] == "missing" {
        label("auditPage.value.removed")
    } else {
        setting_text(&change["after"], text(change, "unit"))
    }
}

fn skip_text(skipped: &Value) -> String {
    let reason = text(skipped, "reason");
    if reason == "needsParameter" {
        return label("auditPage.review.needsPolicy");
    }
    let reason = named("audit.skip", reason);
    match skipped["error"]["code"].as_u64() {
        Some(code) => tr!(
            "auditPage.review.errorCode",
            reason = reason,
            operation = text(&skipped["error"], "operation"),
            code = code
        ),
        None => reason,
    }
}

fn item_title(id: &str) -> String {
    format!("{id} {}", label(&format!("audit.items.{id}.title")))
}

impl Desktop {
    pub(in crate::frontend) fn audit_review(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.audit_enabled() && !self.audit_changing() && !self.audit_running() {
            self.open_dialog("auditReview", json!({}), window, cx);
        }
    }
    pub(in crate::frontend) fn audit_review_prepare(&mut self) {
        self.audit.remedy.review = Some(Review::default());
    }
    /// Reads what the open dialog lacks; reading changes nothing. One read is
    /// in flight at a time, and its answer asks for the next.
    pub(in crate::frontend) fn audit_review_read(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(items) = self.audit.remedy.review.as_ref().and_then(Review::wanted) else {
            return;
        };
        self.request(
            "audit_plan",
            json!({ "items": items }),
            Some("auditPlan"),
            window,
            cx,
        );
    }
    pub(in crate::frontend) fn audit_review_closed(&mut self) {
        self.audit.remedy.review = None;
    }

    /// The answers of `audit_plan`, `audit_apply` and `audit_rollback`.
    pub(in crate::frontend) fn audit_remedy_arrived(
        &mut self,
        command: &str,
        args: &Value,
        result: Result<Value, Value>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if command == "audit_plan" {
            // A dialog closed meanwhile has no use for it.
            if let Some(review) = &mut self.audit.remedy.review {
                let items = args["items"].as_array().map(|items| {
                    items
                        .iter()
                        .filter_map(|item| item.as_str().map(str::to_owned))
                        .collect()
                });
                review.arrived(items, result);
                self.audit_review_read(window, cx);
            }
        } else if self.audit_enabled() {
            let end = ending(&result);
            if !matches!(end, End::Cancelled | End::NotStarted(_)) {
                // A check still running read the values from before.
                self.pending
                    .retain(|_, pending| pending.command != "run_audit");
                self.audit_action(AuditAction::Run, window, cx);
            }
            self.audit.remedy.outcome = Some(Outcome {
                rollback: command == "audit_rollback",
                end,
                sent: std::mem::take(&mut self.audit.remedy.sent),
            });
        }
        window.refresh();
        cx.notify();
    }

    fn audit_choose(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(review) = &mut self.audit.remedy.review {
            review.choose(id);
        }
        self.audit_review_read(window, cx);
        window.refresh();
        cx.notify();
    }

    fn audit_apply(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((args, sent)) = self.audit.remedy.review.as_ref().and_then(Review::to_apply)
        else {
            return;
        };
        self.close_overlay(window, cx);
        self.audit_change("audit_apply", args, sent, window, cx);
    }

    fn audit_change(
        &mut self,
        command: &str,
        args: Value,
        sent: Sent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.audit_enabled() || self.audit_changing() {
            return;
        }
        self.audit.remedy.outcome = None;
        self.audit.remedy.sent = sent;
        self.request(command, args, Some("auditChange"), window, cx);
        cx.notify();
    }

    /// Asks before undoing: everything ever applied, or with `last` only the
    /// items of the apply that just ended.
    fn audit_ask_rollback(
        &mut self,
        last: Option<Sent>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (title, body) = match &last {
            Some(sent) => (
                label("auditPage.rollback.lastTitle"),
                tr!("auditPage.rollback.lastBody", items = sent.items.join(", ")),
            ),
            None => (
                label("auditPage.rollback.title"),
                label("auditPage.rollback.body"),
            ),
        };
        let sent = last.unwrap_or_default();
        self.ask(
            title,
            body,
            label("auditPage.rollback.confirm"),
            false,
            move |this, window, cx| {
                // No items means every saved record.
                let args = json!({ "items": sent.items });
                this.audit_change("audit_rollback", args, sent.clone(), window, cx);
            },
            window,
            cx,
        );
    }

    /// "Review remedies" at the end of the title row, and the room it takes
    /// from the search box.
    pub(in crate::frontend) fn audit_review_button(
        &self,
        window: &Window,
        cx: &Context<Self>,
    ) -> Option<(Button, Pixels)> {
        if self.page != "audit" || self.audit_report().is_none() {
            return None;
        }
        let busy = self.audit_changing() || self.audit_running();
        let text = label("auditPage.review.button");
        let width = theme::text_width(&text, cx.theme().font_size, window, cx).ceil()
            + px(2. * 12. + 2. + 8.);
        let button = self
            .btn("audit-review", text, None, Tone::Accent)
            .inert_dimmed(busy)
            .on_click(cx.listener(|this, _, window, cx| this.audit_review(window, cx)));
        Some((button, width))
    }

    /// The footer's "undo remedies": what was saved is not known without
    /// elevation, so it is always offered.
    pub(in crate::frontend) fn audit_rollback_button(&self, cx: &mut Context<Self>) -> Div {
        div().ml_auto().flex().child(
            self.btn_small(
                "audit-rollback",
                label("auditPage.rollback.button"),
                None,
                Tone::Plain,
            )
            .inert_dimmed(self.audit_changing() || self.audit_running())
            .on_click(cx.listener(|this, _, window, cx| this.audit_ask_rollback(None, window, cx))),
        )
    }

    /// The running change, or how the last one ended.
    pub(in crate::frontend) fn audit_change_banner(
        &self,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let p = self.palette;
        let running = self
            .pending
            .values()
            .find_map(|pending| match pending.command.as_str() {
                "audit_apply" => Some("auditPage.change.applying"),
                "audit_rollback" => Some("auditPage.change.rollingBack"),
                _ => None,
            });
        let outcome = self.audit.remedy.outcome.as_ref();
        let (message, color) = match (running, outcome) {
            (Some(key), _) => (label(key), p.accent),
            (None, Some(outcome)) => match (outcome.end, outcome.rollback) {
                (End::Done, false) => (label("auditPage.change.applied"), p.good),
                (End::Done, true) => (label("auditPage.change.rolledBack"), p.good),
                (End::Failed(code), rollback) => (
                    goodgood_core::i18n::format(failure_key(code, rollback), &[("code", &code)]),
                    match code {
                        INCONSISTENT | STORE_UNUSABLE => p.danger,
                        NOTHING_TO_UNDO => p.muted,
                        _ => p.caution,
                    },
                ),
                (End::Cancelled, _) => (label("auditPage.change.cancelled"), p.muted),
                (End::NotStarted(code), _) => {
                    (tr!("auditPage.change.startFailed", code = code), p.danger)
                }
                (End::Unknown(code), _) => {
                    (tr!("auditPage.change.unknown", code = code), p.caution)
                }
            },
            (None, None) => return None,
        };
        let changed = outcome.filter(|o| running.is_none() && o.end.may_have_changed());
        let mut lines = div().flex_1().min_w_0().flex().flex_col().child(message);
        if let Some(outcome) = changed {
            for (key, items) in [
                ("auditPage.change.restart", &outcome.sent.restart),
                ("auditPage.change.signIn", &outcome.sent.sign_in),
            ] {
                if !items.is_empty() {
                    let line = goodgood_core::i18n::format(key, &[("items", &items.join(", "))]);
                    lines = lines.child(div().font_weight(theme::LABEL_WEIGHT).child(line));
                }
            }
        }
        // What this apply may have changed can be undone from here.
        let undo = changed
            .filter(|outcome| !outcome.rollback && !outcome.sent.items.is_empty())
            .map(|outcome| outcome.sent.clone());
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
                .when(running.is_some(), |d| d.child(self.spinner(12., p.accent)))
                .child(lines)
                .when_some(undo, |d, sent| {
                    d.child(
                        self.btn_small(
                            "audit-undo",
                            label("auditPage.change.undo"),
                            None,
                            Tone::Plain,
                        )
                        .inert_dimmed(self.audit_running())
                        .on_click(cx.listener(
                            move |this, _, window, cx| {
                                this.audit_ask_rollback(Some(sent.clone()), window, cx)
                            },
                        )),
                    )
                })
                .into_any_element(),
        )
    }

    pub(in crate::frontend) fn audit_review_dialog(
        &self,
        dialog: Dialog,
        modal: &Modal,
        cx: &mut Context<Self>,
    ) -> Dialog {
        let p = self.palette;
        let id = modal.id;
        let review = self.audit.remedy.review.as_ref();
        let mut body = div()
            .pt(px(22.))
            .px(px(24.))
            .pb(px(20.))
            .flex()
            .flex_col()
            .gap(px(10.))
            .child(self.dialog_title(modal.title.clone()))
            .child(
                div()
                    .text_color(p.muted)
                    .child(label("auditPage.review.intro")),
            );
        match review.and_then(|review| Some((review, review.offered.as_ref()?))) {
            None => {
                body = body.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .child(self.spinner(14., p.accent))
                        .child(label("auditPage.review.reading")),
                );
            }
            Some((_, Err(()))) => {
                body = body.child(
                    div()
                        .text_color(p.danger)
                        .child(label("auditPage.review.failed")),
                );
            }
            Some((review, Ok(plan))) => body = body.child(self.audit_plan_list(review, plan, cx)),
        }
        let chosen = review.map_or(0, |review| review.chosen.len());
        let ready = !self.audit_changing() && review.is_some_and(|r| r.to_apply().is_some());
        let reading = review.is_some_and(|r| matches!(r.wanted(), Some(Some(_))));
        let unread = review.is_some_and(|r| matches!(r.current(), Some(Err(()))));
        let mut status = div()
            .flex_1()
            .min_w_0()
            .flex()
            .items_center()
            .gap(px(8.))
            .text_color(p.muted)
            .child(tr!("auditPage.review.selected", count = chosen));
        if reading {
            status = status
                .child(self.spinner(12., p.accent))
                .child(label("auditPage.review.rereading"));
        } else if unread {
            status = status.child(
                div()
                    .min_w_0()
                    .text_color(p.danger)
                    .child(label("auditPage.review.rereadFailed")),
            );
        }
        dialog.child(self.dialog_body(id).child(body)).footer(
            self.measure(id, 1).child(
                self.dialog_footer()
                    .child(status)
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
                            format!("modal-{id}-apply"),
                            label("auditPage.review.apply"),
                            None,
                            Tone::Accent,
                        )
                        .min_w(px(96.))
                        .inert_dimmed(!ready)
                        .on_click(cx.listener(|this, _, window, cx| this.audit_apply(window, cx))),
                    ),
            ),
        )
    }

    /// The steps to choose from, what is left alone and why, and what is only
    /// ever explained.
    fn audit_plan_list(&self, review: &Review, plan: &Value, cx: &mut Context<Self>) -> Div {
        let p = self.palette;
        let steps = values(&plan["steps"]);
        let skipped = left_alone(plan);
        let unread = values(&plan["unread"]);
        let mut list = div().flex().flex_col().gap(px(2.));
        if steps.is_empty() && skipped.is_empty() && unread.is_empty() {
            list = list.child(label("auditPage.review.empty"));
        } else {
            let column = |key: &str| div().w(px(VALUE)).flex_shrink_0().child(label(key));
            list = list.child(
                div()
                    .flex()
                    .gap(px(10.))
                    .pl(px(36.))
                    .pr(px(8.))
                    .pb(px(4.))
                    .border_b_1()
                    .border_color(p.stroke)
                    .text_color(p.muted)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(label("auditPage.review.columnItem")),
                    )
                    .child(column("auditPage.review.columnBefore"))
                    .child(column("auditPage.review.columnAfter")),
            );
        }
        for step in steps {
            list = list.child(self.audit_step(review, step, cx));
        }
        for skip in skipped {
            list = list.child(self.audit_left(text(skip, "item"), skip_text(skip)));
        }
        let why = label(if boolean(plan, "elevated") {
            "auditPage.review.unreadElevated"
        } else {
            "auditPage.review.unread"
        });
        for item in unread.iter().filter_map(Value::as_str) {
            list = list.child(self.audit_left(item, why.clone()));
        }
        let guidance: Vec<&str> = self.audit_report().map_or_else(Vec::new, |report| {
            values(&report["findings"])
                .iter()
                .filter(|finding| text(finding, "status") == "vulnerable")
                .map(|finding| text(finding, "id"))
                .filter(|id| {
                    catalog::find(id).is_some_and(|item| {
                        matches!(
                            item.grade,
                            goodgood_core::audit::Grade::Impact
                                | goodgood_core::audit::Grade::Guide
                        )
                    })
                })
                .collect()
        });
        if !guidance.is_empty() {
            list = list.child(div().pt(px(8.)).text_color(p.muted).child(tr!(
                "auditPage.review.guidance",
                count = guidance.len(),
                items = guidance.join(", ")
            )));
        }
        if review.needs_confirmation() {
            let confirmed = review.confirmed;
            list = list.child(
                Button::new("audit-confirm-irreversible")
                    .w_full()
                    .flex()
                    .items_center()
                    .justify_start()
                    .gap(px(10.))
                    .px(px(8.))
                    .py(px(6.))
                    .rounded(px(4.))
                    .line_height(theme::line_height())
                    .text_color(p.danger)
                    .role(Role::CheckBox)
                    .aria_toggled(if confirmed {
                        Toggled::True
                    } else {
                        Toggled::False
                    })
                    .accessibility_label(label("auditPage.review.confirm"))
                    .hover(move |s| s.bg(p.hover))
                    .child(self.check_box(confirmed, false))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(label("auditPage.review.confirm")),
                    )
                    .on_click(cx.listener(|this, _, window, cx| {
                        if let Some(review) = &mut this.audit.remedy.review {
                            review.confirmed = !review.confirmed;
                        }
                        window.refresh();
                        cx.notify();
                    })),
            );
        }
        list
    }

    /// An item that cannot be chosen, and why.
    fn audit_left(&self, item: &str, reason: String) -> Div {
        let p = self.palette;
        div()
            .flex()
            .items_start()
            .gap(px(10.))
            .px(px(8.))
            .py(px(6.))
            .child(div().opacity(0.4).child(self.check_box(false, true)))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .child(div().text_color(p.muted).child(item_title(item)))
                    .child(
                        div()
                            .text_size(theme::font(12.))
                            .text_color(p.caution)
                            .child(reason),
                    ),
            )
    }

    /// One item of the plan: its changes, what they affect and when they hold.
    fn audit_step(&self, review: &Review, offered: &Value, cx: &mut Context<Self>) -> AnyElement {
        let p = self.palette;
        let id = text(offered, "item").to_owned();
        let chosen = review.chosen.contains(&id);
        let allowed = selectable(offered);
        let (step, plan) = review.shown(&id).unwrap_or((Some(offered), offered));
        let grade = catalog::find(&id).map(|item| {
            label(match item.grade {
                goodgood_core::audit::Grade::Auto => "audit.grade.auto",
                _ => "audit.grade.approve",
            })
        });
        let note = |color: Hsla, value: String| {
            div()
                .text_size(theme::font(12.))
                .text_color(color)
                .child(value)
        };
        let mut column = div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .gap(px(3.))
            .child(
                div()
                    .flex()
                    .items_start()
                    .justify_between()
                    .gap(px(8.))
                    .child(div().min_w_0().child(item_title(&id)))
                    .children(grade.map(|grade| {
                        div()
                            .flex_shrink_0()
                            .px(px(8.))
                            .border_1()
                            .border_color(p.stroke)
                            .rounded_full()
                            .text_size(theme::font(11.))
                            .text_color(p.muted)
                            .child(grade)
                    })),
            );
        let changes = step.map_or(&[][..], |step| values(&step["changes"]));
        for change in changes {
            let value = |content: String| div().w(px(VALUE)).flex_shrink_0().child(content);
            let target = text(change, "target");
            let name = label(&report::target_key(target));
            let name = if name == report::target_key(target) {
                target.to_owned()
            } else {
                name
            };
            column = column.child(
                div()
                    .flex()
                    .items_start()
                    .gap(px(10.))
                    .text_size(theme::font(12.))
                    .child(div().flex_1().min_w_0().text_color(p.muted).child(name))
                    .child(value(setting_text(&change["before"], text(change, "unit"))))
                    .child(value(after_text(change)).font_weight(theme::LABEL_WEIGHT)),
            );
        }
        let impact = format!("audit.items.{id}.impact");
        let text_of_impact = label(&impact);
        if text_of_impact != impact {
            column = column.child(note(p.muted, text_of_impact));
        }
        if let Some(step) = step {
            let effect = named("audit.effect", text(step, "effect"));
            column = column.child(note(
                p.muted,
                tr!("auditPage.review.effect", effect = effect),
            ));
        }
        if irreversible(offered) {
            column = column.child(note(p.danger, label("auditPage.review.irreversible")));
        }
        for skip in left_of(plan, &id) {
            column = column.child(note(p.caution, skip_text(skip)));
        }
        if !allowed {
            column = column.child(note(p.caution, label("auditPage.review.needsPolicy")));
        }
        let hover = p.hover;
        let item = id.clone();
        Button::new(SharedString::from(format!("audit-step-{id}")))
            .w_full()
            .flex()
            .items_start()
            .justify_start()
            .gap(px(10.))
            .px(px(8.))
            .py(px(6.))
            .rounded(px(4.))
            .line_height(theme::line_height())
            .when(irreversible(offered), |b| {
                b.border_1().border_color(p.danger.opacity(0.6))
            })
            .role(Role::CheckBox)
            .aria_toggled(if chosen {
                Toggled::True
            } else {
                Toggled::False
            })
            .accessibility_label(item_title(&id))
            .when(allowed, |b| b.hover(move |s| s.bg(hover)))
            .disabled(!allowed)
            .child(self.check_box(chosen, !allowed))
            .child(column)
            .on_click(cx.listener(move |this, _, window, cx| {
                this.audit_choose(&item, window, cx);
            }))
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    // Named imports keep the glob-imported GPUI `test` macro out of scope.
    use super::{End, Review, ending, left_alone, left_of};
    use serde_json::{Value, json};

    fn step(item: &str, reversible: bool) -> Value {
        json!({"item": item, "effect": "now", "changes": [{"reversible": reversible}]})
    }

    fn items(ids: &[&str]) -> Option<Vec<String>> {
        Some(ids.iter().map(|id| id.to_string()).collect())
    }

    fn preview(steps: &[Value]) -> Result<Value, Value> {
        Ok(json!({"steps": steps, "skipped": [], "digest": "d"}))
    }

    fn review() -> Review {
        let mut review = Review::default();
        // W-10 is automatic, W-04 and W-52 need approval, W-41 a policy file.
        review.arrived(None, Ok(json!({
            "steps": [step("W-10", true), step("W-04", true), step("W-52", false), step("W-41", true)],
            "skipped": [],
        })));
        review
    }

    #[test]
    fn only_automatic_items_are_chosen_and_applying_waits_for_their_plan() {
        let mut review = review();
        assert_eq!(review.wanted(), Some(items(&["W-10"])));
        assert!(review.to_apply().is_none());
        review.arrived(items(&["W-10"]), preview(&[step("W-10", true)]));
        assert_eq!(review.wanted(), None);
        let (args, sent) = review.to_apply().unwrap();
        assert_eq!(args, json!({"items": ["W-10"], "plan": "d"}));
        assert_eq!(sent.items, ["W-10"]);
    }

    #[test]
    fn the_plan_of_an_earlier_choice_is_dropped_and_applying_is_off_meanwhile() {
        let mut review = review();
        review.arrived(items(&["W-10"]), preview(&[step("W-10", true)]));
        review.choose("W-04");
        assert!(review.to_apply().is_none());
        // The answer for the earlier choice comes late.
        review.arrived(items(&["W-10"]), preview(&[step("W-10", true)]));
        assert!(review.to_apply().is_none());
        assert_eq!(review.wanted(), Some(items(&["W-04", "W-10"])));
        review.arrived(
            items(&["W-04", "W-10"]),
            preview(&[step("W-10", true), step("W-04", true)]),
        );
        assert!(review.to_apply().is_some());
    }

    #[test]
    fn a_chosen_row_shows_the_plan_of_the_choice_even_without_a_step() {
        let mut review = review();
        review.choose("W-04");
        review.arrived(items(&["W-04", "W-10"]), preview(&[step("W-10", true)]));
        assert!(review.shown("W-04").unwrap().0.is_none());
        assert!(review.shown("W-10").unwrap().0.is_some());
        // Not chosen: what was offered.
        assert!(review.shown("W-52").unwrap().0.is_some());
    }

    #[test]
    fn items_that_need_a_policy_file_or_are_not_planned_cannot_be_chosen() {
        let mut review = review();
        review.choose("W-41");
        review.choose("W-99");
        assert_eq!(review.wanted(), Some(items(&["W-10"])));
        review.choose("W-10");
        assert_eq!(review.wanted(), None);
        assert!(review.to_apply().is_none());
    }

    #[test]
    fn a_change_that_cannot_be_undone_waits_for_its_own_confirmation() {
        let mut review = review();
        let chosen = |review: &mut Review| {
            let wanted = review.wanted().flatten();
            if let Some(wanted) = wanted {
                let steps: Vec<_> = wanted.iter().map(|id| step(id, id != "W-52")).collect();
                review.arrived(Some(wanted), preview(&steps));
            }
        };
        review.choose("W-52");
        chosen(&mut review);
        assert!(review.to_apply().is_none());
        review.confirmed = true;
        assert!(review.to_apply().is_some());
        // Other items leave the answer alone; choosing it again asks again.
        review.choose("W-04");
        chosen(&mut review);
        assert!(review.to_apply().is_some());
        review.choose("W-52");
        review.choose("W-52");
        chosen(&mut review);
        assert!(review.to_apply().is_none());
    }

    #[test]
    fn what_takes_effect_later_is_kept_for_the_banner() {
        let mut review = review();
        let mut later = step("W-10", true);
        later["effect"] = json!("restart");
        review.arrived(items(&["W-10"]), preview(&[later]));
        let (_, sent) = review.to_apply().unwrap();
        assert_eq!(sent.restart, ["W-10"]);
        assert!(sent.sign_in.is_empty());
    }

    #[test]
    fn a_failed_read_offers_nothing_to_apply_and_is_not_read_again() {
        let mut review = review();
        review.arrived(items(&["W-10"]), Err(json!("refused")));
        assert_eq!(review.wanted(), None);
        assert!(review.to_apply().is_none());
        review.arrived(None, Err(json!("refused")));
        assert_eq!(review.wanted(), None);
        assert!(review.to_apply().is_none());
    }

    #[test]
    fn an_item_planned_in_part_is_listed_once_with_what_is_left() {
        let plan = json!({
            "steps": [step("W-42", true)],
            "skipped": [
                {"item": "W-42", "reason": "policyManaged"},
                {"item": "W-40", "reason": "needsRestart"},
            ],
        });
        let alone = left_alone(&plan);
        assert_eq!(alone.len(), 1);
        assert_eq!(alone[0]["item"], "W-40");
        assert_eq!(left_of(&plan, "W-42").count(), 1);
    }

    #[test]
    fn how_a_change_ended_tells_whether_anything_may_have_been_written() {
        let run = |state: &str, code: u64| ending(&Ok(json!({"state": state, "code": code})));
        assert_eq!(run("done", 0), End::Done);
        assert_eq!(run("cancelled", 1223), End::Cancelled);
        assert_eq!(run("notStarted", 2), End::NotStarted(2));
        assert_eq!(run("unknown", 6), End::Unknown(6));
        assert_eq!(ending(&Err(json!("refused"))), End::NotStarted(87));
        for written in [
            run("done", 0),
            run("unknown", 6),
            run("failed", 4),
            run("failed", 5),
        ] {
            assert!(written.may_have_changed(), "{written:?}");
        }
        // A changed plan, nothing to undo and an unusable folder wrote nothing.
        for code in [6, 7, 8] {
            assert!(!run("failed", code).may_have_changed(), "{code}");
        }
    }
}
