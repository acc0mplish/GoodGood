//! Saving the evidence folder from the audit page: the dialog's choices, the
//! screenshots attached to items and how the last save ended. The host keeps
//! the reports and writes the folder (`audit_evidence`).
use super::super::dialogs::Modal;
use super::super::pages::date_time;
use super::super::*;
use super::AuditAction;
use goodgood_core::audit::evidence::{MAX_ATTACHMENTS, Refusal};
use gpui_kit::component::{ActiveTheme, dialog::Dialog};
use widgets::{ButtonExt, Field, Tone};

pub(in crate::frontend) const EVIDENCE_WIDTH: f32 = 560.;
pub(in crate::frontend) const EVIDENCE_EDGE: f32 = 24.;

/// The cache key of the earlier report's file dialog, which tells its answer
/// apart from other file dialogs.
pub(in crate::frontend) const BEFORE_PICK: &str = "auditBefore";

/// What the earlier side of the comparison is taken from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Before {
    None,
    /// The first check since the page was turned on.
    First,
    File,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Screenshot {
    item: String,
    path: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Notice {
    Saved {
        path: String,
        files: u64,
        sha256: String,
        sensitive: bool,
    },
    /// Why nothing was written, or why files were not attached.
    Problems(Vec<String>),
}

/// Kept while the page is on, in memory only; screenshots stay through new
/// checks.
#[derive(Default)]
pub(in crate::frontend) struct Evidence {
    /// The `checkedAt` of the earliest check.
    first_checked: Option<i64>,
    asset_id: String,
    /// None until something else than the default is chosen.
    chosen: Option<Before>,
    file: Option<String>,
    sensitive: bool,
    attachments: Vec<Screenshot>,
    notice: Option<Notice>,
}

/// The width the title row needs for its three buttons in every language.
const TITLE_ROOM: f32 = 1240.;

fn narrow(window: &Window) -> bool {
    f32::from(window.viewport_size().width) < TITLE_ROOM
}

fn file_name(path: &str) -> String {
    std::path::Path::new(path).file_name().map_or_else(
        || path.to_owned(),
        |name| name.to_string_lossy().into_owned(),
    )
}

impl Evidence {
    pub(super) fn saw(&mut self, checked_at: i64) {
        self.first_checked = Some(
            self.first_checked
                .map_or(checked_at, |first| first.min(checked_at)),
        );
    }

    /// The first check, when it is not the present one.
    fn first_before(&self, present: i64) -> Option<i64> {
        self.first_checked.filter(|first| *first < present)
    }

    /// What is chosen, or by default the first check when there is one.
    fn before(&self, present: i64) -> Before {
        let first = self.first_before(present).is_some();
        let usable = |before: &Before| match before {
            Before::None => true,
            Before::First => first,
            Before::File => self.file.is_some(),
        };
        self.chosen
            .filter(usable)
            .unwrap_or(if first { Before::First } else { Before::None })
    }

    /// False when some did not fit.
    fn attach(&mut self, item: &str, paths: impl IntoIterator<Item = String>) -> bool {
        let mut all = true;
        for path in paths {
            let one = Screenshot {
                item: item.to_owned(),
                path,
            };
            if self.attachments.contains(&one) {
                continue;
            }
            if self.attachments.len() < MAX_ATTACHMENTS {
                self.attachments.push(one);
            } else {
                all = false;
            }
        }
        // By item, in the order they were added.
        self.attachments.sort_by(|a, b| a.item.cmp(&b.item));
        all
    }

    fn detach(&mut self, item: &str, path: &str) {
        self.attachments
            .retain(|one| one.item != item || one.path != path);
    }

    fn attached(&self, item: &str) -> usize {
        self.attachments
            .iter()
            .filter(|one| one.item == item)
            .count()
    }

    /// The arguments of `audit_evidence` for the report checked at `present`.
    fn request(&self, present: i64) -> Value {
        let before = match self.before(present) {
            Before::None => json!({"kind": "none"}),
            Before::First => json!({"kind": "first"}),
            Before::File => json!({"kind": "file", "path": self.file}),
        };
        let asset_id = self.asset_id.trim();
        let attachments: Vec<Value> = self
            .attachments
            .iter()
            .map(|one| json!({"item": one.item, "path": one.path}))
            .collect();
        json!({
            "assetId": (!asset_id.is_empty()).then_some(asset_id),
            "before": before,
            "attachments": attachments,
            "sensitive": self.sensitive,
            "checkedAt": present,
        })
    }
}

/// How a save ended; nothing when the folder dialog was cancelled.
fn ended(result: &Result<Value, Value>) -> Option<Notice> {
    let failed =
        |error: &str| Notice::Problems(vec![tr!("auditPage.evidence.failed", error = error)]);
    let answer = match result {
        Ok(answer) => answer,
        Err(error) => return Some(failed(error.as_str().unwrap_or_default())),
    };
    Some(match text(answer, "state") {
        "cancelled" => return None,
        "saved" => Notice::Saved {
            path: text(answer, "path").to_owned(),
            files: answer["files"].as_u64().unwrap_or_default(),
            sha256: text(answer, "sha256").to_owned(),
            sensitive: boolean(answer, "sensitive"),
        },
        "refused" => {
            let reason = text(answer, "reason");
            let why = if let Some(item) = answer["item"].as_str() {
                tr!(
                    "auditPage.evidence.refusedItem",
                    item = item,
                    reason = reason
                )
            } else if boolean(answer, "before") {
                tr!("auditPage.evidence.refusedBefore", reason = reason)
            } else {
                reason.to_owned()
            };
            Notice::Problems(vec![label("auditPage.evidence.refused"), why])
        }
        _ => failed(text(answer, "error")),
    })
}

impl Desktop {
    fn audit_saving(&self) -> bool {
        self.pending
            .values()
            .any(|pending| pending.command == "audit_evidence")
    }

    /// Whether there is a finished report to save.
    fn audit_can_save(&self) -> bool {
        self.audit_report().is_some()
            && !self.audit_running()
            && !self.audit_changing()
            && !self.audit_saving()
    }

    fn audit_checked_at(&self) -> i64 {
        self.audit_report()
            .map_or(0, |report| number(report, "checkedAt") as i64)
    }

    pub(super) fn audit_evidence_open(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.audit_enabled() && self.audit_can_save() {
            self.open_dialog("auditEvidence", json!({}), window, cx);
        }
    }

    pub(in crate::frontend) fn audit_evidence_prepare(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Original values are asked for anew each time.
        self.audit.evidence.sensitive = false;
        let asset_id = self.audit.evidence.asset_id.clone();
        self.form("value", &asset_id, window, cx);
        if let Some(input) = self.forms.get("value").cloned() {
            self.ui.input_subscriptions.push(cx.subscribe_in(
                &input,
                window,
                |this, input, event, window, cx| {
                    if matches!(event, InputEvent::Change) {
                        this.audit.evidence.asset_id = input.read(cx).value().to_string();
                        window.refresh();
                    }
                },
            ));
        }
    }

    pub(super) fn audit_attach_pick(
        &mut self,
        item: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.audit_enabled() {
            self.request(
                "audit_attach_pick",
                json!({ "item": item }),
                Some("auditAttach"),
                window,
                cx,
            );
        }
    }

    /// The answers of this file's requests; none is kept with the other data.
    pub(in crate::frontend) fn audit_evidence_arrived(
        &mut self,
        command: &str,
        result: Result<Value, Value>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.audit_enabled() {
            return;
        }
        match command {
            "audit_attach_pick" => match result {
                Ok(picked) if picked.is_object() => {
                    let paths = values(&picked["paths"])
                        .iter()
                        .filter_map(|path| path.as_str().map(str::to_owned));
                    let all = self.audit.evidence.attach(text(&picked, "item"), paths);
                    let mut problems: Vec<String> = values(&picked["refused"])
                        .iter()
                        .map(|one| {
                            tr!(
                                "auditPage.evidence.refusedFile",
                                name = text(one, "name"),
                                reason = text(one, "reason")
                            )
                        })
                        .collect();
                    if !all {
                        problems.push(Refusal::TooMany.text(&goodgood_core::i18n::text));
                    }
                    if !problems.is_empty() {
                        self.audit.evidence.notice = Some(Notice::Problems(problems));
                    }
                }
                _ => {}
            },
            "audit_evidence" => self.audit.evidence.notice = ended(&result),
            "pick_path" => {
                if let Ok(Value::String(path)) = result {
                    self.audit.evidence.file = Some(path);
                    self.audit.evidence.chosen = Some(Before::File);
                }
            }
            _ => {}
        }
        window.refresh();
        cx.notify();
    }

    fn audit_choose_before(&mut self, before: Before, window: &mut Window, cx: &mut Context<Self>) {
        let present = self.audit_checked_at();
        let evidence = &mut self.audit.evidence;
        // A chosen file is chosen again by pressing its row once more.
        if before == Before::File
            && (evidence.file.is_none() || evidence.before(present) == Before::File)
        {
            self.request(
                "pick_path",
                json!({"folder": false}),
                Some(BEFORE_PICK),
                window,
                cx,
            );
        } else {
            evidence.chosen = Some(before);
        }
        window.refresh();
        cx.notify();
    }

    fn audit_evidence_save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.audit_enabled() || !self.audit_can_save() {
            return;
        }
        // As the box shows it, also while text is still being composed.
        if let Some(input) = self.forms.get("value") {
            self.audit.evidence.asset_id = input.read(cx).value().to_string();
        }
        let args = self.audit.evidence.request(self.audit_checked_at());
        self.audit.evidence.notice = None;
        self.close_overlay(window, cx);
        self.request("audit_evidence", args, Some("auditEvidence"), window, cx);
        cx.notify();
    }

    /// "Save evidence" in the title row, and the room it takes from the
    /// search box. A window too narrow for it has it in the page's footer.
    pub(in crate::frontend) fn audit_evidence_button(
        &self,
        window: &Window,
        cx: &Context<Self>,
    ) -> Option<(Button, Pixels)> {
        if self.page != "audit" || self.audit_report().is_none() || narrow(window) {
            return None;
        }
        let busy = !self.audit_can_save();
        let text = label("auditPage.evidence.button");
        let width = theme::text_width(&text, cx.theme().font_size, window, cx).ceil()
            + px(2. * 12. + 2. + 8.);
        let button = self
            .tool_button(
                "audit-evidence",
                text,
                None,
                Action::Audit(AuditAction::Evidence),
                false,
                cx,
            )
            .disabled(busy)
            .when(busy, |b| b.opacity(0.6));
        Some((button, width))
    }

    /// The same button where the title row has no room for it.
    pub(in crate::frontend) fn audit_evidence_footer(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<Button> {
        narrow(window).then(|| {
            self.btn_small(
                "audit-evidence-footer",
                label("auditPage.evidence.button"),
                None,
                Tone::Plain,
            )
            .inert_dimmed(!self.audit_can_save())
            .on_click(cx.listener(|this, _, window, cx| {
                this.act(Action::Audit(AuditAction::Evidence), window, cx)
            }))
        })
    }

    /// The screenshots of one item, in its details.
    pub(in crate::frontend) fn audit_attach_section(
        &self,
        item: &str,
        cx: &mut Context<Self>,
    ) -> Div {
        let count = self.audit.evidence.attached(item);
        let id = item.to_owned();
        div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(8.))
            .child(
                self.btn_small(
                    "audit-attach",
                    label("auditPage.evidence.attach"),
                    None,
                    Tone::Plain,
                )
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.act(Action::Audit(AuditAction::Attach(id.clone())), window, cx)
                })),
            )
            .child(
                div()
                    .text_color(self.palette.muted)
                    .child(tr!("auditPage.evidence.attached", count = count)),
            )
    }

    /// The running save, or how the last one ended.
    pub(in crate::frontend) fn audit_evidence_banner(
        &self,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let p = self.palette;
        let saving = self.audit_saving();
        let notice = self.audit.evidence.notice.as_ref();
        let mut lines = div().flex_1().min_w_0().flex().flex_col();
        let color = match notice {
            _ if saving => {
                lines = lines.child(label("auditPage.evidence.saving"));
                p.accent
            }
            Some(Notice::Saved {
                path,
                files,
                sha256,
                sensitive,
            }) => {
                lines = lines
                    .child(tr!("auditPage.evidence.saved", count = files))
                    .child(tr!("auditPage.evidence.path", path = path))
                    .child(tr!("auditPage.evidence.digest", digest = sha256));
                if *sensitive {
                    lines = lines.child(
                        div()
                            .text_color(p.caution)
                            .child(label("audit.report.sensitiveShown")),
                    );
                }
                p.good
            }
            Some(Notice::Problems(problems)) => {
                for problem in problems {
                    lines = lines.child(div().child(problem.clone()));
                }
                p.caution
            }
            None => return None,
        };
        let saved = !saving && matches!(notice, Some(Notice::Saved { .. }));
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
                .when(saving, |d| d.child(self.spinner(12., p.accent)))
                .child(lines)
                .when(saved, |d| {
                    d.child(
                        self.btn_small(
                            "audit-evidence-open",
                            label("auditPage.evidence.openFolder"),
                            None,
                            Tone::Plain,
                        )
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.act(
                                Action::Invoke("audit_open_evidence".into(), json!({})),
                                window,
                                cx,
                            )
                        })),
                    )
                })
                .when(!saving, |d| {
                    d.child(
                        self.btn_small(
                            "audit-evidence-dismiss",
                            label("common.close"),
                            None,
                            Tone::Plain,
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.audit.evidence.notice = None;
                            cx.notify();
                        })),
                    )
                })
                .into_any_element(),
        )
    }

    pub(in crate::frontend) fn audit_evidence_dialog(
        &self,
        dialog: Dialog,
        modal: &Modal,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Dialog {
        let p = self.palette;
        let id = modal.id;
        let evidence = &self.audit.evidence;
        let present = self.audit_checked_at();
        let chosen = evidence.before(present);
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
            .child(self.dialog_title(modal.title.clone()))
            .child(note(p.muted, "auditPage.evidence.intro"))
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
        body = body
            .child(heading("auditPage.evidence.before"))
            .child(self.audit_before_row(
                Before::None,
                chosen,
                label("auditPage.evidence.beforeNone"),
                cx,
            ));
        if let Some(first) = evidence.first_before(present) {
            body = body.child(self.audit_before_row(
                Before::First,
                chosen,
                tr!(
                    "auditPage.evidence.beforeFirst",
                    time = date_time(first as f64)
                ),
                cx,
            ));
        }
        let file = evidence.file.as_deref().map_or_else(
            || label("auditPage.evidence.beforeFile"),
            |path| {
                tr!(
                    "auditPage.evidence.beforeFileChosen",
                    name = file_name(path)
                )
            },
        );
        body = body
            .child(self.audit_before_row(Before::File, chosen, file, cx))
            .child(heading("auditPage.evidence.attachments"));
        if evidence.attachments.is_empty() {
            body = body.child(note(p.muted, "auditPage.evidence.noAttachments"));
        }
        for (index, one) in evidence.attachments.iter().enumerate() {
            let (item, path) = (one.item.clone(), one.path.clone());
            body = body.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .px(px(8.))
                    .child(div().flex_shrink_0().child(one.item.clone()))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .child(file_name(&one.path)),
                    )
                    .child(
                        self.btn_small(
                            format!("modal-{id}-remove-{index}"),
                            label("auditPage.evidence.remove"),
                            None,
                            Tone::Plain,
                        )
                        .on_click(cx.listener(
                            move |this, _, window, cx| {
                                this.audit.evidence.detach(&item, &path);
                                window.refresh();
                                cx.notify();
                            },
                        )),
                    ),
            );
        }
        let sensitive = evidence.sensitive;
        body = body
            .child(note(p.caution, "auditPage.evidence.screenshotNotice"))
            .child(
                Button::new("audit-evidence-sensitive")
                    .w_full()
                    .flex()
                    .items_center()
                    .justify_start()
                    .gap(px(10.))
                    .px(px(8.))
                    .py(px(6.))
                    .rounded(px(4.))
                    .line_height(theme::line_height())
                    .role(Role::CheckBox)
                    .aria_toggled(if sensitive {
                        Toggled::True
                    } else {
                        Toggled::False
                    })
                    .accessibility_label(label("auditPage.evidence.sensitive"))
                    .hover(move |s| s.bg(p.hover))
                    .child(self.check_box(sensitive, false))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(label("auditPage.evidence.sensitive")),
                    )
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.audit.evidence.sensitive = !this.audit.evidence.sensitive;
                        window.refresh();
                        cx.notify();
                    })),
            );
        if sensitive {
            body = body.child(note(p.danger, "audit.report.sensitiveShown"));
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
                            label("auditPage.evidence.save"),
                            None,
                            Tone::Accent,
                        )
                        .min_w(px(96.))
                        .inert_dimmed(!self.audit_can_save())
                        .on_click(
                            cx.listener(|this, _, window, cx| this.audit_evidence_save(window, cx)),
                        ),
                    ),
            ),
        )
    }

    /// One choice of the earlier result.
    fn audit_before_row(
        &self,
        before: Before,
        chosen: Before,
        name: String,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let p = self.palette;
        let on = before == chosen;
        let mark = div()
            .size(px(18.))
            .flex_shrink_0()
            .flex()
            .items_center()
            .justify_center()
            .rounded_full()
            .border_1()
            .border_color(if on { p.accent } else { p.stroke_strong })
            .bg(p.control_face)
            .when(on, |d| {
                d.child(div().size(px(10.)).rounded_full().bg(p.accent))
            });
        let id = match before {
            Before::None => "audit-before-none",
            Before::First => "audit-before-first",
            Before::File => "audit-before-file",
        };
        Button::new(id)
            .w_full()
            .flex()
            .items_center()
            .justify_start()
            .gap(px(10.))
            .px(px(8.))
            .py(px(4.))
            .rounded(px(4.))
            .line_height(theme::line_height())
            .role(Role::RadioButton)
            .aria_toggled(if on { Toggled::True } else { Toggled::False })
            .accessibility_label(name.clone())
            .hover(move |s| s.bg(p.hover))
            .child(mark)
            .child(div().flex_1().min_w_0().truncate().child(name))
            .on_click(
                cx.listener(move |this, _, window, cx| {
                    this.audit_choose_before(before, window, cx)
                }),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    // Named imports keep the glob-imported GPUI `test` macro out of scope.
    use super::{Before, Evidence, MAX_ATTACHMENTS, Notice, ended};
    use serde_json::json;

    fn paths(names: &[&str]) -> Vec<String> {
        names.iter().map(|name| name.to_string()).collect()
    }

    #[test]
    fn the_first_check_is_the_default_only_when_it_is_not_the_present_one() {
        let mut evidence = Evidence::default();
        assert_eq!(evidence.before(10), Before::None);
        evidence.saw(10);
        assert_eq!(evidence.before(10), Before::None);
        assert_eq!(evidence.first_before(10), None);
        // A later check, or an earlier one that ends late.
        evidence.saw(20);
        assert_eq!(evidence.first_before(20), Some(10));
        assert_eq!(evidence.before(20), Before::First);
        evidence.saw(5);
        assert_eq!(evidence.first_before(20), Some(5));
    }

    #[test]
    fn a_choice_holds_only_while_it_can_be_used() {
        let mut evidence = Evidence::default();
        evidence.saw(10);
        evidence.chosen = Some(Before::None);
        assert_eq!(evidence.before(20), Before::None);
        evidence.chosen = Some(Before::First);
        assert_eq!(evidence.before(10), Before::None);
        evidence.chosen = Some(Before::File);
        assert_eq!(evidence.before(20), Before::First);
        evidence.file = Some("report.json".into());
        assert_eq!(evidence.before(20), Before::File);
    }

    #[test]
    fn screenshots_are_added_once_up_to_the_limit_and_removed_one_by_one() {
        let mut evidence = Evidence::default();
        assert!(evidence.attach("W-10", paths(&["a.png", "b.png"])));
        assert!(evidence.attach("W-10", paths(&["a.png"])));
        assert!(evidence.attach("W-01", paths(&["a.png"])));
        assert_eq!(evidence.attached("W-10"), 2);
        assert_eq!(evidence.attachments[0].item, "W-01");
        evidence.detach("W-10", "a.png");
        assert_eq!(evidence.attached("W-10"), 1);
        assert_eq!(evidence.attached("W-01"), 1);
        let many = (0..MAX_ATTACHMENTS).map(|n| format!("{n}.png"));
        assert!(!evidence.attach("W-02", many));
        assert_eq!(evidence.attachments.len(), MAX_ATTACHMENTS);
    }

    #[test]
    fn the_request_carries_the_choices_and_hides_originals_unless_asked() {
        let mut evidence = Evidence::default();
        evidence.saw(10);
        evidence.asset_id = "  ".into();
        evidence.attach("W-10", paths(&["a.png"]));
        assert_eq!(
            evidence.request(20),
            json!({
                "assetId": null,
                "before": {"kind": "first"},
                "attachments": [{"item": "W-10", "path": "a.png"}],
                "sensitive": false,
                "checkedAt": 20,
            })
        );
        evidence.asset_id = " SRV-1 ".into();
        evidence.file = Some("r.json".into());
        evidence.chosen = Some(Before::File);
        let request = evidence.request(20);
        assert_eq!(request["assetId"], "SRV-1");
        assert_eq!(request["before"], json!({"kind": "file", "path": "r.json"}));
    }

    #[test]
    fn a_cancelled_save_says_nothing() {
        assert_eq!(ended(&Ok(json!({"state": "cancelled"}))), None);
        let saved = ended(&Ok(json!({
            "state": "saved", "path": "p", "files": 3, "sha256": "h", "sensitive": false
        })));
        assert!(matches!(saved, Some(Notice::Saved { files: 3, .. })));
        for answer in [
            Ok(json!({"state": "refused", "reason": "r", "item": "W-10", "before": false})),
            Ok(json!({"state": "failed", "error": "e"})),
            Err(json!("refused")),
        ] {
            assert!(matches!(ended(&answer), Some(Notice::Problems(_))));
        }
    }
}
