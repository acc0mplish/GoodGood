//! Rendering of the environment variable and hosts editor dialogs.

use super::*;
use crate::frontend::dialogs::Modal;
use crate::frontend::editors::{EnvEditor, HostsEditor, editor_error_text, editor_issue_text};
use crate::frontend::widgets::{ButtonExt, Field, Tone};
use goodgood_core::editors::env::ValueKind;
use goodgood_core::editors::hosts::{self, Severity};
use gpui_kit::component::dialog::Dialog;
use gpui_kit::prelude::FluentBuilder as _;

impl Desktop {
    fn editor_issue_line(&self, code: &str, danger: bool) -> AnyElement {
        let p = self.palette;
        div()
            .text_size(theme::font(11.))
            .text_color(if danger { p.danger } else { p.caution })
            .child(editor_issue_text(code))
            .into_any_element()
    }

    fn editor_notice(&self, key: &str, danger: bool) -> AnyElement {
        let p = self.palette;
        let color = if danger { p.danger } else { p.caution };
        div()
            .px(px(10.))
            .py(px(8.))
            .rounded(px(5.))
            .border_1()
            .border_color(color.opacity(0.4))
            .bg(color.opacity(0.08))
            .text_size(theme::font(12.))
            .text_color(color)
            .child(label(key))
            .into_any_element()
    }

    fn editor_error_banner(&self, error: &Value) -> AnyElement {
        let p = self.palette;
        div()
            .px(px(10.))
            .py(px(8.))
            .rounded(px(5.))
            .border_1()
            .border_color(p.danger.opacity(0.4))
            .bg(p.danger.opacity(0.08))
            .text_size(theme::font(12.))
            .text_color(p.danger)
            .child(editor_error_text(error))
            .into_any_element()
    }

    fn editor_status_line(&self, status: &str) -> AnyElement {
        let p = self.palette;
        div()
            .text_size(theme::font(12.))
            .text_color(p.ink)
            .child(status.to_owned())
            .into_any_element()
    }

