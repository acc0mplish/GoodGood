//! The security audit page: what it keeps in memory, its counting, filters,
//! the rows of its table and the actions of its controls. The report is only
//! ever read (`run_audit`) and is never written to disk or logged.
use super::*;
mod evidence;
#[cfg(feature = "remediation")]
mod remedy;
mod report;
pub(super) use evidence::{BEFORE_PICK, EVIDENCE_EDGE, EVIDENCE_WIDTH};
use goodgood_core::{
    audit::{Area, Grade, Severity, Summary, catalog},
    i18n::{Locale, locale},
};
#[cfg(feature = "remediation")]
pub(super) use remedy::{REVIEW_EDGE, REVIEW_WIDTH};
use std::rc::Rc;

/// The preference that shows the page; on until turned off. No check runs
/// before its button is pressed.
pub(super) const AUDIT_PREFERENCE: &str = "audit.page";
/// Local-only history shown on the audit overview: recent checks, remedy
/// actions and saved report folders.
pub(super) const AUDIT_CHECKS_PREF: &str = "audit.checkHistory";
pub(super) const AUDIT_REMEDIES_PREF: &str = "audit.remedyHistory";
pub(super) const AUDIT_OUTPUTS_PREF: &str = "audit.savedOutputs";
const AUDIT_RECORD_LIMIT: usize = 20;

fn audit_now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_millis() as i64)
}

/// Severities, areas, grades and results by their keys, each in the order the
/// table sorts them: what needs work first.
pub(super) const SEVERITIES: [&str; 3] = ["high", "medium", "low"];
pub(super) const AREAS: [&str; 5] = ["account", "service", "patch", "log", "security"];
pub(super) const GRADES: [&str; 4] = ["auto", "approve", "impact", "guide"];
pub(super) const STATUSES: [&str; 5] = [
    "vulnerable",
    "unreadable",
    "manual",
    "good",
    "notApplicable",
];

/// The icon and colour of a result: each has a shape of its own, so that no
/// two are told apart by colour alone.
pub(super) fn status_look(status: &str, p: &theme::Palette) -> (&'static str, Hsla) {
    match status {
        "good" => ("ResultGoodIcon", p.good),
        "vulnerable" => ("EndIcon", p.danger),
        "manual" => ("ResultManualIcon", p.caution),
        // Not read, so without a result.
        "unreadable" => ("ResultUnreadIcon", p.muted),
        _ => ("ResultSkippedIcon", p.faint),
    }
}

pub(super) fn severity_icon(severity: &str) -> &'static str {
    match severity {
        "high" => "SeverityHighIcon",
        "medium" => "SeverityMediumIcon",
        _ => "SeverityLowIcon",
    }
}

pub(super) fn area_icon(area: &str) -> &'static str {
    match area {
        "account" => "UsersIcon",
        "service" => "ServerIcon",
        "patch" => "PatchIcon",
        "log" => "NotesIcon",
        _ => "LockIcon",
    }
}

pub(super) fn grade_icon(grade: &str) -> &'static str {
    match grade {
        "auto" => "BoltIcon",
        "approve" => "ApproveIcon",
        "impact" => "ImpactIcon",
        _ => "GuideIcon",
    }
}

fn severity_key(severity: Severity) -> &'static str {
    match severity {
        Severity::High => "high",
        Severity::Medium => "medium",
        Severity::Low => "low",
    }
}
fn area_key(area: Area) -> &'static str {
    match area {
        Area::Account => "account",
        Area::Service => "service",
        Area::Patch => "patch",
        Area::Log => "log",
        Area::Security => "security",
    }
}
fn grade_key(grade: Grade) -> &'static str {
    match grade {
        Grade::Auto => "auto",
        Grade::Approve => "approve",
        Grade::Impact => "impact",
        Grade::Guide => "guide",
    }
}
fn rank(keys: &[&str], key: &str) -> usize {
    keys.iter().position(|k| *k == key).unwrap_or(keys.len())
}

