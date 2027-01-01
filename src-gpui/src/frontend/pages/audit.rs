//! The security audit page's views: the states before and during a run, the
//! overview, the items table with its filters and the selected item's details.
use super::super::audit::{
    AREAS, AUDIT_CHECKS_PREF, AUDIT_OUTPUTS_PREF, AUDIT_REMEDIES_PREF, AuditAction, EXCEPTION_FORM,
    FilterKind, Filters, SEVERITIES, STATUSES, Stats, area_icon, finding, first_to_fix, grade_icon,
    severity_icon, status_look,
};
#[cfg(feature = "remediation")]
use super::super::audit::{RemedyOffer, remedy_state};
use super::*;
use goodgood_core::audit::{Summary, catalog};
use goodgood_core::event_log::related;
use gpui_kit::component::dialog::Dialog;
use gpui_kit::component::scroll::ScrollableElement;
use widgets::{ButtonExt, Field, Tone};

/// Below this content width the overview's table leaves out the current value
/// and the criterion.
const WIDE_TABLE: f32 = 1000.;
/// The details pane's least width.
const PANE_MIN: f32 = 240.;
const PANE_SHARE: f32 = 0.32;

/// A catalog text, if the catalog has it.
fn known(key: &str) -> Option<String> {
    let text = label(key);
    (text != key).then_some(text)
}

/// A result as a rounded label: its icon in its colour beside its name.
fn status_pill(status: &str, p: &Palette) -> Div {
    let (name, color) = status_look(status, p);
    div()
        .flex()
        .flex_shrink_0()
        .items_center()
        .gap(px(4.))
        .px(px(7.))
        .border_1()
        .border_color(color.opacity(0.35))
        .bg(color.opacity(0.12))
        .rounded_full()
        .whitespace_nowrap()
        .child(icon(name, color).size(px(13.)))
        .child(status_name(status))
}

/// A text with a muted icon before it; the text is cut where it does not fit.
fn with_icon(name: &str, color: Hsla, text: String) -> Div {
    div()
        .flex()
        .items_center()
        .gap(px(6.))
        .min_w_0()
        .child(icon(name, color).size(px(14.)).flex_shrink_0())
        .child(div().min_w_0().truncate().child(text))
}

/// An icon on a rounded square tinted with its colour.
fn icon_tile(name: &str, color: Hsla, side: f32) -> Div {
    div()
        .size(px(side))
        .flex_shrink_0()
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(side / 4.))
        .bg(color.opacity(0.14))
        .child(icon(name, color).size(px((side * 0.55).round())))
}

fn status_name(status: &str) -> String {
    label(&format!("audit.status.{status}"))
}

fn percent(summary: &Summary) -> Option<String> {
    summary
        .compliance()
        .map(|value| crate::regional::number!("{value:.1}"))
}

/// A fact's value as text; a setting that does not exist says so.
fn fact_value(value: &Value) -> String {
    match value {
        Value::Null => label("audit.unset"),
        Value::Bool(true) => label("auditPage.yes"),
        Value::Bool(false) => label("auditPage.no"),
        Value::Number(number) => number
            .as_i64()
            .map_or_else(|| number.to_string(), |n| theme::count(n as f64)),
        Value::String(text) => text.clone(),
        Value::Array(list) if list.is_empty() => label("auditPage.none"),
        Value::Array(list) => list.iter().map(fact_value).collect::<Vec<_>>().join(", "),
        Value::Object(_) => String::new(),
    }
}

/// Whether a fact has something to hide: a sensitive value that is there.
fn hides(fact: &Value) -> bool {
    boolean(fact, "sensitive")
        && match &fact["value"] {
            Value::Null => false,
            Value::Array(list) => !list.is_empty(),
            _ => true,
        }
}

/// A fact as "label: value"; a sensitive value only when asked for, a list of
/// them with its length.
fn fact_line(fact: &Value, revealed: bool) -> String {
    let key = text(fact, "key");
    let value = match &fact["value"] {
        Value::Array(list) if hides(fact) && !revealed => {
            format!("{} ({})", label("auditPage.hidden"), list.len())
        }
        _ if hides(fact) && !revealed => label("auditPage.hidden"),
        value => fact_value(value),
    };
    format!("{}: {value}", label(&format!("audit.fact.{key}")))
}

impl Desktop {
    pub(in crate::frontend) fn audit_pane_width(&self, window: &Window) -> f32 {
        let side = if self.nav_top {
            0.
        } else {
            self.side_nav_width()
        };
        let content = f32::from(window.viewport_size().width) - side;
        (content * PANE_SHARE).clamp(PANE_MIN, f32::from(theme::dimension("detailsWidth")))
    }

    pub(in crate::frontend) fn audit_view(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if self.audit_report().is_none() {
            return self.audit_start(cx);
        }
        let (rows, stats) = self.audit_summary();
        let banner = self.audit_banner(&stats, cx);
        let body = if self.audit.items {
            self.audit_items(rows.len(), window, cx)
        } else {
            self.audit_overview(&rows, &stats, window, cx)
        };
        let page = div()
            .size_full()
            .min_h_0()
            .flex()
            .flex_col()
            .gap(px(8.))
            .children(banner)
            .children(self.audit_evidence_banner(cx));
        #[cfg(feature = "remediation")]
        let page = page.children(self.audit_change_banner(cx));
        let mut buttons = div().ml_auto().flex().gap(px(8.));
        if let Some(save) = self.audit_save_footer(window, cx) {
            buttons = buttons.child(save);
        }
        #[cfg(feature = "remediation")]
        let buttons = buttons.child(self.audit_rollback_button(cx));
        let footer = self.audit_footer(rows.len()).child(buttons);
        page.child(body).child(footer).into_any_element()
    }

