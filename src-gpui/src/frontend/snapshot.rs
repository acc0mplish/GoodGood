//! System state snapshots: capture a baseline, compare the current state and
//! show only added, removed and changed entries. Items open their page with
//! the search filter set to the item.
use super::*;
use gpui_kit::component::dialog::Dialog;
use widgets::{ButtonExt, Tone};

const CATEGORIES: [&str; 4] = ["processes", "services", "startup", "ports"];
const ERROR_CODES: [&str; 9] = [
    "capture",
    "notReady",
    "io",
    "corrupt",
    "version",
    "tooLarge",
    "serialize",
    "noBaseline",
    "busy",
];

#[derive(Default)]
pub(in crate::frontend) struct Snapshots {
    pub baseline: Option<Value>,
    pub diff: Option<Value>,
    pub category: String,
    pub busy: bool,
    pub error: Option<String>,
    pub notice: Option<String>,
}

impl Snapshots {
    fn category(&self) -> &str {
        if CATEGORIES.contains(&self.category.as_str()) {
            &self.category
        } else {
            CATEGORIES[0]
        }
    }
}

fn error_code(error: &Value) -> String {
    if let Some(code) = error.as_str() {
        return code.to_owned();
    }
    for key in ["code", "kind"] {
        if let Some(code) = error.get(key).and_then(Value::as_str) {
            return code.to_owned();
        }
    }
    "failed".into()
}

fn error_text(error: &Value) -> String {
    let code = error_code(error);
    if ERROR_CODES.contains(&code.as_str()) {
        label(&format!("shell.snapshot.errors.{code}"))
    } else {
        label("shell.snapshot.errors.failed")
    }
}

fn localized_or(key: &str, fallback: &str) -> String {
    let text = label(key);
    if text == key {
        fallback.to_owned()
    } else {
        text
    }
}

/// Turns the stable comparison tokens into the interface's language.
fn localized_value(category: &str, value: &str) -> String {
    if category == "services" {
        let mut parts = value.split(" · ");
        if let (Some(kind), Some(state), Some(start)) = (parts.next(), parts.next(), parts.next()) {
            let kind_text = match kind {
                "service" => label("services.kind.service"),
                "kernelDriver" => label("services.kind.kernelDriver"),
                "fileSystemDriver" => label("services.kind.fileSystemDriver"),
                other => other.to_owned(),
            };
            let state_text = localized_or(&format!("services.state.{state}"), state);
            let start_text = if start.is_empty() {
                String::new()
            } else {
                localized_or(&format!("services.startType.{start}"), start)
            };
            return if start_text.is_empty() {
                format!("{kind_text} · {state_text}")
            } else {
                format!("{kind_text} · {state_text} · {start_text}")
            };
        }
    }
    if category == "startup" {
        let mut parts = value.split(" · ");
        if let (Some(location), Some(state)) = (parts.next(), parts.next()) {
            let location = localized_or(&format!("startup.location.{location}"), location);
            let state = match state {
                "enabled" => label("shell.snapshot.enabled"),
                "disabled" => label("shell.snapshot.disabled"),
                other => other.to_owned(),
            };
            return format!("{location} · {state}");
        }
    }
    value.to_owned()
}

/// The changes of one category from a diff reply, in the reply's order.
fn changes_for<'a>(diff: &'a Value, category: &str) -> Vec<&'a Value> {
    diff["changes"]
        .as_array()
        .map(|changes| {
            changes
                .iter()
                .filter(|change| text(change, "category") == category)
                .collect()
        })
        .unwrap_or_default()
}

fn category_count(diff: &Value, category: &str) -> usize {
    changes_for(diff, category).len()
}

fn kind_label(kind: &str) -> String {
    match kind {
        "added" | "removed" | "changed" => label(&format!("shell.snapshot.kinds.{kind}")),
        _ => kind.to_owned(),
    }
}

fn summary_lines(category: &str, change: &Value, p: Palette) -> Vec<AnyElement> {
    let before = change["before"]
        .as_str()
        .map(|value| localized_value(category, value));
    let after = change["after"]
        .as_str()
        .map(|value| localized_value(category, value));
    match (before, after) {
        (Some(before), Some(after)) => vec![
            div()
                .text_size(theme::font(11.))
                .text_color(p.muted)
                .child(format!("{before}  →  {after}"))
                .into_any_element(),
        ],
        (None, Some(after)) => vec![
            div()
                .text_size(theme::font(11.))
                .text_color(p.muted)
                .child(tr!("shell.snapshot.detail.after", value = after))
                .into_any_element(),
        ],
        (Some(before), None) => vec![
            div()
                .text_size(theme::font(11.))
                .text_color(p.muted)
                .child(tr!("shell.snapshot.detail.before", value = before))
                .into_any_element(),
        ],
        (None, None) => vec![],
    }
}