/// The narrowing of the items table; "all" leaves a choice open.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Filters {
    pub status: &'static str,
    pub area: &'static str,
    pub severity: &'static str,
}
impl Default for Filters {
    fn default() -> Self {
        Self {
            status: "all",
            area: "all",
            severity: "all",
        }
    }
}
impl Filters {
    /// As the list pipeline takes them: (row column, choice).
    pub(super) fn list(&self) -> Vec<(&'static str, String)> {
        [
            ("statusKey", self.status),
            ("areaKey", self.area),
            ("severityKey", self.severity),
        ]
        .into_iter()
        .filter(|(_, choice)| *choice != "all")
        .map(|(column, choice)| (column, choice.to_owned()))
        .collect()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum FilterKind {
    Status,
    Area,
    Severity,
}

/// What the page's controls ask for.
#[derive(Clone, Debug)]
pub(super) enum AuditAction {
    Run,
    /// Again with administrator rights, in a new GoodGood: the check and, when
    /// true, the pictures of the Windows windows.
    Elevate(bool),
    /// The dialog that saves the report folder with every format and the
    /// evidence.
    Report,
    /// Screenshots for this item.
    Attach(String),
    /// The items view (true) or the overview.
    View(bool),
    Filter(FilterKind, &'static str),
    /// The items view, narrowed.
    Narrow(Filters),
    /// The items view with this item selected.
    Item(String),
    /// Shows or hides the sensitive values of the selected item.
    Reveal,
    /// Opens the review dialog for this item alone.
    #[cfg(feature = "remediation")]
    Remedy(String),
}

/// Items whose values a program cannot decide: only a policy file gives them.
#[cfg(any(feature = "remediation", test))]
pub(super) const NEEDS_POLICY: [&str; 4] = ["W-18", "PC-05", "W-41", "W-57"];

/// Why an item cannot be remedied from the page now.
#[cfg(any(feature = "remediation", test))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum RemedyBlock {
    Busy,
    Policy,
    Guide,
    Administrator,
}

#[cfg(any(feature = "remediation", test))]
impl RemedyBlock {
    /// The locale key of the reason shown beside the button and in the menu.
    pub(super) fn key(self) -> &'static str {
        match self {
            Self::Busy => "auditPage.remedy.busy",
            Self::Policy => "auditPage.remedy.policy",
            Self::Guide => "auditPage.remedy.guide",
            Self::Administrator => "auditPage.remedy.administrator",
        }
    }
}

/// What the item's menu entry and details button offer.
#[cfg(any(feature = "remediation", test))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum RemedyOffer {
    Hidden,
    Ready,
    Blocked(RemedyBlock),
}

/// Whether an item can be opened in the review dialog, and why not. Good and
/// not-applicable items show nothing; every other item is blocked while a
/// check, change, capture or evidence save is running, and otherwise follows
/// its result and grade. A manually checked item is offered like a
/// vulnerable one; the review dialog warns before applying it.
#[cfg(any(feature = "remediation", test))]
pub(super) fn remedy_state(id: &str, status: &str, busy: bool) -> RemedyOffer {
    if matches!(status, "good" | "notApplicable") {
        return RemedyOffer::Hidden;
    }
    if busy {
        return RemedyOffer::Blocked(RemedyBlock::Busy);
    }
    match status {
        "unreadable" => RemedyOffer::Blocked(RemedyBlock::Administrator),
        "vulnerable" | "manual" => {
            if NEEDS_POLICY.contains(&id) {
                return RemedyOffer::Blocked(RemedyBlock::Policy);
            }
            match catalog::find(id).map(|item| item.grade) {
                Some(Grade::Auto | Grade::Approve) => RemedyOffer::Ready,
                Some(Grade::Impact | Grade::Guide) => RemedyOffer::Blocked(RemedyBlock::Guide),
                None => RemedyOffer::Hidden,
            }
        }
        _ => RemedyOffer::Hidden,
    }
}

/// A report's rows and their counts, shared with the frame that draws them.
type Counted = (Rc<Vec<Value>>, Rc<Stats>);

/// The page's state besides the report (`data["audit"]`).
#[derive(Default)]
pub(super) struct AuditState {
    pub items: bool,
    pub filters: Filters,
    /// The item whose sensitive values are shown, if the user asked.
    pub revealed: Option<String>,
    pub failed: bool,
    /// The windows are photographed when the check now running is done.
    capture_next: bool,
    /// The item the table scrolls to once it is there: the items view may not
    /// have been drawn yet when the overview picks one.
    pub scroll_to: Option<String>,
    /// The rows and counts of the shown report, kept between frames.
    summary: Option<((Locale, u64), Counted)>,
    /// The evidence folder's choices and attached screenshots.
    evidence: evidence::Evidence,
    /// Exception reasons written in the items view, by item number.
    pub(super) exceptions: std::collections::BTreeMap<String, String>,
    /// The item the exception box currently edits.
    exception_item: Option<String>,
    /// The change subscription of the exception box, replaced with the box.
    exception_sub: Option<Subscription>,
    #[cfg(feature = "remediation")]
    remedy: remedy::Remedy,
}