    fn env_editor_list(&self, state: &EnvEditor, id: u64, cx: &mut Context<Self>) -> AnyElement {
        let p = self.palette;
        let mut list = div()
            .id(("env-editor-list", id))
            .flex()
            .flex_col()
            .max_h(px(430.))
            .overflow_y_scroll()
            .rounded(px(6.))
            .border_1()
            .border_color(p.stroke)
            .bg(p.layer);
        if state.draft.is_empty() {
            list = list.child(
                div()
                    .px(px(10.))
                    .py(px(10.))
                    .text_size(theme::font(12.))
                    .text_color(p.muted)
                    .child(label("editors.env.listEmpty")),
            );
        }
        for (index, variable) in state.draft.iter().enumerate() {
            let selected = state.selected == Some(index);
            let has_error = state.issues.iter().any(|issue| issue.index == index);
            let is_path = EnvEditor::is_path(variable);
            let changed = match state.original_for(variable) {
                Some(original) => {
                    original.name != variable.name
                        || original.value != variable.value
                        || original.kind != variable.kind
                }
                None => true,
            };
            let name = if variable.name.is_empty() {
                label("editors.env.unnamed")
            } else {
                variable.name.clone()
            };
            let row = div()
                .id(SharedString::from(format!("env-editor-row-{id}-{index}")))
                .flex()
                .items_center()
                .gap(px(6.))
                .px(px(9.))
                .py(px(6.))
                .cursor_pointer()
                .when(selected, |row| row.bg(p.layer_strong))
                .when(!selected, |row| row.hover(move |style| style.bg(p.hover)))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.editor_env_select(index, window, cx);
                }))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_size(theme::font(12.))
                        .when(variable.name.is_empty(), |row| row.text_color(p.muted))
                        .child(name),
                )
                .when(is_path, |row| {
                    row.child(
                        div()
                            .flex_shrink_0()
                            .px(px(5.))
                            .py(px(1.))
                            .rounded(px(4.))
                            .bg(p.stroke_strong)
                            .text_size(theme::font(10.))
                            .text_color(p.muted)
                            .child("PATH"),
                    )
                })
                .when(changed && !has_error, |row| {
                    row.child(div().size(px(6.)).rounded_full().bg(p.accent))
                })
                .when(has_error, |row| {
                    row.child(theme::icon("WarningIcon", p.danger).size(px(13.)))
                });
            list = list.child(row);
        }
        list.into_any_element()
    }

    fn env_editor_detail(
        &self,
        state: &EnvEditor,
        id: u64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let p = self.palette;
        let Some(index) = state.selected else {
            return div()
                .flex_1()
                .min_w_0()
                .text_size(theme::font(12.))
                .text_color(p.muted)
                .child(label("editors.env.selectHint"))
                .into_any_element();
        };
        let Some(variable) = state.draft.get(index) else {
            return div().into_any_element();
        };
        let mut detail = div().flex_1().min_w(px(280.)).flex().flex_col().gap(px(8.));
        detail = detail.child(
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .font_weight(theme::LABEL_WEIGHT)
                        .child(label("editors.env.variable")),
                )
                .child(
                    self.btn_small(
                        format!("modal-{id}-env-delete"),
                        label("editors.env.delete"),
                        Some("TrashIcon"),
                        Tone::Plain,
                    )
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.editor_env_delete_variable(window, cx)
                    })),
                ),
        );
        if let Some(input) = self.forms.get("envName").cloned() {
            detail = detail.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .child(label("editors.env.name"))
                    .child(self.text_field(
                        &input,
                        widgets::input(&input),
                        Field::Boxed,
                        label("editors.env.namePlaceholder").into(),
                        true,
                        window,
                        cx,
                    )),
            );
        }
        let name_issues: Vec<String> = state
            .issues
            .iter()
            .filter(|issue| issue.index == index)
            .map(|issue| issue.code.clone())
            .collect();
        for code in &name_issues {
            detail = detail.child(self.editor_issue_line(code, true));
        }
        detail = detail.child(
            div()
                .flex()
                .items_center()
                .gap(px(6.))
                .child(
                    div()
                        .px(px(6.))
                        .py(px(2.))
                        .rounded(px(4.))
                        .bg(p.stroke_strong)
                        .text_size(theme::font(11.))
                        .text_color(p.muted)
                        .child(label(match variable.kind {
                            ValueKind::String => "editors.env.kind.string",
                            ValueKind::ExpandString => "editors.env.kind.expand",
                        })),
                )
                .child(
                    div()
                        .text_size(theme::font(11.))
                        .text_color(p.muted)
                        .child(label("editors.env.kind.note")),
                ),
        );
        if EnvEditor::is_path(variable) {
            if state.scope == "system" {
                detail = detail.child(self.editor_notice("editors.env.path.systemWarning", false));
            }
            detail = detail.child(label("editors.env.path.title")).child(
                div()
                    .text_size(theme::font(11.))
                    .text_color(p.muted)
                    .child(label("editors.env.path.hint")),
            );
            let entries = state.path_entries();
            let mut entries_box = div()
                .id(("env-path-list", id))
                .flex()
                .flex_col()
                .max_h(px(190.))
                .overflow_y_scroll()
                .rounded(px(6.))
                .border_1()
                .border_color(p.stroke)
                .bg(p.layer);
            if entries.is_empty() {
                entries_box = entries_box.child(
                    div()
                        .px(px(10.))
                        .py(px(8.))
                        .text_size(theme::font(12.))
                        .text_color(p.muted)
                        .child(label("editors.env.path.empty")),
                );
            }
            for (entry_index, entry) in entries.iter().enumerate() {
                let selected = state.path_selected == Some(entry_index);
                let has_issue = state
                    .path_issues
                    .iter()
                    .any(|finding| finding.index == entry_index);
                let shown = if entry.is_empty() {
                    label("editors.env.path.emptyEntry")
                } else {
                    entry.clone()
                };
                let row = div()
                    .id(SharedString::from(format!("env-path-{id}-{entry_index}")))
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .px(px(8.))
                    .py(px(4.))
                    .cursor_pointer()
                    .when(selected, |row| row.bg(p.layer_strong))
                    .when(!selected, |row| row.hover(move |style| style.bg(p.hover)))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.editor_path_select(entry_index, window, cx);
                    }))
                    .child(
                        div()
                            .w(px(22.))
                            .text_right()
                            .text_size(theme::font(10.))
                            .text_color(p.muted)
                            .child((entry_index + 1).to_string()),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(theme::font(12.))
                            .when(entry.is_empty(), |row| row.text_color(p.muted))
                            .child(shown),
                    )
                    .when(has_issue, |row| {
                        row.child(theme::icon("WarningIcon", p.caution).size(px(12.)))
                    });
                entries_box = entries_box.child(row);
            }
            detail = detail.child(entries_box);
            if let Some(input) = self.forms.get("pathEntry").cloned() {
                detail = detail.child(self.text_field(
                    &input,
                    widgets::input(&input),
                    Field::Boxed,
                    label("editors.env.path.entryPlaceholder").into(),
                    state.path_selected.is_some(),
                    window,
                    cx,
                ));
            }
            if let Some(entry_index) = state.path_selected {
                let codes: Vec<String> = state
                    .path_issues
                    .iter()
                    .filter(|finding| finding.index == entry_index)
                    .map(|finding| finding.code.clone())
                    .collect();
                for code in &codes {
                    detail = detail.child(self.editor_issue_line(code, false));
                }
            }
            detail = detail.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .child(
                        self.btn_small(
                            format!("modal-{id}-path-add"),
                            label("editors.env.path.add"),
                            Some("PlusIcon"),
                            Tone::Plain,
                        )
                        .on_click(
                            cx.listener(|this, _, window, cx| this.editor_path_add(window, cx)),
                        ),
                    )
                    .child(
                        self.btn_small(
                            format!("modal-{id}-path-remove"),
                            label("editors.env.path.remove"),
                            Some("MinusIcon"),
                            Tone::Plain,
                        )
                        .inert(state.path_selected.is_none())
                        .on_click(
                            cx.listener(|this, _, window, cx| this.editor_path_remove(window, cx)),
                        ),
                    ),
            );
        } else if let Some(input) = self.forms.get("envValue").cloned() {
            detail = detail.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .child(label("editors.env.value"))
                    .child(self.text_field(
                        &input,
                        widgets::input(&input),
                        Field::Boxed,
                        label("editors.env.valuePlaceholder").into(),
                        true,
                        window,
                        cx,
                    )),
            );
        }
        if let Some(original) = state.original_for(variable) {
            let changed = original.name != variable.name
                || original.value != variable.value
                || original.kind != variable.kind;
            detail = detail.child(
                div()
                    .mt(px(4.))
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .child(
                                div()
                                    .flex_1()
                                    .text_size(theme::font(11.))
                                    .text_color(p.muted)
                                    .child(label(if changed {
                                        "editors.env.original"
                                    } else {
                                        "editors.env.originalSame"
                                    })),
                            )
                            .child(
                                self.btn_small(
                                    format!("modal-{id}-env-revert"),
                                    label("editors.env.revert"),
                                    None,
                                    Tone::Plain,
                                )
                                .inert(!changed)
                                .on_click(cx.listener(
                                    |this, _, window, cx| {
                                        this.editor_env_revert_variable(window, cx)
                                    },
                                )),
                            ),
                    )
                    .when(changed, |column| {
                        column.child(
                            div()
                                .id("env-original-value")
                                .max_h(px(80.))
                                .overflow_y_scroll()
                                .rounded(px(4.))
                                .border_1()
                                .border_color(p.stroke)
                                .px(px(8.))
                                .py(px(6.))
                                .text_size(theme::font(11.))
                                .text_color(p.muted)
                                .child(original.value.clone()),
                        )
                    }),
            );
        } else {
            detail = detail.child(
                div()
                    .mt(px(4.))
                    .text_size(theme::font(11.))
                    .text_color(p.muted)
                    .child(label("editors.env.originalNone")),
            );
        }
        detail.into_any_element()
    }

    fn env_editor_head(&self, state: &EnvEditor, cx: &mut Context<Self>) -> AnyElement {
        let scope_button = |scope: &'static str, key: &'static str| {
            self.btn_small(
                format!("env-scope-{scope}"),
                label(key),
                None,
                if state.scope == scope {
                    Tone::Accent
                } else {
                    Tone::Plain
                },
            )
            .on_click(cx.listener(move |this, _, window, cx| {
                this.editor_env_scope_clicked(scope, window, cx)
            }))
            .into_any_element()
        };
        let count = state.draft.len().to_string();
        let changed = state.changed_count().to_string();
        div()
            .flex()
            .items_center()
            .gap(px(8.))
            .flex_wrap()
            .child(scope_button("user", "editors.env.scope.user"))
            .child(scope_button("system", "editors.env.scope.system"))
            .child(
                div()
                    .text_size(theme::font(12.))
                    .text_color(self.palette.muted)
                    .child(goodgood_core::i18n::format(
                        "editors.env.summary",
                        &[
                            ("count", &count as &dyn std::fmt::Display),
                            ("changed", &changed as &dyn std::fmt::Display),
                        ],
                    )),
            )
            .into_any_element()
    }

    fn env_editor_backups_body(&self, state: &EnvEditor, cx: &mut Context<Self>) -> AnyElement {
        let p = self.palette;
        if state.backups_loading {
            return div()
                .text_size(theme::font(12.))
                .text_color(p.muted)
                .child(label("editors.env.loadingBackups"))
                .into_any_element();
        }
        if state.backups.is_empty() {
            return div()
                .text_size(theme::font(12.))
                .text_color(p.muted)
                .child(label("editors.env.backup.empty"))
                .into_any_element();
        }
        let mut body = div().flex().flex_col().gap(px(8.));
        for entry in &state.backups {
            let file = text(entry, "file").to_owned();
            if file.is_empty() {
                continue;
            }
            let time = pages::date_time(number(entry, "createdAt"));
            let count = number(entry, "count").max(0.) as u64;
            let count_text = count.to_string();
            let summary = goodgood_core::i18n::format(
                "editors.env.backup.summary",
                &[
                    ("time", &time as &dyn std::fmt::Display),
                    ("count", &count_text as &dyn std::fmt::Display),
                ],
            );
            let row_file = file.clone();
            body = body.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .px(px(10.))
                    .py(px(7.))
                    .rounded(px(5.))
                    .border_1()
                    .border_color(p.stroke)
                    .bg(p.layer)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_size(theme::font(12.))
                            .child(summary),
                    )
                    .child(
                        self.btn_small(
                            format!("env-backup-view-{file}"),
                            label("editors.backup.view"),
                            None,
                            Tone::Plain,
                        )
                        .on_click(cx.listener(
                            move |this, _, window, cx| {
                                this.editor_env_preview_backup(row_file.clone(), window, cx)
                            },
                        )),
                    ),
            );
        }
        body.into_any_element()
    }

    fn env_editor_preview_body(&self, state: &EnvEditor, cx: &mut Context<Self>) -> AnyElement {
        let p = self.palette;
        if state.preview_loading {
            return div()
                .text_size(theme::font(12.))
                .text_color(p.muted)
                .child(label("editors.env.loadingBackup"))
                .into_any_element();
        }
        let Some(preview) = state.preview.as_ref() else {
            return div().into_any_element();
        };
        let file = text(preview, "file").to_owned();
        let time = pages::date_time(number(preview, "createdAt"));
        let variables = state.set_preview_variables();
        let mut list = div()
            .id("env-backup-preview-list")
            .flex()
            .flex_col()
            .max_h(px(360.))
            .overflow_y_scroll()
            .rounded(px(6.))
            .border_1()
            .border_color(p.stroke)
            .bg(p.layer);
        if variables.is_empty() {
            list = list.child(
                div()
                    .px(px(10.))
                    .py(px(8.))
                    .text_size(theme::font(12.))
                    .text_color(p.muted)
                    .child(label("editors.env.backup.emptyVariables")),
            );
        }
        for variable in &variables {
            list = list.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .px(px(10.))
                    .py(px(5.))
                    .child(
                        div()
                            .w(px(190.))
                            .flex_shrink_0()
                            .truncate()
                            .text_size(theme::font(12.))
                            .font_weight(theme::LABEL_WEIGHT)
                            .child(variable.name.clone()),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(theme::font(12.))
                            .text_color(p.muted)
                            .child(variable.value.clone()),
                    ),
            );
        }
        div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(
                        self.btn_small(
                            "env-backup-back",
                            label("editors.backup.back"),
                            None,
                            Tone::Plain,
                        )
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.editor_env_show_backups(window, cx)
                        })),
                    )
                    .child(
                        self.btn(
                            "env-backup-restore",
                            label("editors.env.backup.restore"),
                            None,
                            Tone::Accent,
                        )
                        .inert(state.busy)
                        .on_click(cx.listener(
                            move |this, _, window, cx| {
                                this.editor_env_ask_restore(file.clone(), window, cx)
                            },
                        )),
                    ),
            )
            .child(
                div()
                    .text_size(theme::font(12.))
                    .text_color(p.muted)
                    .child(time),
            )
            .child(list)
            .into_any_element()
    }

    pub(in crate::frontend) fn env_editor_dialog(
        &self,
        dialog: Dialog,
        modal: &Modal,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Dialog {
        let p = self.palette;
        let id = modal.id;
        let mut content = div()
            .flex()
            .flex_col()
            .gap(px(10.))
            .pt(px(20.))
            .px(px(22.))
            .pb(px(16.))
            .child(self.dialog_title(modal.title.clone(), cx));
        let Some(state) = self.ui.editors.env.as_ref() else {
            return dialog
                .child(self.dialog_body(id).child(content))
                .footer(self.measure(id, 1).child(self.dialog_footer()));
        };
        if state.view == "backups" || state.view == "preview" {
            if let Some(error) = state.error.as_ref() {
                content = content.child(self.editor_error_banner(error));
            }
            if state.view == "backups" {
                content = content.child(self.env_editor_backups_body(state, cx));
            } else {
                content = content.child(self.env_editor_preview_body(state, cx));
            }
            let footer = self.dialog_footer().child(
                self.btn(
                    format!("modal-{id}-editors-close"),
                    label("editors.env.close"),
                    None,
                    Tone::Plain,
                )
                .on_click(cx.listener(|this, _, window, cx| this.close_overlay(window, cx))),
            );
            return dialog
                .child(self.dialog_body(id).child(content))
                .footer(self.measure(id, 1).child(footer));
        }
        content = content
            .child(self.env_editor_head(state, cx))
            .when_some(state.error.as_ref(), |column, error| {
                column.child(self.editor_error_banner(error))
            })
            .when_some(state.status.clone(), |column, status| {
                column.child(self.editor_status_line(&status))
            })
            .when(state.blocking(), |column| {
                column.child(self.editor_notice("editors.env.blocked", true))
            });
        if state.loading && state.draft.is_empty() && state.original.is_empty() {
            content = content.child(
                div()
                    .text_size(theme::font(12.))
                    .text_color(p.muted)
                    .child(label("editors.env.loading")),
            );
        } else {
            let list_column = div()
                .w(px(260.))
                .flex_shrink_0()
                .flex()
                .flex_col()
                .gap(px(6.))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(
                            div()
                                .text_size(theme::font(12.))
                                .font_weight(theme::LABEL_WEIGHT)
                                .child(label("editors.env.variables")),
                        )
                        .child(
                            self.btn_small(
                                format!("modal-{id}-env-add"),
                                label("editors.env.add"),
                                Some("PlusIcon"),
                                Tone::Plain,
                            )
                            .on_click(cx.listener(
                                |this, _, window, cx| this.editor_env_add_variable(window, cx),
                            )),
                        ),
                )
                .child(self.env_editor_list(state, id, cx));
            let detail = self.env_editor_detail(state, id, window, cx);
            content = content.child(
                div()
                    .flex()
                    .items_start()
                    .gap(px(14.))
                    .child(list_column)
                    .child(detail),
            );
        }
        let footer = self
            .dialog_footer()
            .child(
                self.btn(
                    format!("modal-{id}-env-backups"),
                    label("editors.env.backups"),
                    None,
                    Tone::Plain,
                )
                .inert(state.busy)
                .on_click(
                    cx.listener(|this, _, window, cx| this.editor_env_show_backups(window, cx)),
                ),
            )
            .child(
                self.btn(
                    format!("modal-{id}-env-reset"),
                    label("editors.env.resetAll"),
                    None,
                    Tone::Plain,
                )
                .inert(state.busy || !state.dirty())
                .on_click(cx.listener(|this, _, window, cx| this.editor_env_reset(window, cx))),
            )
            .child(
                self.btn(
                    format!("modal-{id}-editors-close"),
                    label("editors.env.close"),
                    None,
                    Tone::Plain,
                )
                .on_click(cx.listener(|this, _, window, cx| this.close_overlay(window, cx))),
            )
            .child(
                self.btn(
                    format!("modal-{id}-env-save"),
                    label("editors.env.save"),
                    None,
                    Tone::Accent,
                )
                .min_w(px(96.))
                .inert(state.busy || state.blocking() || !state.dirty())
                .track_focus(&self.primary_focus(id, cx))
                .on_click(cx.listener(|this, _, window, cx| this.editor_env_save(window, cx))),
            );
        dialog
            .child(self.dialog_body(id).child(content))
            .footer(self.measure(id, 1).child(footer))
    }

    fn hosts_editor_edit_body(
        &self,
        state: &HostsEditor,
        id: u64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let p = self.palette;
        let mut body = div().flex().flex_col().gap(px(10.));
        body = body.child(
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .flex_wrap()
                .child(
                    div()
                        .flex_1()
                        .min_w(px(180.))
                        .truncate()
                        .text_size(theme::font(11.))
                        .text_color(p.muted)
                        .child(state.document.path.clone()),
                )
                .child(
                    div()
                        .px(px(6.))
                        .py(px(2.))
                        .rounded(px(4.))
                        .bg(p.stroke_strong)
                        .text_size(theme::font(11.))
                        .text_color(p.muted)
                        .child(label(if state.document.exists {
                            "editors.hosts.exists"
                        } else {
                            "editors.hosts.missing"
                        })),
                )
                .child(
                    div()
                        .text_size(theme::font(11.))
                        .text_color(p.muted)
                        .child(format!(
                            "{} {}",
                            label("editors.hosts.encoding"),
                            label(&format!(
                                "editors.hosts.encodingValue.{}",
                                state.document.encoding.key()
                            ))
                        )),
                )
                .child(
                    div()
                        .text_size(theme::font(11.))
                        .text_color(p.muted)
                        .child(format!(
                            "{} {}",
                            label("editors.hosts.lineEnding"),
                            label(&format!(
                                "editors.hosts.ending.{}",
                                match hosts::dominant_ending(&state.document.lines) {
                                    "\n" => "lf",
                                    "\r" => "cr",
                                    _ => "crlf",
                                }
                            ))
                        )),
                ),
        );
        body = body.child(
            div()
                .flex()
                .items_center()
                .gap(px(6.))
                .flex_wrap()
                .child(
                    self.btn_small(
                        format!("modal-{id}-hosts-reload"),
                        label("editors.hosts.reload"),
                        Some("RefreshIcon"),
                        Tone::Plain,
                    )
                    .inert(state.busy)
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.editor_hosts_reload_clicked(window, cx)
                    })),
                )
                .child(
                    self.btn_small(
                        format!("modal-{id}-hosts-add"),
                        label("editors.hosts.addLine"),
                        Some("PlusIcon"),
                        Tone::Plain,
                    )
                    .inert(state.busy)
                    .on_click(
                        cx.listener(|this, _, window, cx| this.editor_hosts_add_line(window, cx)),
                    ),
                )
                .child(
                    self.btn_small(
                        format!("modal-{id}-hosts-delete"),
                        label("editors.hosts.deleteLine"),
                        Some("MinusIcon"),
                        Tone::Plain,
                    )
                    .inert(state.busy || state.selected.is_none())
                    .on_click(
                        cx.listener(|this, _, window, cx| {
                            this.editor_hosts_delete_line(window, cx)
                        }),
                    ),
                )
                .child(
                    self.btn_small(
                        format!("modal-{id}-hosts-reset"),
                        label("editors.hosts.resetAll"),
                        None,
                        Tone::Plain,
                    )
                    .inert(state.busy || !state.dirty())
                    .on_click(
                        cx.listener(|this, _, window, cx| this.editor_hosts_reset(window, cx)),
                    ),
                ),
        );
        if state.conflict {
            body = body.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .px(px(10.))
                    .py(px(8.))
                    .rounded(px(5.))
                    .border_1()
                    .border_color(p.caution.opacity(0.4))
                    .bg(p.caution.opacity(0.08))
                    .child(
                        div()
                            .text_size(theme::font(12.))
                            .font_weight(theme::LABEL_WEIGHT)
                            .text_color(p.caution)
                            .child(label("editors.hosts.conflictTitle")),
                    )
                    .child(
                        div()
                            .text_size(theme::font(12.))
                            .text_color(p.muted)
                            .child(label("editors.hosts.conflictBody")),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .child(
                                self.btn_small(
                                    format!("modal-{id}-hosts-conflict-reload"),
                                    label("editors.hosts.reload"),
                                    None,
                                    Tone::Plain,
                                )
                                .on_click(cx.listener(
                                    |this, _, window, cx| {
                                        this.editor_hosts_reload_clicked(window, cx)
                                    },
                                )),
                            )
                            .child(
                                self.btn_small(
                                    format!("modal-{id}-hosts-overwrite"),
                                    label("editors.hosts.overwrite"),
                                    None,
                                    Tone::Accent,
                                )
                                .inert(state.busy)
                                .on_click(cx.listener(
                                    |this, _, window, cx| this.editor_hosts_save(true, window, cx),
                                )),
                            ),
                    ),
            );
        }
        body = body
            .when_some(state.error.as_ref(), |column, error| {
                column.child(self.editor_error_banner(error))
            })
            .when_some(state.status.clone(), |column, status| {
                column.child(self.editor_status_line(&status))
            });
        let has_errors = state
            .issues
            .iter()
            .any(|issue| issue.severity == Severity::Error);
        let has_warnings = state
            .issues
            .iter()
            .any(|issue| issue.severity == Severity::Warning);
        if has_errors {
            body = body.child(self.editor_notice("editors.hosts.errorsBlock", true));
        } else if has_warnings {
            body = body.child(self.editor_notice("editors.hosts.warningsOnly", false));
        }
        let mut lines_box = div()
            .id(("hosts-line-list", id))
            .flex()
            .flex_col()
            .max_h(px(280.))
            .overflow_y_scroll()
            .rounded(px(6.))
            .border_1()
            .border_color(p.stroke)
            .bg(p.layer);
        if state.document.lines.is_empty() {
            lines_box = lines_box.child(
                div()
                    .px(px(10.))
                    .py(px(10.))
                    .text_size(theme::font(12.))
                    .text_color(p.muted)
                    .child(label("editors.hosts.emptyFile")),
            );
        }
        for (index, line) in state.document.lines.iter().enumerate() {
            let selected = state.selected == Some(index);
            let error = state.line_has_error(index);
            let warning = state.line_has_warning(index) && !error;
            let shown = if line.text.is_empty() {
                label("editors.hosts.emptyLine")
            } else {
                line.text.clone()
            };
            let row = div()
                .id(SharedString::from(format!("hosts-line-{id}-{index}")))
                .flex()
                .items_center()
                .gap(px(8.))
                .px(px(8.))
                .py(px(4.))
                .cursor_pointer()
                .when(selected, |row| row.bg(p.layer_strong))
                .when(!selected, |row| row.hover(move |style| style.bg(p.hover)))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.editor_hosts_select(index, window, cx);
                }))
                .child(
                    div()
                        .w(px(36.))
                        .flex_shrink_0()
                        .text_right()
                        .text_size(theme::font(11.))
                        .text_color(p.muted)
                        .child((index + 1).to_string()),
                )
                .child(
                    div()
                        .w(px(14.))
                        .flex_shrink_0()
                        .flex()
                        .items_center()
                        .when(error, |cell| {
                            cell.child(theme::icon("CriticalIcon", p.danger).size(px(12.)))
                        })
                        .when(warning, |cell| {
                            cell.child(theme::icon("WarningIcon", p.caution).size(px(12.)))
                        }),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_size(theme::font(12.))
                        .when(error, |row| row.text_color(p.danger))
                        .when(warning, |row| row.text_color(p.caution))
                        .when(line.text.is_empty(), |row| row.text_color(p.muted))
                        .child(shown),
                );
            lines_box = lines_box.child(row);
        }
        body = body.child(lines_box);
        if let Some(index) = state.selected {
            let number = index + 1;
            body = body.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .child(
                        div()
                            .text_size(theme::font(12.))
                            .child(tr!("editors.hosts.line", number = number)),
                    )
                    .when_some(self.forms.get("hostsLine").cloned(), |column, input| {
                        column.child(self.text_field(
                            &input,
                            widgets::input(&input),
                            Field::Boxed,
                            label("editors.hosts.linePlaceholder").into(),
                            true,
                            window,
                            cx,
                        ))
                    }),
            );
            let issues = state.issues_for(index);
            for issue in issues {
                let danger = issue.severity == Severity::Error;
                body = body.child(self.editor_issue_line(&issue.code, danger));
            }
        } else {
            body = body.child(
                div()
                    .text_size(theme::font(12.))
                    .text_color(p.muted)
                    .child(label("editors.hosts.selectHint")),
            );
        }
        body = body.child(
            div()
                .text_size(theme::font(11.))
                .text_color(p.muted)
                .child(label("editors.hosts.dnsNote")),
        );
        body.into_any_element()
    }

    fn hosts_editor_backups_body(&self, state: &HostsEditor, cx: &mut Context<Self>) -> AnyElement {
        let p = self.palette;
        if state.backups_loading {
            return div()
                .text_size(theme::font(12.))
                .text_color(p.muted)
                .child(label("editors.hosts.loadingBackups"))
                .into_any_element();
        }
        if state.backups.is_empty() {
            return div()
                .text_size(theme::font(12.))
                .text_color(p.muted)
                .child(label("editors.hosts.backup.empty"))
                .into_any_element();
        }
        let mut body = div().flex().flex_col().gap(px(8.));
        for entry in &state.backups {
            let file = text(entry, "file").to_owned();
            if file.is_empty() {
                continue;
            }
            let time = pages::date_time(number(entry, "createdAt"));
            let existed = boolean(entry, "existed");
            let lines = number(entry, "lines").max(0.) as u64;
            let size = number(entry, "size").max(0.) as u64;
            let summary = if existed {
                let lines = lines.to_string();
                let size = size.to_string();
                goodgood_core::i18n::format(
                    "editors.hosts.backup.summary",
                    &[
                        ("time", &time as &dyn std::fmt::Display),
                        ("count", &lines as &dyn std::fmt::Display),
                        ("size", &size as &dyn std::fmt::Display),
                    ],
                )
            } else {
                format!("{} · {}", time, label("editors.hosts.backup.missingFile"))
            };
            let row_file = file.clone();
            body = body.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .px(px(10.))
                    .py(px(7.))
                    .rounded(px(5.))
                    .border_1()
                    .border_color(p.stroke)
                    .bg(p.layer)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_size(theme::font(12.))
                            .child(summary),
                    )
                    .child(
                        self.btn_small(
                            format!("hosts-backup-view-{file}"),
                            label("editors.backup.view"),
                            None,
                            Tone::Plain,
                        )
                        .on_click(cx.listener(
                            move |this, _, window, cx| {
                                this.editor_hosts_preview_backup(row_file.clone(), window, cx)
                            },
                        )),
                    ),
            );
        }
        body.into_any_element()
    }

    fn hosts_editor_preview_body(&self, state: &HostsEditor, cx: &mut Context<Self>) -> AnyElement {
        let p = self.palette;
        if state.preview_loading {
            return div()
                .text_size(theme::font(12.))
                .text_color(p.muted)
                .child(label("editors.hosts.loadingBackup"))
                .into_any_element();
        }
        let Some(preview) = state.preview.as_ref() else {
            return div().into_any_element();
        };
        let file = text(preview, "file").to_owned();
        let existed = boolean(preview, "existed");
        let time = pages::date_time(number(preview, "createdAt"));
        let mut body = div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(
                        self.btn_small(
                            "hosts-backup-back",
                            label("editors.backup.back"),
                            None,
                            Tone::Plain,
                        )
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.editor_hosts_show_backups(window, cx)
                        })),
                    )
                    .child(
                        self.btn(
                            "hosts-backup-restore",
                            label("editors.hosts.backup.restore"),
                            None,
                            Tone::Accent,
                        )
                        .inert(state.busy)
                        .on_click(cx.listener(
                            move |this, _, window, cx| {
                                this.editor_hosts_ask_restore(file.clone(), window, cx)
                            },
                        )),
                    ),
            )
            .child(
                div()
                    .text_size(theme::font(12.))
                    .text_color(p.muted)
                    .child(time),
            );
        if !existed {
            body = body.child(
                div()
                    .text_size(theme::font(12.))
                    .text_color(p.caution)
                    .child(label("editors.hosts.backup.missingText")),
            );
            return body.into_any_element();
        }
        let lines = state.preview_lines().unwrap_or_default();
        let mut list = div()
            .id("hosts-backup-preview-lines")
            .flex()
            .flex_col()
            .max_h(px(320.))
            .overflow_y_scroll()
            .rounded(px(6.))
            .border_1()
            .border_color(p.stroke)
            .bg(p.layer);
        for (index, line) in lines.iter().enumerate() {
            list = list.child(
                div()
                    .flex()
                    .items_start()
                    .gap(px(8.))
                    .px(px(8.))
                    .py(px(2.))
                    .child(
                        div()
                            .w(px(36.))
                            .flex_shrink_0()
                            .text_right()
                            .text_size(theme::font(11.))
                            .text_color(p.muted)
                            .child((index + 1).to_string()),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_size(theme::font(12.))
                            .child(line.clone()),
                    ),
            );
        }
        body.child(list).into_any_element()
    }

    pub(in crate::frontend) fn hosts_editor_dialog(
        &self,
        dialog: Dialog,
        modal: &Modal,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Dialog {
        let id = modal.id;
        let mut content = div()
            .flex()
            .flex_col()
            .gap(px(10.))
            .pt(px(20.))
            .px(px(22.))
            .pb(px(16.))
            .child(self.dialog_title(modal.title.clone(), cx));
        let p = self.palette;
        let Some(state) = self.ui.editors.hosts.as_ref() else {
            return dialog
                .child(self.dialog_body(id).child(content))
                .footer(self.measure(id, 1).child(self.dialog_footer()));
        };
        if state.view == "backups" || state.view == "preview" {
            if let Some(error) = state.error.as_ref() {
                content = content.child(self.editor_error_banner(error));
            }
            if state.view == "backups" {
                content = content.child(self.hosts_editor_backups_body(state, cx));
            } else {
                content = content.child(self.hosts_editor_preview_body(state, cx));
            }
            let footer = self.dialog_footer().child(
                self.btn(
                    format!("modal-{id}-editors-close"),
                    label("editors.hosts.close"),
                    None,
                    Tone::Plain,
                )
                .on_click(cx.listener(|this, _, window, cx| this.close_overlay(window, cx))),
            );
            return dialog
                .child(self.dialog_body(id).child(content))
                .footer(self.measure(id, 1).child(footer));
        }
        if state.loading && state.document.path.is_empty() && state.document.lines.is_empty() {
            content = content.child(
                div()
                    .text_size(theme::font(12.))
                    .text_color(p.muted)
                    .child(label("editors.hosts.loading")),
            );
        } else {
            content = content.child(self.hosts_editor_edit_body(state, id, window, cx));
        }
        let footer = self
            .dialog_footer()
            .child(
                self.btn(
                    format!("modal-{id}-hosts-backups"),
                    label("editors.hosts.backups"),
                    None,
                    Tone::Plain,
                )
                .inert(state.busy)
                .on_click(
                    cx.listener(|this, _, window, cx| this.editor_hosts_show_backups(window, cx)),
                ),
            )
            .child(
                self.btn(
                    format!("modal-{id}-editors-close"),
                    label("editors.hosts.close"),
                    None,
                    Tone::Plain,
                )
                .on_click(cx.listener(|this, _, window, cx| this.close_overlay(window, cx))),
            )
            .child(
                self.btn(
                    format!("modal-{id}-hosts-save"),
                    label("editors.hosts.save"),
                    None,
                    Tone::Accent,
                )
                .min_w(px(96.))
                .inert(state.busy || state.blocking() || state.conflict)
                .track_focus(&self.primary_focus(id, cx))
                .on_click(
                    cx.listener(|this, _, window, cx| this.editor_hosts_save(false, window, cx)),
                ),
            );
        dialog
            .child(self.dialog_body(id).child(content))
            .footer(self.measure(id, 1).child(footer))
    }
}