impl Desktop {
    pub(in crate::frontend) fn snapshot_capture_baseline(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.snapshots.busy {
            return;
        }
        self.snapshots.busy = true;
        self.snapshots.error = None;
        self.snapshots.notice = None;
        self.request(
            "capture_state_snapshot",
            json!({"purpose":"baseline"}),
            None,
            window,
            cx,
        );
        cx.notify();
    }

    pub(in crate::frontend) fn snapshot_compare(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.snapshots.busy {
            return;
        }
        if self.snapshots.baseline.is_none() {
            self.snapshots.error = Some(label("shell.snapshot.errors.noBaseline"));
            cx.notify();
            return;
        }
        self.snapshots.busy = true;
        self.snapshots.error = None;
        self.snapshots.notice = None;
        self.request(
            "capture_state_snapshot",
            json!({"purpose":"compare"}),
            None,
            window,
            cx,
        );
        cx.notify();
    }

    pub(in crate::frontend) fn snapshot_save(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.snapshots.busy {
            return;
        }
        let Some(baseline) = self.snapshots.baseline.clone() else {
            self.snapshots.error = Some(label("shell.snapshot.errors.noBaseline"));
            cx.notify();
            return;
        };
        self.snapshots.busy = true;
        self.snapshots.error = None;
        self.snapshots.notice = None;
        self.request(
            "save_state_snapshot",
            json!({"snapshot": baseline}),
            None,
            window,
            cx,
        );
        cx.notify();
    }

    pub(in crate::frontend) fn snapshot_load(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.snapshots.busy {
            return;
        }
        self.snapshots.busy = true;
        self.snapshots.error = None;
        self.snapshots.notice = None;
        self.request(
            "load_state_snapshot",
            json!({"path": null}),
            None,
            window,
            cx,
        );
        cx.notify();
    }

    pub(in crate::frontend) fn snapshot_captured(
        &mut self,
        args: &Value,
        result: Result<Value, Value>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match result {
            Ok(value) => {
                if args["purpose"].as_str() == Some("compare") {
                    let Some(baseline) = self.snapshots.baseline.clone() else {
                        self.snapshots.busy = false;
                        self.snapshots.error = Some(label("shell.snapshot.errors.noBaseline"));
                        cx.notify();
                        return;
                    };
                    self.request(
                        "compare_state_snapshots",
                        json!({"baseline": baseline, "current": value}),
                        None,
                        window,
                        cx,
                    );
                } else {
                    self.snapshots.baseline = Some(value);
                    self.snapshots.diff = None;
                    self.snapshots.busy = false;
                    self.snapshots.error = None;
                    self.snapshots.notice = Some(label("shell.snapshot.notices.baseline"));
                }
            }
            Err(error) => {
                self.snapshots.busy = false;
                self.snapshots.error = Some(error_text(&error));
            }
        }
        cx.notify();
    }

    pub(in crate::frontend) fn snapshot_compared(
        &mut self,
        result: Result<Value, Value>,
        cx: &mut Context<Self>,
    ) {
        self.snapshots.busy = false;
        match result {
            Ok(value) => {
                self.snapshots.diff = Some(value);
                self.snapshots.error = None;
                self.snapshots.notice = Some(label("shell.snapshot.notices.compared"));
            }
            Err(error) => {
                self.snapshots.error = Some(error_text(&error));
            }
        }
        cx.notify();
    }

    pub(in crate::frontend) fn snapshot_saved(
        &mut self,
        result: Result<Value, Value>,
        cx: &mut Context<Self>,
    ) {
        self.snapshots.busy = false;
        match result {
            Ok(value) if value.as_bool() == Some(true) => {
                self.snapshots.error = None;
                self.snapshots.notice = Some(label("shell.snapshot.notices.saved"));
            }
            Ok(_) => {}
            Err(error) => self.snapshots.error = Some(error_text(&error)),
        }
        cx.notify();
    }

    pub(in crate::frontend) fn snapshot_loaded(
        &mut self,
        result: Result<Value, Value>,
        cx: &mut Context<Self>,
    ) {
        self.snapshots.busy = false;
        match result {
            Ok(value) if value.is_null() => {}
            Ok(value) => {
                self.snapshots.baseline = Some(value);
                self.snapshots.diff = None;
                self.snapshots.error = None;
                self.snapshots.notice = Some(label("shell.snapshot.notices.loaded"));
            }
            Err(error) => self.snapshots.error = Some(error_text(&error)),
        }
        cx.notify();
    }

    fn snapshot_navigate(&mut self, change: &Value, window: &mut Window, cx: &mut Context<Self>) {
        let category = text(change, "category").to_owned();
        let target = text(change, "target").to_owned();
        let page = match category.as_str() {
            "processes" => "processes",
            "services" => "services",
            "startup" => "startup",
            "ports" => "network",
            _ => return,
        };
        self.close_overlay(window, cx);
        if page == "network" && self.network_view != "connections" {
            self.act(Action::NetworkView("connections".into()), window, cx);
        }
        self.act(Action::Show(page.into(), target), window, cx);
    }