impl AuditState {
    /// Shows the items view narrowed to `filters`.
    pub(super) fn narrow(&mut self, filters: Filters) {
        self.items = true;
        self.filters = filters;
    }
    /// Shows the items view (true) or the overview. Returns whether the
    /// search term must be cleared: the overview has no list to search, and a
    /// term left in the box would open the items view again when it changes.
    pub(super) fn show(&mut self, items: bool) -> bool {
        self.items = items;
        !items
    }
    /// Selects `id` in the items view, without filters or a search term.
    pub(super) fn select(&mut self, id: &str) {
        self.items = true;
        self.filters = Filters::default();
        self.scroll_to = Some(id.to_owned());
    }
    /// A change of the search box: any text opens the items view, where the
    /// search applies.
    pub(super) fn search_changed(&mut self, query: &str) {
        self.revealed = None;
        if !query.trim().is_empty() {
            self.items = true;
        }
    }
}

/// The report's findings as the table's rows. `severity`, `area`, `grade` and
/// `status` are ranks (what the columns sort by); the `…Key` fields name them.
pub(super) fn item_rows(report: &Value, title: impl Fn(&str) -> String) -> Vec<Value> {
    values(&report["findings"])
        .iter()
        .filter_map(|finding| {
            let item = catalog::find(text(finding, "id"))?;
            let severity = severity_key(item.severity);
            let area = area_key(item.area);
            let grade = grade_key(item.grade);
            let status = text(finding, "status");
            Some(json!({
                "id": item.id,
                "title": title(item.id),
                "severity": rank(&SEVERITIES, severity),
                "severityKey": severity,
                "area": rank(&AREAS, area),
                "areaKey": area,
                "grade": rank(&GRADES, grade),
                "gradeKey": grade,
                "status": rank(&STATUSES, status),
                "statusKey": status,
                "partial": boolean(finding, "partial"),
            }))
        })
        .collect()
}

fn count(summary: &mut Summary, status: &str) {
    summary.total += 1;
    match status {
        "good" => summary.good += 1,
        "vulnerable" => summary.vulnerable += 1,
        "manual" => summary.manual += 1,
        "notApplicable" => summary.not_applicable += 1,
        _ => summary.unreadable += 1,
    }
}

/// What the overview shows of the rows.
#[derive(Default, Debug)]
pub(super) struct Stats {
    pub all: Summary,
    /// Areas that have items, in `AREAS` order.
    pub areas: Vec<(&'static str, Summary)>,
    /// Severities that have items, in `SEVERITIES` order.
    pub severities: Vec<(&'static str, Summary)>,
    pub partial: usize,
    /// Vulnerable items by grade: automatic, after approval, guidance only.
    pub auto: usize,
    pub approve: usize,
    pub guide: usize,
}
impl Stats {
    pub(super) fn of(rows: &[Value]) -> Self {
        let mut stats = Self::default();
        let mut areas = [Summary::default(); AREAS.len()];
        let mut severities = [Summary::default(); SEVERITIES.len()];
        for row in rows {
            let status = text(row, "statusKey");
            count(&mut stats.all, status);
            if let Some(area) = areas.get_mut(rank(&AREAS, text(row, "areaKey"))) {
                count(area, status);
            }
            if let Some(severity) = severities.get_mut(rank(&SEVERITIES, text(row, "severityKey")))
            {
                count(severity, status);
            }
            stats.partial += usize::from(boolean(row, "partial"));
            if status == "vulnerable" {
                match text(row, "gradeKey") {
                    "auto" => stats.auto += 1,
                    "approve" => stats.approve += 1,
                    _ => stats.guide += 1,
                }
            }
        }
        stats.areas = AREAS
            .into_iter()
            .zip(areas)
            .filter(|(_, summary)| summary.total > 0)
            .collect();
        stats.severities = SEVERITIES
            .into_iter()
            .zip(severities)
            .filter(|(_, summary)| summary.total > 0)
            .collect();
        stats
    }
}

/// The vulnerable rows, the most severe first and then by number.
pub(super) fn first_to_fix(rows: &[Value]) -> Vec<&Value> {
    let mut vulnerable: Vec<&Value> = rows
        .iter()
        .filter(|row| text(row, "statusKey") == "vulnerable")
        .collect();
    // Stable: the rows come in catalog order.
    vulnerable.sort_by_key(|row| row["severity"].as_u64());
    vulnerable
}

/// The finding of the item `id`.
pub(super) fn finding<'a>(report: &'a Value, id: &str) -> Option<&'a Value> {
    values(&report["findings"])
        .iter()
        .find(|finding| text(finding, "id") == id)
}

