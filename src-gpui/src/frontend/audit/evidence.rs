//! Saving the evidence folder from the audit page: the dialog's choices, the
//! screenshots attached to items and how the last save ended. The host keeps
//! the reports and writes the folder (`audit_evidence`).
use super::super::dialogs::Modal;
use super::super::pages::date_time;
use super::super::*;
use super::AuditAction;
use goodgood_core::audit::evidence::MarkStyle;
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

/// A window of Windows the host photographed and keeps by its number.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Shot {
    id: u64,
    item: String,
    /// `audit.screen.place.<label>`.
    label: String,
    /// Shows names of accounts or shares: saved only with the original values.
    names: bool,
    /// Shows a part of a longer list.
    partial: bool,
}

/// The picture on view; its pixels are let go when another takes its place.
struct Viewed {
    id: u64,
    image: Arc<Image>,
    /// Height for a width of one.
    ratio: f32,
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
pub(in crate::frontend) struct Evidence {
    /// The `checkedAt` of the earliest check.
    first_checked: Option<i64>,
    asset_id: String,
    /// None until something else than the default is chosen.
    chosen: Option<Before>,
    file: Option<String>,
    sensitive: bool,
    logs: bool,
    /// None: the pictures do not say which computer they are of.
    mark: Option<MarkStyle>,
    attachments: Vec<Screenshot>,
    /// Those of the shown report only.
    shots: Vec<Shot>,
    /// Items without a picture, by reason.
    missed: Vec<(Vec<String>, String)>,
    /// Whether the windows were photographed for the shown report.
    captured: bool,
    viewed: Option<Viewed>,
    notice: Option<Notice>,
}

impl Default for Evidence {
    fn default() -> Self {
        Self {
            first_checked: None,
            asset_id: String::new(),
            chosen: None,
            file: None,
            sensitive: false,
            logs: true,
            mark: None,
            attachments: Vec::new(),
            shots: Vec::new(),
            missed: Vec::new(),
            captured: false,
            viewed: None,
            notice: None,
        }
    }
}

/// How the pictures say which computer they are of; kept, as a whole site is
/// checked alike.
const MARK_PREFERENCE: &str = "audit.evidenceMark";
const MARKS: [(Option<MarkStyle>, &str); 3] = [
    (Some(MarkStyle::TitleBar), "titleBar"),
    (Some(MarkStyle::Watermark), "watermark"),
    (None, "none"),
];

/// The width the title row needs for its buttons in every language.
const TITLE_ROOM: f32 = 1580.;

pub(super) fn narrow(window: &Window) -> bool {
    f32::from(window.viewport_size().width) < TITLE_ROOM
}

fn file_name(path: &str) -> String {
    std::path::Path::new(path).file_name().map_or_else(
        || path.to_owned(),
        |name| name.to_string_lossy().into_owned(),
    )
}

fn capture_status() -> String {
    let (done, total) = crate::commands::evidence::capture_progress().unwrap_or_default();
    tr!("auditPage.evidence.capturing", done = done, total = total)
}

/// From the header every PNG starts with.
fn height_to_width(png: &[u8]) -> Option<f32> {
    let number = |at: usize| Some(u32::from_be_bytes(png.get(at..at + 4)?.try_into().ok()?));
    let (width, height) = (number(16)?, number(20)?);
    (width > 0).then(|| height as f32 / width as f32)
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
        let chosen = self.attachments.iter().filter(|one| one.item == item);
        let shots = self.shots.iter().filter(|one| one.item == item);
        chosen.count() + shots.count()
    }

    /// The answer of `audit_capture`: in place of the pictures before. Nothing
    /// changes when the report was replaced meanwhile.
    fn photographed(&mut self, answer: &Value) {
        if !answer.is_object() {
            return;
        }
        self.captured = true;
        self.shots = values(&answer["shots"])
            .iter()
            .filter_map(|one| {
                Some(Shot {
                    id: one["id"].as_u64()?,
                    item: text(one, "item").to_owned(),
                    label: text(one, "label").to_owned(),
                    names: boolean(one, "names"),
                    partial: boolean(one, "partial"),
                })
            })
            .collect();
        self.shots.sort_by(|a, b| a.item.cmp(&b.item));
        self.missed = values(&answer["missed"])
            .iter()
            .map(|one| {
                let mut items: Vec<String> = values(&one["items"])
                    .iter()
                    .filter_map(|item| item.as_str().map(str::to_owned))
                    .collect();
                items.sort();
                (items, text(one, "reason").to_owned())
            })
            .collect();
    }