    pub(in crate::frontend) fn snapshot_dialog(
        &mut self,
        dialog: Dialog,
        id: u64,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Dialog {
        let p = self.palette;
        let busy = self.snapshots.busy;
        let has_baseline = self.snapshots.baseline.is_some();
        let category = self.snapshots.category().to_owned();
        let changes = self
            .snapshots
            .diff
            .as_ref()
            .map(|diff| changes_for(diff, &category))
            .unwrap_or_default();
        let tabs = CATEGORIES
            .iter()
            .map(|cat| {
                let active = *cat == category;
                let count = self
                    .snapshots
                    .diff
                    .as_ref()
                    .map_or(0, |diff| category_count(diff, cat));
                div()
                    .id(SharedString::from(format!("snapshot-tab-{cat}")))
                    .role(Role::Button)
                    .aria_label(label(&format!("shell.snapshot.categories.{cat}")))
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .h(px(30.))
                    .px(px(10.))
                    .rounded(px(5.))
                    .when(active, |d| {
                        d.bg(p.accent.opacity(0.14)).text_color(p.accent)
                    })
                    .when(!active, |d| {
                        d.text_color(p.muted).hover(move |s| s.bg(p.hover))
                    })
                    .child(label(&format!("shell.snapshot.categories.{cat}")))
                    .when(self.snapshots.diff.is_some(), |d| {
                        d.child(
                            div()
                                .px(px(5.))
                                .rounded_full()
                                .bg(p.layer_strong)
                                .text_size(theme::font(11.))
                                .child(crate::regional::count(count as f64)),
                        )
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.snapshots.category = (*cat).to_owned();
                        cx.notify();
                    }))
                    .into_any_element()
            })
            .collect::<Vec<_>>();
        let rows = if self.snapshots.diff.is_none() {
            div()
                .flex()
                .items_center()
                .justify_center()
                .h(px(120.))
                .text_size(theme::font(13.))
                .text_color(p.muted)
                .child(label("shell.snapshot.diffHint"))
                .into_any_element()
        } else if changes.is_empty() {
            div()
                .flex()
                .items_center()
                .justify_center()
                .h(px(120.))
                .text_size(theme::font(13.))
                .text_color(p.muted)
                .child(label("shell.snapshot.empty"))
                .into_any_element()
        } else {
            div()
                .flex()
                .flex_col()
                .gap(px(2.))
                .children(changes.into_iter().enumerate().map(|(index, change)| {
                    let kind = text(change, "kind").to_owned();
                    let kind_color = match kind.as_str() {
                        "added" => p.good,
                        "removed" => p.danger,
                        _ => p.heat,
                    };
                    let change = change.clone();
                    div()
                        .id(("snapshot-row", index))
                        .role(Role::Button)
                        .aria_label(text(&change, "title").to_owned())
                        .flex()
                        .items_start()
                        .gap(px(10.))
                        .py(px(8.))
                        .px(px(10.))
                        .rounded(px(6.))
                        .hover(move |s| s.bg(p.hover))
                        .child(
                            div()
                                .flex_shrink_0()
                                .mt(px(1.))
                                .px(px(6.))
                                .py(px(2.))
                                .rounded(px(4.))
                                .bg(kind_color.opacity(0.16))
                                .text_color(kind_color)
                                .text_size(theme::font(11.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(kind_label(&kind)),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .gap(px(2.))
                                .child(
                                    div()
                                        .truncate()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .child(text(&change, "title").to_owned()),
                                )
                                .when(!text(&change, "detail").is_empty(), |d| {
                                    d.child(
                                        div()
                                            .truncate()
                                            .text_size(theme::font(11.))
                                            .text_color(p.muted)
                                            .child(text(&change, "detail").to_owned()),
                                    )
                                })
                                .children(summary_lines(&category, &change, p)),
                        )
                        .child(icon("ChevronRight", p.muted).size(px(14.)))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.snapshot_navigate(&change, window, cx);
                        }))
                        .into_any_element()
                }))
                .into_any_element()
        };
        let button = |this: &Self,
                      id: &'static str,
                      key: &'static str,
                      icon_name: &'static str,
                      tone: Tone,
                      enabled: bool,
                      cx: &mut Context<Self>,
                      action: fn(&mut Self, &mut Window, &mut Context<Self>)| {
            this.btn(id, label(key), Some(icon_name), tone)
                .inert(!enabled)
                .when(!enabled, |b| b.opacity(0.45))
                .on_click(cx.listener(move |this, _, window, cx| action(this, window, cx)))
                .into_any_element()
        };
        let toolbar = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(8.))
            .child(button(
                self,
                "snapshot-capture",
                "shell.snapshot.capture",
                "CameraIcon",
                Tone::Accent,
                !busy,
                cx,
                Self::snapshot_capture_baseline,
            ))
            .child(button(
                self,
                "snapshot-compare",
                "shell.snapshot.compare",
                "RefreshIcon",
                Tone::Plain,
                !busy && has_baseline,
                cx,
                Self::snapshot_compare,
            ))
            .child(button(
                self,
                "snapshot-save",
                "shell.snapshot.save",
                "SaveFolderIcon",
                Tone::Plain,
                !busy && has_baseline,
                cx,
                Self::snapshot_save,
            ))
            .child(button(
                self,
                "snapshot-load",
                "shell.snapshot.load",
                "OpenFolderIcon",
                Tone::Plain,
                !busy,
                cx,
                Self::snapshot_load,
            ));
        let status = div()
            .flex()
            .flex_col()
            .gap(px(4.))
            .text_size(theme::font(12.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .text_color(if has_baseline { p.good } else { p.muted })
                    .child(
                        icon(
                            if has_baseline {
                                "CheckIcon"
                            } else {
                                "InfoIcon"
                            },
                            if has_baseline { p.good } else { p.muted },
                        )
                        .size(px(13.)),
                    )
                    .child(label(if has_baseline {
                        "shell.snapshot.baselineReady"
                    } else {
                        "shell.snapshot.baselineMissing"
                    })),
            )
            .when_some(self.snapshots.error.clone(), |d, error| {
                d.child(div().text_color(p.danger).child(error))
            })
            .when_some(self.snapshots.notice.clone(), |d, notice| {
                d.child(div().text_color(p.accent).child(notice))
            });
        let content = div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .pt(px(20.))
            .px(px(22.))
            .pb(px(16.))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .child(self.dialog_title(label("shell.snapshot.title"), cx))
                    .child(
                        div()
                            .text_size(theme::font(12.))
                            .text_color(p.muted)
                            .child(label("shell.snapshot.desc")),
                    )
                    .child(
                        div()
                            .text_size(theme::font(11.))
                            .text_color(p.faint)
                            .child(label("shell.snapshot.privacy")),
                    ),
            )
            .child(toolbar)
            .child(status)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(4.))
                    .border_b_1()
                    .border_color(p.stroke)
                    .children(tabs),
            )
            .child(rows);
        dialog.child(self.dialog_body(id).child(content)).footer(
            self.measure(id, 1).child(
                self.dialog_footer().child(
                    self.btn(
                        format!("modal-{id}-close"),
                        label("common.close"),
                        None,
                        Tone::Plain,
                    )
                    .min_w(px(96.))
                    .track_focus(&self.primary_focus(id, cx))
                    .on_click(cx.listener(|this, _, window, cx| this.close_overlay(window, cx))),
                ),
            ),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::{category_count, changes_for, error_code, error_text, localized_value};
    use crate::frontend::theme::label;
    use serde_json::json;

    #[test]
    fn only_the_selected_category_is_listed() {
        let diff = json!({"changes": [
            {"kind": "added", "category": "processes", "title": "new.exe"},
            {"kind": "changed", "category": "services", "title": "Spooler"},
            {"kind": "removed", "category": "ports", "title": "TCP :80"},
            {"kind": "added", "category": "processes", "title": "other.exe"}
        ]});
        assert_eq!(changes_for(&diff, "processes").len(), 2);
        assert_eq!(category_count(&diff, "services"), 1);
        assert_eq!(category_count(&diff, "startup"), 0);
        assert!(changes_for(&json!({}), "processes").is_empty());
    }

    #[test]
    fn errors_are_told_by_their_code() {
        assert_eq!(error_code(&json!("io")), "io");
        assert_eq!(error_code(&json!({"kind": "accessDenied"})), "accessDenied");
        assert_eq!(
            error_text(&json!("corrupt")),
            label("shell.snapshot.errors.corrupt")
        );
        assert_eq!(
            error_text(&json!("custom")),
            label("shell.snapshot.errors.failed")
        );
    }

    #[test]
    fn known_tokens_are_shown_in_the_interface_language() {
        crate::catalog::register();
        assert_eq!(
            localized_value("services", "service · running · auto"),
            format!(
                "{} · {} · {}",
                label("services.kind.service"),
                label("services.state.running"),
                label("services.startType.auto")
            )
        );
        assert_eq!(
            localized_value("startup", "hkcuRun · enabled"),
            format!(
                "{} · {}",
                label("startup.location.hkcuRun"),
                label("shell.snapshot.enabled")
            )
        );
        assert_eq!(
            localized_value("ports", "listen · app.exe"),
            "listen · app.exe"
        );
    }
}