/// The form key of the item details' exception reason box.
pub(in crate::frontend) const EXCEPTION_FORM: &str = "auditException";

impl Desktop {
    /// Makes the exception box edit the selected item when it has a place for
    /// one (a vulnerable or manual result), keeping what was written before.
    pub(in crate::frontend) fn audit_exception_sync(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let selected = self
            .selected
            .get("audit")
            .filter(|key| self.rows.iter().any(|row| &row.key == *key))
            .cloned();
        let status = selected
            .as_deref()
            .and_then(|id| {
                self.audit_report()
                    .and_then(|report| finding(report, id))
                    .map(|found| text(found, "status").to_owned())
            })
            .unwrap_or_default();
        let editable = matches!(status.as_str(), "vulnerable" | "manual");
        let Some(id) = selected.filter(|_| editable) else {
            return;
        };
        if self.audit.exception_item.as_deref() == Some(id.as_str())
            && self.forms.contains_key(EXCEPTION_FORM)
        {
            return;
        }
        let value = self.audit.exceptions.get(&id).cloned().unwrap_or_default();
        self.audit.exception_item = Some(id);
        self.form(EXCEPTION_FORM, &value, window, cx);
        if let Some(input) = self.forms.get(EXCEPTION_FORM).cloned() {
            self.audit.exception_sub =
                Some(
                    cx.subscribe_in(&input, window, |this, input, event, window, cx| {
                        if !matches!(event, InputEvent::Change) {
                            return;
                        }
                        let Some(item) = this.audit.exception_item.clone() else {
                            return;
                        };
                        let value = input.read(cx).value().to_string();
                        if value.trim().is_empty() {
                            this.audit.exceptions.remove(&item);
                        } else {
                            this.audit.exceptions.insert(item, value);
                        }
                        this.audit.summary = None;
                        this.rebuild_rows(false, cx);
                        window.refresh();
                    }),
                );
        }
    }

    /// Takes what is in the exception box, also while text is still composed.
    pub(in crate::frontend) fn audit_exception_flush(&mut self, cx: &mut Context<Self>) {
        let Some(item) = self.audit.exception_item.clone() else {
            return;
        };
        let Some(input) = self.forms.get(EXCEPTION_FORM) else {
            return;
        };
        let value = input.read(cx).value().to_string();
        let before = self.audit.exceptions.clone();
        if value.trim().is_empty() {
            self.audit.exceptions.remove(&item);
        } else {
            self.audit.exceptions.insert(item, value);
        }
        if before != self.audit.exceptions {
            self.audit.summary = None;
            self.rebuild_rows(false, cx);
        }
    }

    /// The exception reasons as the report commands take them.
    pub(in crate::frontend) fn audit_exceptions_value(&self) -> Value {
        let mut map = serde_json::Map::new();
        for (id, reason) in &self.audit.exceptions {
            let reason = reason.trim();
            if !reason.is_empty() {
                map.insert(id.clone(), Value::String(reason.to_owned()));
            }
        }
        Value::Object(map)
    }