    /// The arguments of `audit_evidence` for the report checked at `present`.
    fn request(&self, present: i64) -> Value {
        let before = match self.before(present) {
            Before::None => json!({"kind": "none"}),
            Before::First => json!({"kind": "first"}),
            Before::File => json!({"kind": "file", "path": self.file}),
        };
        let asset_id = self.asset_id.trim();
        let chosen = self
            .attachments
            .iter()
            .map(|one| json!({"item": one.item, "path": one.path}));
        let shots = self
            .shots
            .iter()
            .filter(|one| self.sensitive || !one.names)
            .map(|one| json!({"shot": one.id}));
        let attachments: Vec<Value> = chosen.chain(shots).collect();
        json!({
            "assetId": (!asset_id.is_empty()).then_some(asset_id),
            "before": before,
            "attachments": attachments,
            "sensitive": self.sensitive,
            "logs": self.logs,
            "mark": self.mark,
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
    pub(super) fn audit_saving(&self) -> bool {
        self.pending
            .values()
            .any(|pending| pending.command == "audit_evidence")
    }

    fn audit_capturing(&self) -> bool {
        self.pending
            .values()
            .any(|pending| pending.command == "audit_capture")
    }

    /// Whether there is a finished report to save.
    pub(super) fn audit_can_save(&self) -> bool {
        self.audit_can_prepare() && !self.audit_changing()
    }

    /// Whether the dialog can be opened: also while its windows are
    /// photographed, to see how far that is and to stop it.
    fn audit_can_prepare(&self) -> bool {
        self.audit_report().is_some()
            && !self.audit_running()
            && !self.audit_saving()
            && (!self.audit_changing() || self.audit_capturing())
    }

    pub(super) fn audit_checked_at(&self) -> i64 {
        self.audit_report()
            .map_or(0, |report| number(report, "checkedAt") as i64)
    }

    pub(super) fn audit_evidence_open(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.audit_enabled() && self.audit_can_prepare() {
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
        self.audit.evidence.logs = true;
        self.audit.evidence.mark = self.prefs.get(MARK_PREFERENCE, Some(MarkStyle::default()));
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

    /// The dialog with the photographing under way. Another dialog stays; the
    /// page's banner shows it then.
    pub(super) fn audit_capture_opened(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.modal.is_none() {
            self.audit_evidence_open(window, cx);
        }
        self.audit_capture(window, cx);
    }

    fn audit_capture(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.audit_enabled() || !self.audit_can_save() {
            return;
        }
        self.audit_view_shot(None, window, cx);
        let args = json!({ "checkedAt": self.audit_checked_at() });
        self.request("audit_capture", args, Some("auditCapture"), window, cx);
        window.refresh();
        cx.notify();
    }

    /// Shows one photographed window in the dialog, or none, and lets go of the
    /// one before: a decoded picture takes megabytes.
    pub(in crate::frontend) fn audit_view_shot(
        &mut self,
        id: Option<u64>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(viewed) = self.audit.evidence.viewed.take() {
            let drawn = viewed.image.clone().get_render_image(window, cx);
            viewed.image.remove_asset(cx);
            if let Some(drawn) = drawn {
                cx.drop_image(drawn, Some(window));
            }
        }
        self.audit.evidence.viewed = id.and_then(|id| {
            let evidence = &self.audit.evidence;
            let png = crate::commands::evidence::view(id, evidence.mark, &evidence.asset_id)?;
            Some(Viewed {
                id,
                ratio: height_to_width(&png)?,
                image: Arc::new(Image::from_bytes(ImageFormat::Png, png)),
            })
        });
        window.refresh();
        cx.notify();
    }

    /// The photographed windows belong to the report before this one.
    pub(super) fn audit_drop_shots(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.audit_view_shot(None, window, cx);
        let evidence = &mut self.audit.evidence;
        evidence.shots.clear();
        evidence.missed.clear();
        evidence.captured = false;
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
            "audit_capture" => {
                if let Ok(answer) = result {
                    self.audit.evidence.photographed(&answer);
                }
            }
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
        let busy = !self.audit_can_prepare();
        let text = label("auditPage.evidence.button");
        let width = theme::text_width(&text, cx.theme().font_size, window, cx).ceil()
            + px(16. + 6. + 2. * 12. + 2. + 8.);
        let button = self
            .tool_button(
                "audit-evidence",
                text,
                Some("SaveFolderIcon"),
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
                Some("SaveFolderIcon"),
                Tone::Plain,
            )
            .inert_dimmed(!self.audit_can_prepare())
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
                    Some("AttachImageIcon"),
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
        let capturing = self.audit_capturing();
        let notice = self.audit.evidence.notice.as_ref();
        let mut lines = div().flex_1().min_w_0().flex().flex_col();
        let color = match notice {
            _ if capturing => {
                lines = lines.child(capture_status());
                p.accent
            }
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
        let busy = saving || capturing;
        let saved = !busy && matches!(notice, Some(Notice::Saved { .. }));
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
                .when(!busy, |d| {
                    let name = if saved {
                        "ResultGoodIcon"
                    } else {
                        "WarningIcon"
                    };
                    d.child(icon(name, color).size(px(16.)))
                })
                .child(lines)
                .when(capturing, |d| {
                    d.child(self.audit_stop_button("audit-capture-stop", cx))
                })
                .when(saved, |d| {
                    d.child(
                        self.btn_small(
                            "audit-evidence-open",
                            label("auditPage.evidence.openFolder"),
                            Some("OpenFolderIcon"),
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
                .when(!busy, |d| {
                    d.child(
                        self.btn_small(
                            "audit-evidence-dismiss",
                            label("common.close"),
                            Some("DismissIcon"),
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
            .child(self.dialog_title(modal.title.clone(), cx))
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
        body = body.child(self.audit_capture_row(id, cx));
        if evidence.attachments.is_empty() && evidence.shots.is_empty() && !self.audit_capturing() {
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
                            Some("TrashIcon"),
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
        for one in &evidence.shots {
            body = body.child(self.audit_shot_row(id, one, cx));
        }
        if !evidence.missed.is_empty() {
            let count: usize = evidence.missed.iter().map(|(items, _)| items.len()).sum();
            body = body.child(
                div()
                    .px(px(8.))
                    .text_size(theme::font(12.))
                    .text_color(p.muted)
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .child(tr!("auditPage.evidence.missed", count = count))
                    .children(evidence.missed.iter().map(|(items, reason)| {
                        div().child(tr!(
                            "auditPage.evidence.missedReason",
                            items = items.join(", "),
                            reason = reason
                        ))
                    })),
            );
        }
        body = body
            .child(heading("auditPage.evidence.mark"))
            .child(self.audit_mark_row(cx))
            .child(note(p.muted, "auditPage.evidence.markHint"));
        let sensitive = self.audit.evidence.sensitive;
        let logs = self.audit.evidence.logs;
        body = body
            // Of the files somebody chose: it is known which windows show names.
            .when(!self.audit.evidence.attachments.is_empty(), |d| {
                d.child(note(p.caution, "auditPage.evidence.screenshotNotice"))
            })
            .child(self.audit_check(
                "audit-evidence-logs",
                logs,
                label("auditPage.evidence.logs"),
                cx,
                |this| this.audit.evidence.logs = !this.audit.evidence.logs,
            ))
            .child(note(p.muted, "auditPage.evidence.logsHint"))
            .child(self.audit_check(
                "audit-evidence-sensitive",
                sensitive,
                label("auditPage.evidence.sensitive"),
                cx,
                |this| this.audit.evidence.sensitive = !this.audit.evidence.sensitive,
            ));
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
                            Some("SaveFolderIcon"),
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

    fn audit_stop_button(&self, id: impl Into<SharedString>, cx: &mut Context<Self>) -> Button {
        self.btn_small(
            id,
            label("auditPage.evidence.captureStop"),
            Some("StopIcon"),
            Tone::Plain,
        )
        .on_click(cx.listener(|this, _, window, cx| {
            this.act(
                Action::Invoke("audit_capture_stop".into(), json!({})),
                window,
                cx,
            )
        }))
    }

    /// The button that photographs the windows of all items, or how far it is.
    fn audit_capture_row(&self, id: u64, cx: &mut Context<Self>) -> Div {
        let p = self.palette;
        let row = div().px(px(8.)).flex().items_center().gap(px(10.));
        if self.audit_capturing() {
            return row
                .child(self.spinner(12., p.accent))
                .child(div().flex_1().min_w_0().child(capture_status()))
                .child(self.audit_stop_button(format!("modal-{id}-capture-stop"), cx));
        }
        let evidence = &self.audit.evidence;
        let status = if evidence.captured {
            tr!("auditPage.evidence.captured", count = evidence.shots.len())
        } else {
            label("auditPage.evidence.captureHint")
        };
        let elevated = self.audit_elevated();
        let ready = self.audit_can_save();
        let here = self
            .btn_small(
                format!("modal-{id}-capture"),
                label(if elevated {
                    "auditPage.evidence.capture"
                } else {
                    "auditPage.evidence.captureStandard"
                }),
                Some("CameraIcon"),
                Tone::Plain,
            )
            .flex_shrink_0()
            .inert_dimmed(!ready)
            .on_click(cx.listener(|this, _, window, cx| this.audit_capture(window, cx)));
        let hint = |text: String| {
            div()
                .min_w_0()
                .text_size(theme::font(12.))
                .text_color(p.muted)
                .child(text)
        };
        if elevated {
            return row.child(here).child(hint(status).flex_1());
        }
        let again = self
            .btn_small(
                format!("modal-{id}-capture-elevated"),
                label("auditPage.evidence.captureElevated"),
                Some("ShieldIcon"),
                Tone::Accent,
            )
            .flex_shrink_0()
            .inert_dimmed(!ready)
            .on_click(cx.listener(|this, _, window, cx| {
                this.act(Action::Audit(AuditAction::Elevate(true)), window, cx)
            }));
        div()
            .px(px(8.))
            .flex()
            .flex_col()
            .gap(px(6.))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap(px(8.))
                    .child(again)
                    .child(here),
            )
            .child(hint(status))
            .child(hint(label("auditPage.evidence.captureElevatedHint")))
    }

    /// One photographed window, with the picture below while it is on view.
    fn audit_shot_row(&self, id: u64, one: &Shot, cx: &mut Context<Self>) -> Div {
        let p = self.palette;
        let evidence = &self.audit.evidence;
        let shot = one.id;
        let viewed = evidence.viewed.as_ref().filter(|viewed| viewed.id == shot);
        let on = viewed.is_some();
        let place = label(&format!("audit.screen.place.{}", one.label));
        let left_out = one.names && !evidence.sensitive;
        let row = div()
            .flex()
            .items_center()
            .gap(px(10.))
            .px(px(8.))
            .child(div().flex_shrink_0().child(one.item.clone()))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(div().truncate().child(place))
                    .when(one.partial, |d| {
                        d.child(
                            div()
                                .text_size(theme::font(12.))
                                .text_color(p.muted)
                                .child(label("audit.evidence.screenPartial")),
                        )
                    })
                    .when(left_out, |d| {
                        d.child(
                            div()
                                .text_size(theme::font(12.))
                                .text_color(p.caution)
                                .child(label("auditPage.evidence.namesOff")),
                        )
                    }),
            )
            .child(
                self.btn_small(
                    format!("modal-{id}-view-{shot}"),
                    label(if on {
                        "auditPage.evidence.hide"
                    } else {
                        "auditPage.evidence.view"
                    }),
                    Some(if on { "EyeOffIcon" } else { "EyeIcon" }),
                    Tone::Plain,
                )
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.audit_view_shot((!on).then_some(shot), window, cx)
                })),
            )
            .child(
                self.btn_small(
                    format!("modal-{id}-drop-{shot}"),
                    label("auditPage.evidence.remove"),
                    Some("TrashIcon"),
                    Tone::Plain,
                )
                .on_click(cx.listener(move |this, _, window, cx| {
                    if on {
                        this.audit_view_shot(None, window, cx);
                    }
                    this.audit.evidence.shots.retain(|one| one.id != shot);
                    window.refresh();
                    cx.notify();
                })),
            );
        // The dialog's width without its padding and the row's.
        let width = EVIDENCE_WIDTH - 2. * 24. - 2. * 8.;
        div()
            .flex()
            .flex_col()
            .gap(px(6.))
            .child(row)
            .children(viewed.map(|viewed| {
                div().px(px(8.)).child(
                    img(viewed.image.clone())
                        .w(px(width))
                        .h(px(width * viewed.ratio)),
                )
            }))
    }

    /// One choice of the earlier result.
    fn audit_before_row(
        &self,
        before: Before,
        chosen: Before,
        name: String,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let id = match before {
            Before::None => "audit-before-none",
            Before::First => "audit-before-first",
            Before::File => "audit-before-file",
        };
        self.audit_radio(id, before == chosen, name)
            .w_full()
            .on_click(
                cx.listener(move |this, _, window, cx| {
                    this.audit_choose_before(before, window, cx)
                }),
            )
            .into_any_element()
    }

    /// How the pictures say which computer they are of.
    fn audit_mark_row(&self, cx: &mut Context<Self>) -> Div {
        let chosen = self.audit.evidence.mark;
        div()
            .flex()
            .flex_wrap()
            .gap_x(px(12.))
            .children(MARKS.map(|(mark, key)| {
                let id = SharedString::from(format!("audit-mark-{key}"));
                let name = label(&format!("auditPage.evidence.marks.{key}"));
                self.audit_radio(id, mark == chosen, name)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.prefs.set(MARK_PREFERENCE, mark);
                        this.audit.evidence.mark = mark;
                        // The picture on view is shown as it will be saved.
                        let viewed = this.audit.evidence.viewed.as_ref().map(|one| one.id);
                        this.audit_view_shot(viewed, window, cx);
                    }))
            }))
    }

    pub(super) fn audit_check(
        &self,
        id: &'static str,
        on: bool,
        name: String,
        cx: &mut Context<Self>,
        toggle: impl Fn(&mut Self) + 'static,
    ) -> Button {
        let p = self.palette;
        Button::new(id)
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
            .aria_toggled(if on { Toggled::True } else { Toggled::False })
            .accessibility_label(name.clone())
            .hover(move |s| s.bg(p.hover))
            .child(self.check_box(on, false))
            .child(div().flex_1().min_w_0().child(name))
            .on_click(cx.listener(move |this, _, window, cx| {
                toggle(this);
                window.refresh();
                cx.notify();
            }))
    }

    pub(super) fn audit_radio(&self, id: impl Into<ElementId>, on: bool, name: String) -> Button {
        let p = self.palette;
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
        Button::new(id)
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
    }
}

#[cfg(test)]
mod tests {
    // Named imports keep the glob-imported GPUI `test` macro out of scope.
    use goodgood_core::audit::evidence::MarkStyle;

    use super::{Before, Evidence, MAX_ATTACHMENTS, Notice, ended, height_to_width};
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
                "logs": true,
                "mark": null,
                "checkedAt": 20,
            })
        );
        evidence.asset_id = " SRV-1 ".into();
        evidence.file = Some("r.json".into());
        evidence.chosen = Some(Before::File);
        evidence.mark = Some(MarkStyle::Watermark);
        let request = evidence.request(20);
        assert_eq!(request["mark"], "watermark");
        assert_eq!(request["assetId"], "SRV-1");
        assert_eq!(request["before"], json!({"kind": "file", "path": "r.json"}));
    }

    #[test]
    fn photographs_replace_those_before_and_names_wait_for_the_original_values() {
        let mut evidence = Evidence::default();
        evidence.attach("W-10", paths(&["a.png"]));
        evidence.photographed(&json!({
            "shots": [
                {"id": 4, "item": "W-44", "label": "services", "names": false},
                {"id": 5, "item": "W-10", "label": "accounts", "names": true},
            ],
            "missed": [{"items": ["W-02", "W-01"], "reason": "r"}],
        }));
        assert_eq!(evidence.attached("W-10"), 2);
        assert_eq!(evidence.missed[0].0, ["W-01", "W-02"]);
        let sent = |evidence: &Evidence| evidence.request(10)["attachments"].clone();
        let file = json!({"item": "W-10", "path": "a.png"});
        assert_eq!(sent(&evidence), json!([file, {"shot": 4}]));
        evidence.sensitive = true;
        assert_eq!(sent(&evidence), json!([file, {"shot": 5}, {"shot": 4}]));
        // The report was replaced while they were taken.
        evidence.photographed(&json!(null));
        assert_eq!(evidence.shots.len(), 2);
        evidence.photographed(&json!({"shots": [], "missed": []}));
        assert!(evidence.shots.is_empty() && evidence.captured);
    }

    #[test]
    fn a_pictures_shape_is_read_from_its_header() {
        let shot = goodgood_core::audit::screens::Shot::sample("W-44", false);
        assert_eq!(height_to_width(shot.png()), Some(1.));
        assert_eq!(height_to_width(b"short"), None);
    }

    #[test]
    fn the_related_log_summary_is_included_by_default_and_can_be_left_out() {
        let mut evidence = Evidence::default();
        assert_eq!(evidence.request(10)["logs"], true);
        evidence.logs = false;
        assert_eq!(evidence.request(10)["logs"], false);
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