    /// Before the first report: what the check does, or that it is running.
    fn audit_start(&self, cx: &mut Context<Self>) -> AnyElement {
        let p = self.palette;
        let running = self.audit_running();
        let elevated = self.audit_elevated();
        let (start, tone) = if elevated {
            ("auditPage.start", Tone::Accent)
        } else {
            ("auditPage.startStandard", Tone::Plain)
        };
        let column = div()
            .flex()
            .flex_col()
            .items_center()
            .gap(px(12.))
            .max_w(px(520.))
            .text_center()
            .child(icon_tile("ShieldCheckIcon", p.accent, 64.));
        let column = if running {
            column
                .child(self.spinner(20., p.accent))
                .child(label("auditPage.running"))
        } else {
            column
                .child(
                    div()
                        .text_size(theme::font(16.))
                        .font_weight(theme::LABEL_WEIGHT)
                        .child(label("auditPage.intro.title")),
                )
                .child(
                    div()
                        .text_color(p.muted)
                        .child(label("auditPage.intro.body")),
                )
                .when(self.audit.failed, |d| {
                    d.child(div().text_color(p.danger).child(label("auditPage.failed")))
                })
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .justify_center()
                        .gap(px(8.))
                        .when(!elevated, |d| {
                            d.child(self.audit_elevate_button("audit-start-elevated", cx))
                        })
                        .child(
                            self.btn("audit-start", label(start), Some("CheckAgainIcon"), tone)
                                .inert_dimmed(self.audit_changing())
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.act(Action::Audit(AuditAction::Run), window, cx)
                                })),
                        ),
                )
        };
        div()
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .px(px(24.))
            .child(column)
            .into_any_element()
    }

    /// Checks with administrator rights, after the Windows prompt.
    fn audit_elevate_button(&self, id: &'static str, cx: &mut Context<Self>) -> Button {
        let text = label("auditPage.elevate.check");
        self.btn(id, text, Some("ShieldIcon"), Tone::Accent)
            .flex_shrink_0()
            .inert_dimmed(self.audit_changing() || self.audit_running())
            .on_click(cx.listener(|this, _, window, cx| {
                this.act(Action::Audit(AuditAction::Elevate(false)), window, cx)
            }))
    }

    /// What a standard start could not read, and a failed run.
    fn audit_banner(&self, stats: &Stats, cx: &mut Context<Self>) -> Option<AnyElement> {
        let p = self.palette;
        let report = self.audit_report()?;
        let unread = stats.all.unreadable;
        let message = if self.audit.failed {
            label("auditPage.failed")
        } else if !boolean(report, "elevated") && (unread > 0 || stats.partial > 0) {
            tr!(
                "auditPage.standardUser",
                unreadable = unread,
                partial = stats.partial
            )
        } else {
            return None;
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
                .border_color(p.caution.opacity(0.5))
                .rounded(px(6.))
                .bg(p.caution.opacity(0.08))
                .child(icon("WarningIcon", p.caution).size(px(16.)))
                .child(div().flex_1().min_w_0().child(message))
                .when(!self.audit_elevated(), |d| {
                    d.child(self.audit_elevate_button("audit-elevate", cx))
                })
                .into_any_element(),
        )
    }

    fn audit_footer(&self, total: usize) -> Div {
        let p = self.palette;
        let Some(report) = self.audit_report() else {
            return div();
        };
        let scope = if text(report, "profile") == "server" {
            tr!("auditPage.footer.server", count = total)
        } else {
            tr!("auditPage.footer.pc", count = total)
        };
        let checked = tr!(
            "auditPage.footer.checkedAt",
            time = date_time(number(report, "checkedAt"))
        );
        let privilege = label(if boolean(report, "elevated") {
            "auditPage.footer.elevated"
        } else {
            "auditPage.footer.standard"
        });
        div()
            .flex_shrink_0()
            .px(px(16.))
            .flex()
            .flex_wrap()
            .gap_x(px(20.))
            .text_size(theme::font(12.))
            .text_color(p.muted)
            .child(scope)
            .child(checked)
            .child(privilege)
            .when(self.audit_running(), |d| {
                d.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .child(self.spinner(10., p.accent))
                        .child(label("auditPage.running")),
                )
            })
    }

    fn audit_card(&self) -> Div {
        div()
            .border_1()
            .border_color(self.palette.stroke)
            .rounded(px(8.))
            .bg(self.palette.layer)
    }

    fn audit_overview(
        &self,
        rows: &[Value],
        stats: &Stats,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let p = self.palette;
        let scroll = scrollbar::keyed_handle("audit-overview");
        let side = if self.nav_top {
            0.
        } else {
            self.side_nav_width()
        };
        let wide = f32::from(window.viewport_size().width) - side >= WIDE_TABLE;
        div()
            .flex_1()
            .min_h_0()
            .child(
                div()
                    .id("audit-overview")
                    .size_full()
                    .overflow_y_scroll()
                    .track_scroll(&scroll)
                    .pl(px(12.))
                    .pr(px(12.))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(12.))
                            .child(
                                div()
                                    .flex()
                                    .flex_wrap()
                                    .items_stretch()
                                    .gap(px(12.))
                                    .child(self.audit_figures(stats))
                                    .child(self.audit_history_card(stats, window, cx)),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_wrap()
                                    .items_stretch()
                                    .gap(px(12.))
                                    .child(self.audit_areas(stats, cx))
                                    .child(self.audit_severities(stats, cx)),
                            )
                            .child(self.audit_first(rows, wide, cx)),
                    )
                    .child(scrollbar::scrollbar(
                        "audit-overview-scrollbar",
                        &scroll,
                        p.dark,
                    )),
            )
            .into_any_element()
    }

    /// Recent checks, remedy actions and saved report folders, kept locally.
    fn audit_history_card(
        &self,
        stats: &Stats,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let p = self.palette;
        let report = self.audit_report();
        let checks = self.audit_records(AUDIT_CHECKS_PREF);
        let remedies = self.audit_records(AUDIT_REMEDIES_PREF);
        let outputs = self.audit_records(AUDIT_OUTPUTS_PREF);
        let line = |text: String| {
            div()
                .min_w_0()
                .truncate()
                .text_size(theme::font(12.))
                .text_color(p.ink)
                .child(text)
        };
        let mut card = self
            .audit_card()
            .flex()
            .flex_col()
            .gap(px(6.))
            .px(px(14.))
            .py(px(12.))
            .min_w(px(320.))
            .w(px(380.))
            .flex_shrink_0()
            .child(
                div()
                    .text_size(theme::font(13.))
                    .font_weight(theme::LABEL_WEIGHT)
                    .text_color(p.ink)
                    .child(label("auditPage.history.cardTitle")),
            );
        if let Some(report) = report {
            let standard = text(report, "standard").to_owned();
            let profile = label(&format!("audit.report.profile.{}", text(report, "profile")));
            card = card.child(line(tr!(
                "auditPage.history.basis",
                standard = standard,
                profile = profile,
                total = stats.all.total
            )));
            let privilege = label(if boolean(report, "elevated") {
                "auditPage.history.privilegeElevated"
            } else {
                "auditPage.history.privilegeStandard"
            });
            card = card.child(line(tr!(
                "auditPage.history.lastCheck",
                time = date_time(number(report, "checkedAt")),
                privilege = privilege
            )));
            let current = stats.all.compliance();
            let previous = checks
                .iter()
                .skip(1)
                .find_map(|record| record["compliance"].as_f64().map(|value| (record, value)));
            match (previous, current) {
                (Some((record, before)), Some(after)) => {
                    let delta = after - before;
                    let arrow = if delta > 0. {
                        "▲"
                    } else if delta < 0. {
                        "▼"
                    } else {
                        "–"
                    };
                    let delta_text = if delta > 0. {
                        format!("+{delta:.1}%p {arrow}")
                    } else {
                        format!("{delta:.1}%p {arrow}")
                    };
                    card = card.child(line(tr!(
                        "auditPage.history.comparison",
                        time = date_time(number(record, "checkedAt")),
                        before = format!("{before:.1}"),
                        after = format!("{after:.1}"),
                        delta = delta_text
                    )));
                }
                _ => card = card.child(line(label("auditPage.history.comparisonNoPrev"))),
            }
        } else if checks.is_empty() && remedies.is_empty() && outputs.is_empty() {
            card = card.child(line(label("auditPage.history.empty")));
        }
        let mut buttons = div().flex().flex_wrap().gap(px(6.)).pt(px(2.));
        if report.is_some() {
            buttons = buttons.child(
                self.btn_small(
                    "audit-history-save",
                    label("auditPage.report.buttonSave"),
                    Some("SaveFolderIcon"),
                    Tone::Plain,
                )
                .inert_dimmed(!self.audit_can_prepare())
                .on_click(cx.listener(|this, _, window, cx| {
                    this.act(Action::Audit(AuditAction::Report), window, cx)
                })),
            );
        }
        #[cfg(feature = "remediation")]
        {
            buttons = buttons.child(self.audit_rollback_button(cx));
        }
        buttons = buttons.child(
            self.btn_small(
                "audit-history-open",
                label("auditPage.history.open"),
                Some("HistoryIcon"),
                Tone::Plain,
            )
            .on_click(cx.listener(|this, _, window, cx| {
                this.open_dialog("auditHistory", json!({}), window, cx)
            })),
        );
        card = card.child(buttons);
        let _ = window;
        card.into_any_element()
    }

    /// The full local audit history: checks, remedies and saved reports.
    pub(in crate::frontend) fn audit_history_dialog(
        &mut self,
        dialog: Dialog,
        id: u64,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Dialog {
        let p = self.palette;
        let checks = self.audit_records(AUDIT_CHECKS_PREF);
        let remedies = self.audit_records(AUDIT_REMEDIES_PREF);
        let outputs = self.audit_records(AUDIT_OUTPUTS_PREF);
        let line = |text: String| {
            div()
                .min_w_0()
                .truncate()
                .text_size(theme::font(12.))
                .text_color(p.ink)
                .child(text)
        };
        let heading = |key: &str| {
            div()
                .pt(px(8.))
                .pb(px(2.))
                .text_size(theme::font(12.))
                .font_weight(theme::LABEL_WEIGHT)
                .text_color(p.muted)
                .child(label(key))
        };
        let mut list = div().flex().flex_col().gap(px(2.));
        let mut any = false;
        if !checks.is_empty() {
            any = true;
            list = list.child(heading("auditPage.history.checks"));
            for record in &checks {
                let checked = number(record, "checkedAt");
                let at = if checked > 0. {
                    checked
                } else {
                    number(record, "at")
                };
                let compliance = record["compliance"]
                    .as_f64()
                    .map(|value| format!("{value:.1}"))
                    .unwrap_or_else(|| "-".to_owned());
                list = list.child(line(tr!(
                    "auditPage.history.checkEntry",
                    time = date_time(at),
                    compliance = compliance,
                    vulnerable = record["vulnerable"].as_u64().unwrap_or(0),
                    total = record["total"].as_u64().unwrap_or(0)
                )));
            }
        }
        if !remedies.is_empty() {
            any = true;
            list = list.child(heading("auditPage.history.remedies"));
            for record in &remedies {
                let time = date_time(number(record, "at"));
                let count = record["count"].as_u64().unwrap_or(0);
                let text = if boolean(record, "applied") {
                    tr!(
                        "auditPage.history.remedyApplied",
                        time = time,
                        count = count
                    )
                } else {
                    tr!(
                        "auditPage.history.remedyRollback",
                        time = time,
                        count = count
                    )
                };
                list = list.child(line(text));
            }
        }
        if !outputs.is_empty() {
            any = true;
            list = list.child(heading("auditPage.history.outputs"));
            for record in &outputs {
                let formats = record["formats"]
                    .as_array()
                    .map(|items| {
                        items
                            .iter()
                            .filter_map(Value::as_str)
                            .collect::<Vec<_>>()
                            .join(", ")
                    })
                    .unwrap_or_default();
                let formats = if formats.is_empty() {
                    "-".to_owned()
                } else {
                    formats
                };
                list = list.child(line(tr!(
                    "auditPage.history.outputLine",
                    time = date_time(number(record, "at")),
                    formats = formats,
                    path = text(record, "path")
                )));
            }
        }
        if !any {
            list = list.child(
                div()
                    .py(px(40.))
                    .flex()
                    .justify_center()
                    .text_size(theme::font(13.))
                    .text_color(p.muted)
                    .child(label("auditPage.history.empty")),
            );
        }
        let body = div()
            .flex()
            .flex_col()
            .gap(px(10.))
            .pt(px(20.))
            .px(px(22.))
            .pb(px(16.))
            .child(self.dialog_title(label("auditPage.history.dialogTitle"), cx))
            .child(
                div()
                    .text_size(theme::font(12.))
                    .text_color(p.muted)
                    .child(label("auditPage.history.dialogDesc")),
            )
            .child(
                div()
                    .id(("audit-history-list", id))
                    .max_h(px(420.))
                    .overflow_y_scrollbar()
                    .child(list),
            );
        dialog.child(self.dialog_body(id).child(body)).footer(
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

    /// The four figures over the overview, a card each.
    fn audit_figures(&self, stats: &Stats) -> Div {
        let p = self.palette;
        let applicable = stats.all.total - stats.all.not_applicable;
        let high = |key: &str| {
            stats
                .severities
                .iter()
                .find(|(severity, _)| *severity == key)
                .map_or(0, |(_, summary)| summary.vulnerable)
        };
        let cell =
            |name: &str, color: Hsla, title: String, figure: String, unit: String, note: String| {
                self.audit_card()
                    .flex_1()
                    .min_w(px(200.))
                    .px(px(16.))
                    .py(px(12.))
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(8.))
                            .child(div().min_w_0().text_color(p.muted).child(title))
                            .child(icon_tile(name, color, 28.)),
                    )
                    .child(
                        div()
                            .flex()
                            .items_baseline()
                            .gap(px(4.))
                            .child(
                                div()
                                    .text_size(theme::font(30.))
                                    .font_weight(theme::LABEL_WEIGHT)
                                    .child(figure),
                            )
                            .child(div().text_color(p.muted).child(unit)),
                    )
                    .child(
                        div()
                            .text_size(theme::font(12.))
                            .text_color(p.muted)
                            .child(note),
                    )
            };
        let count = |n: usize| theme::count(n as f64);
        div()
            .flex()
            .flex_wrap()
            .flex_1()
            .min_w(px(720.))
            .gap(px(12.))
            .child(cell(
                "ShieldCheckIcon",
                p.good,
                label("auditPage.figure.compliance"),
                percent(&stats.all).unwrap_or_else(|| label("format.missing")),
                "%".into(),
                tr!(
                    "auditPage.figure.complianceNote",
                    total = applicable,
                    good = stats.all.good
                ),
            ))
            .child(cell(
                "ShieldAlertIcon",
                p.danger,
                status_name("vulnerable"),
                count(stats.all.vulnerable),
                String::new(),
                tr!(
                    "auditPage.figure.severityNote",
                    high = high(SEVERITIES[0]),
                    medium = high(SEVERITIES[1]),
                    low = high(SEVERITIES[2])
                ),
            ))
            .child(cell(
                "ReviewIcon",
                p.caution,
                label("auditPage.figure.check"),
                count(stats.all.manual + stats.all.unreadable),
                String::new(),
                tr!(
                    "auditPage.figure.checkNote",
                    manual = stats.all.manual,
                    unreadable = stats.all.unreadable
                ),
            ))
            .child(cell(
                "RemedyIcon",
                p.accent,
                label(if cfg!(feature = "remediation") {
                    "auditPage.figure.remediable"
                } else {
                    "auditPage.figure.planned"
                }),
                count(stats.auto + stats.approve),
                tr!(
                    "auditPage.figure.ofVulnerable",
                    count = stats.all.vulnerable
                ),
                tr!(
                    "auditPage.figure.plannedNote",
                    auto = stats.auto,
                    approve = stats.approve,
                    guide = stats.guide
                ),
            ))
    }

    /// One stacked bar with its name and counts; pressing it lists its items.
    fn audit_bar(
        &self,
        id: SharedString,
        glyph: &str,
        name: String,
        summary: &Summary,
        filters: Filters,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let p = self.palette;
        let mut counts = div()
            .flex()
            .flex_wrap()
            .justify_end()
            .gap_x(px(12.))
            .text_color(p.muted);
        for (status, value) in [
            ("good", summary.good),
            ("vulnerable", summary.vulnerable),
            ("manual", summary.manual),
            ("unreadable", summary.unreadable),
            ("notApplicable", summary.not_applicable),
        ] {
            // The first three always; the others only when there are any.
            if value == 0 && matches!(status, "unreadable" | "notApplicable") {
                continue;
            }
            counts = counts.child(
                div()
                    .whitespace_nowrap()
                    .when(status == "vulnerable" && value > 0, |d| {
                        d.text_color(p.ink).font_weight(theme::LABEL_WEIGHT)
                    })
                    .child(format!("{} {value}", status_name(status))),
            );
        }
        let mut bar = div().flex().w_full().h(px(8.)).gap(px(2.));
        // The legend's marks: unreadable is hollow there too.
        for (color, value) in [
            (Some(p.good), summary.good),
            (Some(p.danger), summary.vulnerable),
            (Some(p.caution), summary.manual),
            (None, summary.unreadable),
            (Some(p.faint), summary.not_applicable),
        ] {
            if value > 0 {
                bar = bar.child(
                    div()
                        .flex_grow(value as f32)
                        .flex_basis(px(0.))
                        .min_w(px(3.))
                        .h_full()
                        .rounded(px(2.))
                        .map(|d| match color {
                            Some(color) => d.bg(color),
                            None => d.border_1().border_color(p.muted),
                        }),
                );
            }
        }
        let hover = p.hover;
        Button::new(id)
            .w_full()
            .flex()
            .flex_col()
            .items_stretch()
            .gap(px(5.))
            .px(px(8.))
            .py(px(5.))
            .rounded(px(4.))
            .line_height(theme::line_height())
            .hover(move |s| s.bg(hover))
            .accessibility_label(name.clone())
            .child(
                div()
                    .flex()
                    .justify_between()
                    .items_start()
                    .gap(px(12.))
                    .child(with_icon(glyph, p.muted, name).flex_shrink_0())
                    .child(
                        div()
                            .flex()
                            .justify_end()
                            .gap(px(12.))
                            .min_w_0()
                            .child(counts)
                            .child(
                                div().whitespace_nowrap().child(
                                    percent(summary)
                                        .map(|value| format!("{value}%"))
                                        .unwrap_or_else(|| label("format.missing")),
                                ),
                            ),
                    ),
            )
            .child(bar)
            .on_click(cx.listener(move |this, _, window, cx| {
                this.act(Action::Audit(AuditAction::Narrow(filters)), window, cx)
            }))
            .into_any_element()
    }

    fn audit_areas(&self, stats: &Stats, cx: &mut Context<Self>) -> Div {
        let p = self.palette;
        let legend = div()
            .flex()
            .flex_wrap()
            .justify_end()
            .gap_x(px(10.))
            .text_size(theme::font(12.))
            .text_color(p.muted)
            .children(
                [
                    "good",
                    "vulnerable",
                    "manual",
                    "unreadable",
                    "notApplicable",
                ]
                .map(|status| {
                    let (name, color) = status_look(status, &p);
                    div()
                        .flex()
                        .items_center()
                        .gap(px(4.))
                        .child(icon(name, color).size(px(13.)))
                        .child(status_name(status))
                }),
            );
        let mut card = self
            .audit_card()
            .flex_grow(3.)
            .flex_basis(px(0.))
            .min_w(px(440.))
            .p(px(12.))
            .flex()
            .flex_col()
            .gap(px(4.))
            .child(
                div()
                    .px(px(8.))
                    .flex()
                    .flex_wrap()
                    .justify_between()
                    .items_center()
                    .gap(px(8.))
                    .child(
                        div()
                            .font_weight(theme::LABEL_WEIGHT)
                            .child(label("auditPage.byArea")),
                    )
                    .child(legend),
            );
        for (area, summary) in &stats.areas {
            card = card.child(self.audit_bar(
                SharedString::from(format!("audit-area-{area}")),
                area_icon(area),
                label(&format!("audit.area.{area}")),
                summary,
                Filters {
                    area,
                    ..Filters::default()
                },
                cx,
            ));
        }
        card
    }

    fn audit_severities(&self, stats: &Stats, cx: &mut Context<Self>) -> Div {
        let p = self.palette;
        let mut card = self
            .audit_card()
            .flex_grow(2.)
            .flex_basis(px(0.))
            .min_w(px(360.))
            .p(px(12.))
            .flex()
            .flex_col()
            .gap(px(4.))
            .child(
                div()
                    .px(px(8.))
                    .font_weight(theme::LABEL_WEIGHT)
                    .child(label("auditPage.bySeverity")),
            );
        for (severity, summary) in &stats.severities {
            card = card.child(self.audit_bar(
                SharedString::from(format!("audit-severity-{severity}")),
                severity_icon(severity),
                tr!(
                    "auditPage.severityRow",
                    severity = label(&format!("audit.severity.{severity}"))
                ),
                summary,
                Filters {
                    severity,
                    ..Filters::default()
                },
                cx,
            ));
        }
        card.child(
            div()
                .px(px(8.))
                .pt(px(8.))
                .text_size(theme::font(12.))
                .text_color(p.muted)
                .child(label("auditPage.formula"))
                .child(label("auditPage.formulaNote")),
        )
    }

    /// The vulnerable items, the most severe first.
    fn audit_first(&self, rows: &[Value], wide: bool, cx: &mut Context<Self>) -> Div {
        let p = self.palette;
        let report = self.data.get("audit");
        let columns = |id: AnyElement,
                       title: AnyElement,
                       severity: AnyElement,
                       area: AnyElement,
                       current: AnyElement,
                       criterion: AnyElement,
                       grade: AnyElement,
                       status: AnyElement| {
            let fixed = |width: f32| div().w(px(width)).flex_shrink_0().min_w_0().truncate();
            let share = |grow: f32| {
                div()
                    .flex_grow(grow)
                    .flex_basis(px(0.))
                    .min_w_0()
                    .truncate()
            };
            div()
                .flex()
                .items_center()
                .gap(px(12.))
                .w_full()
                .px(px(12.))
                // A button's own line is as tall as the font: descenders would
                // be cut where a cell truncates.
                .line_height(theme::line_height())
                .child(fixed(56.).child(id))
                .child(share(2.).child(title))
                .child(fixed(80.).child(severity))
                .child(fixed(124.).child(area))
                .when(wide, |d| {
                    d.child(share(1.4).child(current))
                        .child(share(1.4).child(criterion))
                })
                .child(fixed(126.).child(grade))
                .child(fixed(112.).child(status))
        };
        let text_cell = |value: String| value.into_any_element();
        let header = |key: &str| text_cell(label(key));
        let head = columns(
            header("auditPage.column.id"),
            header("auditPage.column.title"),
            header("auditPage.column.severity"),
            header("auditPage.column.area"),
            header("auditPage.column.current"),
            header("auditPage.column.criterion"),
            header("auditPage.column.grade"),
            header("auditPage.column.status"),
        )
        .py(px(6.))
        .text_color(p.muted)
        .border_b_1()
        .border_color(p.stroke);
        let all = Button::new("audit-all")
            .flex()
            .items_center()
            .gap(px(4.))
            .px(px(6.))
            .rounded(px(4.))
            .text_color(p.accent)
            .hover(move |s| s.bg(p.hover))
            .child(tr!("auditPage.showAll", count = rows.len()))
            .child(icon("ArrowRightIcon", p.accent).size(px(14.)))
            .on_click(cx.listener(|this, _, window, cx| {
                this.act(
                    Action::Audit(AuditAction::Narrow(Filters::default())),
                    window,
                    cx,
                )
            }));
        let mut card = self
            .audit_card()
            .mb(px(4.))
            .pb(px(4.))
            .flex()
            .flex_col()
            .child(
                div()
                    .px(px(12.))
                    .py(px(10.))
                    .flex()
                    .justify_between()
                    .items_center()
                    .child(
                        div()
                            .font_weight(theme::LABEL_WEIGHT)
                            .child(label("auditPage.firstToFix")),
                    )
                    .child(all),
            );
        let vulnerable = first_to_fix(rows);
        if vulnerable.is_empty() {
            return card.child(
                div()
                    .px(px(12.))
                    .py(px(10.))
                    .text_color(p.muted)
                    .child(label("auditPage.noVulnerable")),
            );
        }
        card = card.child(head);
        for row in vulnerable {
            let id = text(row, "id").to_owned();
            let current = report
                .and_then(|report| finding(report, &id))
                .map(|finding| {
                    values(&finding["facts"])
                        .iter()
                        .take(2)
                        .map(|fact| fact_line(fact, false))
                        .collect::<Vec<_>>()
                        .join(" · ")
                })
                .unwrap_or_default();
            let criterion = known(&format!("audit.items.{id}.criterion")).unwrap_or_default();
            let severity = text(row, "severityKey");
            let area = text(row, "areaKey");
            let grade = text(row, "gradeKey");
            let line = columns(
                text_cell(id.clone()),
                text_cell(text(row, "title").to_owned()),
                with_icon(
                    severity_icon(severity),
                    p.ink,
                    label(&format!("audit.severity.{severity}")),
                )
                .into_any_element(),
                with_icon(
                    area_icon(area),
                    p.muted,
                    label(&format!("audit.area.{area}")),
                )
                .text_color(p.muted)
                .into_any_element(),
                text_cell(current),
                div()
                    .text_color(p.muted)
                    .child(criterion)
                    .into_any_element(),
                with_icon(
                    grade_icon(grade),
                    p.muted,
                    label(&format!("audit.grade.{grade}")),
                )
                .into_any_element(),
                div()
                    .flex()
                    .child(status_pill("vulnerable", &p))
                    .into_any_element(),
            );
            let hover = p.hover;
            let item = id.clone();
            card = card.child(
                Button::new(SharedString::from(format!("audit-first-{id}")))
                    .w_full()
                    .h(px(32.) + theme::text_growth(13., 1.4))
                    .flex()
                    .items_center()
                    .hover(move |s| s.bg(hover))
                    .accessibility_label(format!("{id} {}", text(row, "title")))
                    .child(line)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.act(Action::Audit(AuditAction::Item(item.clone())), window, cx)
                    })),
            );
        }
        card
    }

    /// One of the three filters over the items table.
    fn audit_filter(
        &self,
        id: &'static str,
        kind: FilterKind,
        chosen: &'static str,
        choices: &[&'static str],
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (title, prefix) = match kind {
            FilterKind::Status => ("auditPage.filter.status", "audit.status"),
            FilterKind::Area => ("auditPage.filter.area", "audit.area"),
            FilterKind::Severity => ("auditPage.filter.severity", "audit.severity"),
        };
        let name = |choice: &str| {
            if choice == "all" {
                label("auditPage.filter.all")
            } else {
                label(&format!("{prefix}.{choice}"))
            }
        };
        let items = std::iter::once("all")
            .chain(choices.iter().copied())
            .map(|choice| {
                MenuItem::new(
                    name(choice),
                    Action::Audit(AuditAction::Filter(kind, choice)),
                )
                .checked(choice == chosen)
            })
            .collect();
        let text = tr!(
            "auditPage.filter.button",
            name = label(title),
            value = name(chosen)
        );
        self.drop_down(id, text, items, cx)
    }

    fn audit_items(
        &mut self,
        total: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let p = self.palette;
        let filters = self.audit.filters;
        let count = tr!(
            "auditPage.itemCount",
            shown = self.rows.len(),
            total = total
        );
        let head = div()
            .flex_shrink_0()
            .px(px(12.))
            .py(px(8.))
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(8.))
            .border_b_1()
            .border_color(p.stroke)
            .child(
                self.btn_small(
                    "audit-back",
                    label("auditPage.view.back"),
                    Some("DashboardIcon"),
                    Tone::Plain,
                )
                .on_click(cx.listener(|this, _, window, cx| {
                    this.act(Action::Audit(AuditAction::View(false)), window, cx)
                })),
            )
            .child(div().font_weight(theme::LABEL_WEIGHT).child(count))
            .child(div().flex_1())
            .child(self.audit_filter(
                "audit-filter-status",
                FilterKind::Status,
                filters.status,
                &STATUSES,
                cx,
            ))
            .child(self.audit_filter(
                "audit-filter-area",
                FilterKind::Area,
                filters.area,
                &AREAS,
                cx,
            ))
            .child(self.audit_filter(
                "audit-filter-severity",
                FilterKind::Severity,
                filters.severity,
                &SEVERITIES,
                cx,
            ));
        let table = self.table_view(window, cx);
        if let Some(id) = self.audit.scroll_to.take()
            && let Some(index) = self.rows.iter().position(|row| row.key == id)
            && let Some(table) = &self.table
        {
            table.update(cx, |state, cx| state.scroll_to_row(index, cx));
        }
        self.audit_exception_sync(window, cx);
        let width = self.audit_pane_width(window);
        let details = self.audit_details(window, cx);
        self.audit_card()
            .flex_1()
            .min_h_0()
            .mx(px(12.))
            .flex()
            .flex_col()
            .overflow_hidden()
            .child(head)
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .min_h_0()
                            .flex()
                            .flex_col()
                            .child(div().flex_1().min_h_0().child(table)),
                    )
                    .child(
                        div()
                            .w(px(width))
                            .flex_shrink_0()
                            .h_full()
                            .min_h_0()
                            .border_l_1()
                            .border_color(p.stroke)
                            .child(details),
                    ),
            )
            .into_any_element()
    }

    /// Everything about the selected item.
    fn audit_details(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let p = self.palette;
        // Only a row the list shows: a filtered-out selection leaves the hint.
        let selected = self
            .selected
            .get("audit")
            .filter(|key| self.rows.iter().any(|row| &row.key == *key));
        let found = selected.and_then(|id| {
            let item = catalog::find(id)?;
            let report = self.audit_report()?;
            Some((item, finding(report, id)?))
        });
        let Some((item, found)) = found else {
            return div()
                .size_full()
                .p(px(16.))
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(10.))
                .text_center()
                .text_color(p.muted)
                .child(icon_tile("PointerIcon", p.muted, 40.))
                .child(label("auditPage.detail.empty"))
                .into_any_element();
        };
        let id = item.id;
        let row = self.rows.iter().find(|row| row.key == id);
        let key_of = |key: &str| row.map_or("", |row| text(&row.raw, key));
        let status = text(found, "status");
        let revealed = self.audit.revealed.as_deref() == Some(id);
        let section = |name: &str, title: &str, body: AnyElement| {
            div()
                .flex()
                .flex_col()
                .gap(px(3.))
                .child(
                    with_icon(name, p.muted, label(title))
                        .text_size(theme::font(12.))
                        .text_color(p.muted),
                )
                .child(body)
        };
        let paragraph = |value: String| div().child(value).into_any_element();
        let mut column = div().p(px(16.)).flex().flex_col().gap(px(14.)).child(
            div()
                .flex()
                .flex_col()
                .gap(px(4.))
                .child(
                    div()
                        .text_size(theme::font(12.))
                        .text_color(p.muted)
                        .child(tr!(
                            "auditPage.detail.heading",
                            id = id,
                            severity = label(&format!("audit.severity.{}", key_of("severityKey"))),
                            area = label(&format!("audit.area.{}", key_of("areaKey")))
                        )),
                )
                .child(
                    div()
                        .text_size(theme::font(16.))
                        .font_weight(theme::LABEL_WEIGHT)
                        .child(label(&format!("audit.items.{id}.title"))),
                )
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap(px(7.))
                        .child(status_pill(status, &p))
                        .when(boolean(found, "partial"), |d| {
                            d.child(
                                div()
                                    .text_color(p.caution)
                                    .child(label("auditPage.partial")),
                            )
                        }),
                ),
        );
        if let Some(reason) = found["reason"].as_str() {
            column = column.child(section(
                "InfoIcon",
                "auditPage.detail.reason",
                paragraph(label(&format!("audit.reason.{reason}"))),
            ));
        }
        let facts = values(&found["facts"]);
        if !facts.is_empty() {
            let mut list = div().flex().flex_col().gap(px(2.));
            for fact in facts {
                list = list.child(div().child(fact_line(fact, revealed)));
            }
            if facts.iter().any(hides) {
                let text = label(if revealed {
                    "auditPage.detail.hide"
                } else {
                    "auditPage.detail.reveal"
                });
                list = list.child(
                    div().flex().pt(px(4.)).child(
                        self.btn(
                            "audit-reveal",
                            text,
                            Some(if revealed { "EyeOffIcon" } else { "EyeIcon" }),
                            Tone::Plain,
                        )
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.act(Action::Audit(AuditAction::Reveal), window, cx)
                        })),
                    ),
                );
            }
            column = column.child(section(
                "GaugeIcon",
                "auditPage.detail.facts",
                list.into_any_element(),
            ));
        }
        for (name, title, field) in [
            ("CriterionIcon", "auditPage.detail.criterion", "criterion"),
            ("RemedyIcon", "auditPage.detail.remedy", "remedy"),
            ("ImpactIcon", "auditPage.detail.impact", "impact"),
        ] {
            if let Some(value) = known(&format!("audit.items.{id}.{field}")) {
                column = column.child(section(name, title, paragraph(value)));
            }
        }
        if matches!(status, "vulnerable" | "manual")
            && let Some(input) = self.forms.get(EXCEPTION_FORM)
        {
            let body = self.text_field(
                input,
                widgets::input(input),
                Field::Boxed,
                label("auditPage.detail.exceptionHint").into(),
                true,
                window,
                cx,
            );
            column = column.child(section(
                "NoteIcon",
                "audit.report.column.exception",
                body.into_any_element(),
            ));
        }
        let mut evidence = div().flex().flex_wrap().items_center().gap(px(8.));
        evidence = evidence.child(self.audit_attach_section(id, cx));
        if let Some(related) = related::audit(id) {
            let item = id.to_owned();
            evidence = evidence.child(
                self.btn_small(
                    "audit-related-logs",
                    label("logs.related.open"),
                    Some("NotesIcon"),
                    Tone::Plain,
                )
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.act(
                        Action::Logs(super::super::logs::LogsAction::Related(
                            item.clone(),
                            related.clone(),
                        )),
                        window,
                        cx,
                    )
                })),
            );
        }
        column = column.child(section(
            "CameraIcon",
            "auditPage.evidence.attachments",
            evidence.into_any_element(),
        ));
        #[cfg(feature = "remediation")]
        {
            let state = remedy_state(id, status, self.audit_remedy_busy());
            let body = match state {
                RemedyOffer::Hidden => None,
                RemedyOffer::Ready => {
                    let item = id.to_owned();
                    // In a row, or the column stretches it to its full width.
                    Some(
                        div()
                            .flex()
                            .child(
                                self.btn_small(
                                    "audit-remedy",
                                    label("auditPage.remedy.apply"),
                                    Some("RemedyIcon"),
                                    Tone::Plain,
                                )
                                .on_click(cx.listener(
                                    move |this, _, window, cx| {
                                        this.audit_remedy_open(item.clone(), window, cx)
                                    },
                                )),
                            )
                            .into_any_element(),
                    )
                }
                RemedyOffer::Blocked(reason) => Some(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap(px(8.))
                        .child(
                            self.btn_small(
                                "audit-remedy",
                                label("auditPage.remedy.apply"),
                                Some("RemedyIcon"),
                                Tone::Plain,
                            )
                            .inert_dimmed(true),
                        )
                        .child(
                            div()
                                .text_size(theme::font(12.))
                                .text_color(p.caution)
                                .child(label(reason.key())),
                        )
                        .into_any_element(),
                ),
            };
            if let Some(body) = body {
                column = column.child(section("RemedyIcon", "auditPage.remedy.section", body));
            }
        }
        let scroll = scrollbar::fresh_handle(
            "audit-details",
            catalog::items(goodgood_core::audit::Profile::Server)
                .iter()
                .chain(catalog::items(goodgood_core::audit::Profile::Pc))
                .position(|other| other.id == id)
                .unwrap_or_default() as u64,
        );
        div()
            .id("audit-details")
            .size_full()
            .overflow_y_scroll()
            .track_scroll(&scroll)
            .child(column)
            .child(scrollbar::scrollbar(
                "audit-details-scrollbar",
                &scroll,
                p.dark,
            ))
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    // Named imports keep the glob-imported GPUI `test` macro out of scope.
    use super::{fact_line, hides};
    use serde_json::json;

    #[test]
    fn only_sensitive_values_that_exist_are_hidden() {
        let fact = |value| json!({"key": "accounts", "sensitive": true, "value": value});
        assert!(!hides(&fact(json!(null))));
        assert!(!hides(&fact(json!([]))));
        let list = fact(json!(["secret-a", "secret-b"]));
        assert!(hides(&list));
        assert!(!fact_line(&list, false).contains("secret"));
        assert!(fact_line(&list, false).ends_with("(2)"));
        assert!(fact_line(&list, true).contains("secret-a, secret-b"));
        assert!(!hides(
            &json!({"key": "accounts", "sensitive": false, "value": "x"})
        ));
    }
}