    pub(in crate::frontend) fn audit_enabled(&self) -> bool {
        self.prefs.get(AUDIT_PREFERENCE, true)
    }
    /// Whether GoodGood has administrator rights.
    pub(in crate::frontend) fn audit_elevated(&self) -> bool {
        boolean(&self.data["info"], "elevated")
    }
    /// Goes on with what the GoodGood before this one was asked for.
    pub(in crate::frontend) fn audit_continue(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(next) = self.options.next else {
            return;
        };
        if matches!(next, crate::admin::Continue::Logs(_)) {
            return;
        }
        self.options.next = None;
        self.audit.capture_next = next == crate::admin::Continue::Capture;
        self.audit_action(AuditAction::Run, window, cx);
    }
    pub(in crate::frontend) fn audit_running(&self) -> bool {
        self.pending
            .values()
            .any(|pending| pending.command == "run_audit")
    }
    /// Whether no check or change may start now: an elevated apply or rollback
    /// is running, or the settings are being photographed as the report found
    /// them.
    pub(in crate::frontend) fn audit_changing(&self) -> bool {
        self.pending.values().any(|pending| {
            matches!(
                pending.command.as_str(),
                "audit_apply" | "audit_rollback" | "audit_capture" | "audit_elevate"
            )
        })
    }
    pub(in crate::frontend) fn audit_report(&self) -> Option<&Value> {
        self.data.get("audit").filter(|report| report.is_object())
    }
    pub(super) fn audit_records(&self, key: &str) -> Vec<Value> {
        self.prefs
            .get::<Value>(key, Value::Array(Vec::new()))
            .as_array()
            .cloned()
            .unwrap_or_default()
    }

    pub(super) fn push_audit_record(&mut self, key: &str, mut entry: Value, limit: usize) {
        if let Some(object) = entry.as_object_mut() {
            object.insert("at".into(), Value::from(audit_now_ms()));
        }
        let mut list = self.audit_records(key);
        list.insert(0, entry);
        list.truncate(limit.min(AUDIT_RECORD_LIMIT));
        self.prefs.set(key, Value::Array(list));
    }

    pub(super) fn record_audit_output(&mut self, path: &str, files: u64, formats: Vec<String>) {
        self.push_audit_record(
            AUDIT_OUTPUTS_PREF,
            json!({"path": path, "files": files, "formats": formats}),
            AUDIT_RECORD_LIMIT,
        );
    }

    pub(super) fn record_audit_remedy(&mut self, applied: bool, count: usize, done: bool) {
        self.push_audit_record(
            AUDIT_REMEDIES_PREF,
            json!({"applied": applied, "count": count, "done": done}),
            AUDIT_RECORD_LIMIT,
        );
    }

    pub(in crate::frontend) fn audit_rows(&self) -> Vec<Value> {
        self.audit_report().map_or_else(Vec::new, |report| {
            let mut rows = item_rows(report, |id| label(&format!("audit.items.{id}.title")));
            for row in &mut rows {
                let id = row["id"].as_str().unwrap_or_default();
                let exception = self
                    .audit
                    .exceptions
                    .get(id)
                    .is_some_and(|reason| !reason.trim().is_empty());
                row["exception"] = Value::Bool(exception);
            }
            rows
        })
    }
    /// The report's rows and counts, worked out once per report and language:
    /// scrolling and the spinner of a run draw the page every frame.
    pub(in crate::frontend) fn audit_summary(&mut self) -> Counted {
        let checked = self
            .audit_report()
            .map_or(0, |report| number(report, "checkedAt") as u64);
        let of = (locale(), checked);
        if let Some((kept, counted)) = &self.audit.summary
            && *kept == of
        {
            return counted.clone();
        }
        let rows = Rc::new(self.audit_rows());
        let stats = Rc::new(Stats::of(&rows));
        let counted = (rows, stats);
        self.audit.summary = Some((of, counted.clone()));
        counted
    }
    /// Turns the page on or off. Off, the report is dropped, and a page that is
    /// shown moves to the first.
    pub(in crate::frontend) fn set_audit_page(
        &mut self,
        on: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.prefs.set(AUDIT_PREFERENCE, on);
        if !on {
            // The answer of a run or a file dialog in flight belongs to the page
            // that was turned off: without its request it is dropped, even when
            // turned on again.
            self.pending.retain(|_, pending| {
                !matches!(
                    pending.command.as_str(),
                    "run_audit"
                        | "audit_attach_pick"
                        | "audit_capture"
                        | "audit_evidence"
                        | "audit_evidence_folder"
                        | "audit_print"
                ) && pending.cache.as_deref() != Some(BEFORE_PICK)
            });
            self.request("audit_forget", json!({}), None, window, cx);
            self.data.remove("audit");
            self.audit_view_shot(None, window, cx);
            self.audit = AuditState::default();
            self.selected.remove("audit");
            if self.page == "audit" {
                self.act(Action::Page(PAGES[0].0.into()), window, cx);
            }
        }
        cx.notify();
    }
    /// The answer of `run_audit`. The last report stays when a run fails.
    pub(in crate::frontend) fn audit_arrived(
        &mut self,
        result: Result<Value, Value>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Turned off while it ran: the report is not kept.
        if !self.audit_enabled() {
            return;
        }
        match result {
            Ok(report) => {
                let checked_at = number(&report, "checkedAt") as i64;
                let findings = values(&report["findings"]);
                let total = findings.len();
                let vulnerable = findings
                    .iter()
                    .filter(|finding| text(finding, "status") == "vulnerable")
                    .count();
                let not_applicable = findings
                    .iter()
                    .filter(|finding| text(finding, "status") == "notApplicable")
                    .count();
                let good = findings
                    .iter()
                    .filter(|finding| text(finding, "status") == "good")
                    .count();
                let applicable = total.saturating_sub(not_applicable);
                let compliance = (applicable > 0).then_some(good as f64 * 100. / applicable as f64);
                self.push_audit_record(
                    AUDIT_CHECKS_PREF,
                    json!({
                        "checkedAt": checked_at,
                        "vulnerable": vulnerable,
                        "total": total,
                        "compliance": compliance,
                        "profile": text(&report, "profile"),
                        "standard": text(&report, "standard"),
                        "elevated": boolean(&report, "elevated"),
                    }),
                    AUDIT_RECORD_LIMIT,
                );
                self.audit.evidence.saw(checked_at);
                self.audit_drop_shots(window, cx);
                self.data.insert("audit".into(), report);
                self.audit.summary = None;
                self.audit.failed = false;
                self.audit.revealed = None;
                if self.page == "audit" {
                    self.rebuild_rows(false, cx);
                }
                if std::mem::take(&mut self.audit.capture_next) {
                    self.audit_capture_opened(window, cx);
                }
            }
            Err(_) => {
                self.audit.failed = true;
                self.audit.capture_next = false;
            }
        }
        cx.notify();
    }
    pub(in crate::frontend) fn audit_action(
        &mut self,
        action: AuditAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Shown values are hidden again by anything else the page does.
        if !matches!(action, AuditAction::Reveal) {
            self.audit.revealed = None;
        }
        match action {
            AuditAction::Run => {
                // A check during a change would read it half done.
                if !self.audit_enabled() || self.audit_running() || self.audit_changing() {
                    return;
                }
                self.audit.failed = false;
                #[cfg(feature = "remediation")]
                {
                    self.audit.remedy.outcome = None;
                }
                self.request("run_audit", json!({}), Some("audit"), window, cx);
                cx.notify();
                return;
            }
            AuditAction::Elevate(capture) => {
                if self.audit_enabled() && !self.audit_running() && !self.audit_changing() {
                    let args = json!({ "capture": capture });
                    self.request("audit_elevate", args, None, window, cx);
                    window.refresh();
                    cx.notify();
                }
                return;
            }
            AuditAction::Report => {
                self.audit_evidence_open(window, cx);
                return;
            }
            AuditAction::Attach(item) => {
                self.audit_attach_pick(item, window, cx);
                return;
            }
            #[cfg(feature = "remediation")]
            AuditAction::Remedy(item) => {
                self.audit_remedy_open(item, window, cx);
                return;
            }
            AuditAction::View(items) => {
                if self.audit.show(items) {
                    self.clear_audit_search(window, cx);
                }
            }
            AuditAction::Filter(kind, choice) => match kind {
                FilterKind::Status => self.audit.filters.status = choice,
                FilterKind::Area => self.audit.filters.area = choice,
                FilterKind::Severity => self.audit.filters.severity = choice,
            },
            AuditAction::Narrow(filters) => {
                self.audit.narrow(filters);
                self.clear_audit_search(window, cx);
            }
            AuditAction::Item(id) => {
                self.audit.select(&id);
                self.clear_audit_search(window, cx);
                self.selected.insert("audit".into(), id);
                self.rebuild_rows(false, cx);
                cx.notify();
                return;
            }
            AuditAction::Reveal => {
                let selected = self.selected.get("audit").cloned();
                self.audit.revealed = if self.audit.revealed == selected {
                    None
                } else {
                    selected
                };
                cx.notify();
                return;
            }
        }
        self.rebuild_rows(false, cx);
        cx.notify();
    }
    fn clear_audit_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.query.clear();
        self.search
            .update(cx, |search, cx| search.set_value("", window, cx));
    }
    /// The message of an empty items table and the label of its button.
    pub(in crate::frontend) fn audit_empty(&self) -> (String, Option<String>) {
        (
            label("auditPage.noMatch"),
            Some(label("auditPage.clearFilter")),
        )
    }
}

#[cfg(test)]
mod tests {
    // Named imports keep the glob-imported GPUI `test` macro out of scope.
    use super::super::lists::{ListSpec, list_rows};
    use super::{
        AuditState, Filters, RemedyBlock, RemedyOffer, Stats, first_to_fix, item_rows, remedy_state,
    };
    use goodgood_core::i18n::Locale;
    use serde_json::{Value, json};
    use std::collections::HashMap;

    fn report() -> Value {
        json!({"findings": [
            {"id": "W-01", "status": "manual"},
            {"id": "W-02", "status": "good"},
            {"id": "W-04", "status": "vulnerable"},
            {"id": "W-10", "status": "vulnerable"},
            {"id": "W-19", "status": "notApplicable"},
            {"id": "W-42", "status": "vulnerable", "partial": true},
            {"id": "W-63", "status": "unreadable"},
            {"id": "unknown", "status": "good"},
        ]})
    }

    fn rows() -> Vec<Value> {
        item_rows(&report(), |id| format!("title of {id}"))
    }

    fn found(filters: Filters, query: &str, sort: &str, descending: bool) -> Vec<String> {
        let spec = ListSpec {
            page: "audit".into(),
            first: "id",
            query: query.into(),
            filters: filters.list(),
            sort: sort.into(),
            descending,
            marks: Value::Null,
            locale: Locale::EnUs,
            visibility: None,
            grouped: false,
            collapsed_groups: Vec::new(),
        };
        list_rows(&spec, &rows(), &HashMap::new())
            .into_iter()
            .map(|row| row.key)
            .collect()
    }

    #[test]
    fn rows_skip_unknown_numbers_and_take_their_item_from_the_catalog() {
        let rows = rows();
        assert_eq!(rows.len(), 7);
        assert_eq!(rows[2]["severityKey"], "high");
        assert_eq!(rows[2]["areaKey"], "account");
        assert_eq!(rows[2]["gradeKey"], "approve");
    }

    #[test]
    fn counts_cover_every_result_and_compliance_leaves_out_what_does_not_apply() {
        let stats = Stats::of(&rows());
        assert_eq!(stats.all.total, 7);
        assert_eq!(stats.all.vulnerable, 3);
        assert_eq!((stats.all.manual, stats.all.unreadable), (1, 1));
        assert_eq!(stats.all.compliance(), Some(100. / 6.));
        assert_eq!(stats.partial, 1);
        // W-04 needs approval, W-10 and W-42 are automatic.
        assert_eq!((stats.auto, stats.approve, stats.guide), (2, 1, 0));
        let areas: Vec<_> = stats.areas.iter().map(|(area, _)| *area).collect();
        assert_eq!(areas, ["account", "service", "log", "security"]);
        let total: usize = stats.severities.iter().map(|(_, s)| s.total).sum();
        assert_eq!(total, 7);
    }

    #[test]
    fn the_first_items_to_fix_are_the_most_severe() {
        let rows = rows();
        let ids: Vec<_> = first_to_fix(&rows)
            .iter()
            .map(|row| row["id"].as_str().unwrap())
            .collect();
        assert_eq!(ids, ["W-04", "W-10", "W-42"]);
    }

    #[test]
    fn filters_narrow_together_and_the_search_reads_number_and_title() {
        let filters = Filters {
            status: "vulnerable",
            area: "account",
            ..Filters::default()
        };
        assert_eq!(found(filters, "", "id", false), ["W-04", "W-10"]);
        let filters = Filters {
            severity: "low",
            ..Filters::default()
        };
        assert_eq!(found(filters, "", "id", false), ["W-42"]);
        assert_eq!(
            found(Filters::default(), "w-1", "id", false),
            ["W-10", "W-19"]
        );
        assert_eq!(found(Filters::default(), "OF W-63", "id", false), ["W-63"]);
    }

    #[test]
    fn the_columns_sort_by_rank_not_by_their_labels() {
        let by_result = found(Filters::default(), "", "status", false);
        assert_eq!(by_result[..4], ["W-04", "W-10", "W-42", "W-63"]);
        assert_eq!(by_result[4..], ["W-01", "W-02", "W-19"]);
        assert_eq!(found(Filters::default(), "", "severity", true)[0], "W-42");
    }

    #[test]
    fn remedy_availability_covers_every_result_grade_and_busy_state() {
        for (block, key) in [
            (RemedyBlock::Busy, "auditPage.remedy.busy"),
            (RemedyBlock::Policy, "auditPage.remedy.policy"),
            (RemedyBlock::Guide, "auditPage.remedy.guide"),
            (RemedyBlock::Administrator, "auditPage.remedy.administrator"),
        ] {
            assert_eq!(block.key(), key);
        }
        // Auto, approve, impact and guidance grades, plus every item that
        // needs a policy file.
        let grades = [
            ("W-10", RemedyOffer::Ready),
            ("W-04", RemedyOffer::Ready),
            ("W-11", RemedyOffer::Blocked(RemedyBlock::Guide)),
            ("W-01", RemedyOffer::Blocked(RemedyBlock::Guide)),
            ("W-18", RemedyOffer::Blocked(RemedyBlock::Policy)),
            ("PC-05", RemedyOffer::Blocked(RemedyBlock::Policy)),
            ("W-41", RemedyOffer::Blocked(RemedyBlock::Policy)),
            ("W-57", RemedyOffer::Blocked(RemedyBlock::Policy)),
        ];
        for (id, vulnerable) in grades {
            // Good and not applicable hide the entry, even while busy.
            for busy in [false, true] {
                assert_eq!(remedy_state(id, "good", busy), RemedyOffer::Hidden);
                assert_eq!(remedy_state(id, "notApplicable", busy), RemedyOffer::Hidden);
            }
            // Busy takes precedence over every shown reason.
            assert_eq!(
                remedy_state(id, "vulnerable", true),
                RemedyOffer::Blocked(RemedyBlock::Busy)
            );
            assert_eq!(
                remedy_state(id, "idle", true),
                RemedyOffer::Blocked(RemedyBlock::Busy)
            );
            for busy in [false, true] {
                assert_eq!(
                    remedy_state(id, "unreadable", busy),
                    if busy {
                        RemedyOffer::Blocked(RemedyBlock::Busy)
                    } else {
                        RemedyOffer::Blocked(RemedyBlock::Administrator)
                    }
                );
                // A manually checked item follows its grade the same way;
                // applying it asks first.
                assert_eq!(
                    remedy_state(id, "manual", busy),
                    if busy {
                        RemedyOffer::Blocked(RemedyBlock::Busy)
                    } else {
                        vulnerable
                    },
                    "{id}"
                );
            }
            assert_eq!(remedy_state(id, "vulnerable", false), vulnerable);
            assert_eq!(remedy_state(id, "manual", false), vulnerable, "{id}");
        }
        assert_eq!(
            remedy_state("unknown", "vulnerable", false),
            RemedyOffer::Hidden
        );
        assert_eq!(remedy_state("unknown", "idle", false), RemedyOffer::Hidden);
    }

    #[test]
    fn returning_to_the_overview_from_the_items_clears_the_search_and_stays() {
        let mut audit = AuditState::default();
        assert!(!audit.items);
        // "Show all items" in the overview opens the narrowed items view.
        audit.narrow(Filters::default());
        assert!(audit.items);
        // The overview clears the search term so it cannot reopen the items view.
        assert!(audit.show(false));
        assert!(!audit.items);
        audit.search_changed("");
        assert!(!audit.items);
        // Filters and a selection do not keep the items view open.
        audit.narrow(Filters {
            status: "vulnerable",
            area: "account",
            severity: "high",
        });
        assert!(audit.items);
        audit.select("W-04");
        assert_eq!(audit.filters, Filters::default());
        assert_eq!(audit.scroll_to.as_deref(), Some("W-04"));
        assert!(audit.show(false));
        assert!(!audit.items);
        // Typing a search term from the overview opens the items view again.
        audit.revealed = Some("W-04".into());
        audit.search_changed("W-04");
        assert!(audit.items);
        assert!(audit.revealed.is_none());
        assert!(audit.show(false));
        audit.search_changed("");
        assert!(!audit.items);
    }
}
