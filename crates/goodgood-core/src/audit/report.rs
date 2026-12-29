//! Turns a report into a self-contained HTML page, JSON or CSV. Pure apart from
//! `save`: all wording comes from the caller's lookup.
//!
//! Sensitive facts are hidden unless the caller asks for the original: a list of
//! account names or shares must not leak through a file that gets passed around.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fmt::Write as _;
use std::fs::{self, OpenOptions};
use std::io::{self, Write as _};
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};

use serde_json::{Value, json};
use windows::Win32::Storage::FileSystem::{
    FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_OPEN_REPARSE_POINT,
};

use super::{
    Area, Domain, Fact, FactValue, Finding, Grade, Profile, Report, Severity, Status, Summary,
    catalog,
};

/// Looks up the wording of a catalog key such as `audit.status.good`.
pub type Text<'a> = &'a dyn Fn(&str) -> String;

/// First Windows Server 2025 build; the guide's server items stop at 2022.
const SERVER_2025_BUILD: u32 = 26100;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    Html,
    Json,
    Csv,
}

#[derive(Debug, Clone, Default)]
pub struct Options {
    pub include_sensitive: bool,
    /// Named by whoever deploys, so devices stay apart without host names.
    pub asset_id: Option<String>,
    /// Local time for the page; UTC is written when absent.
    pub checked_at: Option<String>,
    /// Justification the user wrote for a vulnerable or manual item, by item
    /// number: shown in its exception reason field instead of an empty line.
    pub exceptions: BTreeMap<String, String>,
}

/// One setting a remedy changed, or tried to. The caller writes the values out
/// and hides what must not be shown: the report knows nothing of remedies.
/// The justification written for the item, when the report has a place for one.
fn exception_text<'a>(finding: &Finding, options: &'a Options) -> Option<&'a str> {
    if !matches!(finding.status, Status::Vulnerable | Status::Manual) {
        return None;
    }
    options
        .exceptions
        .get(finding.id)
        .map(String::as_str)
        .filter(|text| !text.trim().is_empty())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HistoryEntry {
    pub item: String,
    /// The setting's id, worded as `audit.target.<id with _ for .>`.
    pub target: String,
    /// How the item was judged before the change.
    pub was: Status,
    /// `audit.outcome.<result>`.
    pub result: &'static str,
    pub before: String,
    pub after: String,
    /// `audit.effect.<effect>`, when the change takes one.
    pub effect: Option<&'static str>,
    /// Another setting of the item was left as it is.
    pub partial: bool,
}

pub fn render(format: Format, report: &Report, text: Text, options: &Options) -> String {
    render_with_history(format, report, text, options, &[])
}

/// `render` with what was changed. Without entries the output is the same.
pub fn render_with_history(
    format: Format,
    report: &Report,
    text: Text,
    options: &Options,
    history: &[HistoryEntry],
) -> String {
    render_with_history_and_pictures(format, report, text, options, history, &[])
}

/// `render_with_history` with the PNG pictures of items, each in its item card
/// on the HTML page. The other formats ignore pictures.
pub fn render_with_history_and_pictures(
    format: Format,
    report: &Report,
    text: Text,
    options: &Options,
    history: &[HistoryEntry],
    pictures: &[(String, Vec<u8>)],
) -> String {
    match format {
        Format::Html => html_page(report, text, options, history, pictures),
        Format::Json => {
            let mut value = json(report, text, options);
            if !history.is_empty() {
                value["history"] = history_json(report, text, history);
            }
            let mut out = value.to_string();
            out.push('\n');
            out
        }
        Format::Csv => csv_rows(report, text, options, history),
    }
}

/// Writes a rendered report. An existing file is kept unless `overwrite` is set.
/// Replacing writes into that file: a new one in its place would take the
/// folder's permissions and lose the restricted ones the file was given. A link
/// is refused rather than followed.
pub fn save(path: &Path, contents: &str, overwrite: bool) -> io::Result<()> {
    match write_new(path, contents.as_bytes()) {
        Err(error) if overwrite && error.kind() == io::ErrorKind::AlreadyExists => {}
        result => return result,
    }
    let mut file = OpenOptions::new()
        .write(true)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0)
        .open(path)?;
    if file.metadata()?.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0 {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    file.set_len(0)?;
    file.write_all(contents.as_bytes())?;
    file.sync_all()
}

/// Writes bytes. An existing file is kept unless `overwrite` is set. Replacing
/// writes into a temporary file beside the target and swaps it in, so a failed
/// write leaves the previous file untouched. A link is refused rather than
/// followed, and the old file's read-only attribute carries over; on Windows
/// that is the only permission bit carried, not the file's ACLs.
pub fn save_bytes(path: &Path, bytes: &[u8], overwrite: bool) -> io::Result<()> {
    match write_new(path, bytes) {
        Err(error) if overwrite && error.kind() == io::ErrorKind::AlreadyExists => {}
        result => return result,
    }
    let metadata = fs::symlink_metadata(path)?;
    if metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0 {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    static NEXT_TEMPORARY: AtomicU64 = AtomicU64::new(0);
    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let mut result = Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        "temporary file name is in use",
    ));
    for _ in 0..16 {
        let mut name = OsString::from(".");
        name.push(path.file_name().unwrap_or_default());
        name.push(format!(
            ".{}.{}.tmp",
            std::process::id(),
            NEXT_TEMPORARY.fetch_add(1, Ordering::Relaxed)
        ));
        let temporary = parent.join(&name);
        let mut file = match OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temporary)
        {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => {
                result = Err(error);
                break;
            }
        };
        let written = (|| -> io::Result<()> {
            file.write_all(bytes)?;
            file.sync_all()?;
            drop(file);
            fs::set_permissions(&temporary, metadata.permissions())?;
            fs::rename(&temporary, path)
        })();
        if written.is_err() {
            remove_temporary(&temporary);
        }
        result = written;
        break;
    }
    result
}

/// Removes a temporary file, lifting a read-only mark so it can be deleted.
#[allow(clippy::permissions_set_readonly_false)]
fn remove_temporary(path: &Path) {
    if let Ok(metadata) = fs::metadata(path) {
        let permissions = metadata.permissions();
        if permissions.readonly() {
            let mut permissions = permissions;
            permissions.set_readonly(false);
            let _ = fs::set_permissions(path, permissions);
        }
    }
    let _ = fs::remove_file(path);
}

pub(super) fn write_new(path: &Path, contents: &[u8]) -> io::Result<()> {
    let mut file = OpenOptions::new().write(true).create_new(true).open(path)?;
    file.write_all(contents)
        .and_then(|()| file.sync_all())
        .inspect_err(|_| {
            let _ = fs::remove_file(path);
        })
}

// ---- shared wording ----------------------------------------------------------

pub fn title_key(id: &str, field: &str) -> String {
    format!("audit.items.{id}.{field}")
}

pub fn status_code(status: Status) -> &'static str {
    match status {
        Status::Good => "good",
        Status::Vulnerable => "vulnerable",
        Status::Manual => "manual",
        Status::NotApplicable => "notApplicable",
        Status::Unreadable => "unreadable",
    }
}

pub fn area_code(area: Area) -> &'static str {
    match area {
        Area::Account => "account",
        Area::Service => "service",
        Area::Patch => "patch",
        Area::Log => "log",
        Area::Security => "security",
    }
}

pub fn severity_code(severity: Severity) -> &'static str {
    match severity {
        Severity::High => "high",
        Severity::Medium => "medium",
        Severity::Low => "low",
    }
}

pub fn grade_code(grade: Grade) -> &'static str {
    match grade {
        Grade::Auto => "auto",
        Grade::Approve => "approve",
        Grade::Impact => "impact",
        Grade::Guide => "guide",
    }
}

pub fn profile_code(profile: Profile) -> &'static str {
    match profile {
        Profile::Server => "server",
        Profile::Pc => "pc",
    }
}

pub fn domain_code(domain: Domain) -> &'static str {
    match domain {
        Domain::Standalone => "standalone",
        Domain::Member => "member",
        Domain::Controller => "controller",
        Domain::Unknown => "unknown",
    }
}

/// The status, noting when only part of the item could be read.
pub fn status_text(finding: &Finding, text: Text) -> String {
    let status = text(&format!("audit.status.{}", status_code(finding.status)));
    if finding.partial {
        format!("{status} ({})", text("audit.report.partial"))
    } else {
        status
    }
}

pub fn severity_text(id: &str, text: Text) -> String {
    catalog::find(id).map_or_else(String::new, |item| {
        text(&format!("audit.severity.{}", severity_code(item.severity)))
    })
}

pub fn area_text(area: Area, text: Text) -> String {
    text(&format!("audit.area.{}", area_code(area)))
}

pub fn reason_text(finding: &Finding, text: Text) -> String {
    finding.reason.map_or_else(String::new, |reason| {
        text(&format!("audit.reason.{reason}"))
    })
}

/// Absent settings name nothing, so they are shown even when sensitive.
pub fn hidden(fact: &Fact, options: &Options) -> bool {
    fact.sensitive && !options.include_sensitive && fact.value != FactValue::Missing
}

pub fn value_text(fact: &Fact, text: Text, options: &Options) -> String {
    if hidden(fact, options) {
        return hidden_text(&fact.value, text);
    }
    plain_text(&fact.value, text)
}

/// What stands in for a hidden value: a list keeps its length.
pub fn hidden_text(value: &FactValue, text: Text) -> String {
    let mask = text("audit.report.hidden");
    match value {
        FactValue::List(items) => format!("{mask} ({})", items.len()),
        _ => mask,
    }
}

pub fn plain_text(value: &FactValue, text: Text) -> String {
    match value {
        FactValue::Flag(true) => text("audit.report.yes"),
        FactValue::Flag(false) => text("audit.report.no"),
        FactValue::Number(number) => number.to_string(),
        FactValue::Text(value) => value.clone(),
        FactValue::List(items) if items.is_empty() => text("audit.report.empty"),
        FactValue::List(items) => items.join(", "),
        FactValue::Missing => text("audit.unset"),
    }
}

pub fn evidence(finding: &Finding, text: Text, options: &Options) -> Vec<(String, String)> {
    finding
        .facts
        .iter()
        .map(|fact| {
            (
                text(&format!("audit.fact.{}", fact.key)),
                value_text(fact, text, options),
            )
        })
        .collect()
}

pub fn privilege_text(report: &Report, text: Text) -> String {
    text(if report.elevated {
        "audit.report.privilege.administrator"
    } else {
        "audit.report.privilege.standard"
    })
}

pub fn compliance_text(summary: &Summary) -> String {
    summary
        .compliance()
        .map_or_else(|| "-".to_owned(), |percent| format!("{percent:.1}%"))
}

pub fn os_text(report: &Report) -> String {
    let core = if report.os.server_core {
        ", Server Core"
    } else {
        ""
    };
    format!(
        "{} ({}.{}{core})",
        report.os.name, report.os.build, report.os.revision
    )
}

pub fn partial_count(report: &Report) -> usize {
    report
        .findings
        .iter()
        .filter(|finding| finding.partial)
        .count()
}

/// `YYYY-MM-DDTHH:MM:SSZ` for Unix milliseconds.
pub fn utc(ms: i64) -> String {
    let seconds = ms.div_euclid(1000);
    let (days, rest) = (seconds.div_euclid(86_400), seconds.rem_euclid(86_400));
    // Civil date from a day count, with the year starting in March.
    let day = days + 719_468;
    let era = day.div_euclid(146_097);
    let of_era = day.rem_euclid(146_097);
    let year_of_era = (of_era - of_era / 1460 + of_era / 36_524 - of_era / 146_096) / 365;
    let of_year = of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let shifted = (5 * of_year + 2) / 153;
    let day = of_year - (153 * shifted + 2) / 5 + 1;
    let month = if shifted < 10 {
        shifted + 3
    } else {
        shifted - 9
    };
    let year = year_of_era + era * 400 + i64::from(month <= 2);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z",
        rest / 3600,
        rest % 3600 / 60,
        rest % 60
    )
}

// ---- history -----------------------------------------------------------------

pub fn target_key(id: &str) -> String {
    format!("audit.target.{}", id.replace('.', "_"))
}

pub fn outcome_text(entry: &HistoryEntry, text: Text) -> String {
    let outcome = text(&format!("audit.outcome.{}", entry.result));
    if entry.partial {
        format!("{outcome} ({})", text("audit.report.partlyRemedied"))
    } else {
        outcome
    }
}

pub fn effect_text(effect: Option<&str>, text: Text) -> String {
    effect.map_or_else(String::new, |effect| {
        text(&format!("audit.effect.{effect}"))
    })
}

/// How the item is judged now, after the change.
pub fn status_of(report: &Report, id: &str) -> Option<Status> {
    report
        .findings
        .iter()
        .find(|finding| finding.id == id)
        .map(|finding| finding.status)
}

fn history_json(report: &Report, text: Text, history: &[HistoryEntry]) -> Value {
    history
        .iter()
        .map(|entry| {
            json!({
                "item": entry.item,
                "target": entry.target,
                "setting": text(&target_key(&entry.target)),
                "statusBefore": entry.was,
                "statusAfter": status_of(report, &entry.item),
                "result": entry.result,
                "resultText": outcome_text(entry, text),
                "partial": entry.partial,
                "before": entry.before,
                "after": entry.after,
                "effect": entry.effect,
                "effectText": entry.effect.map(|_| effect_text(entry.effect, text)),
            })
        })
        .collect::<Vec<_>>()
        .into()
}

/// The columns of the history table, in the order HTML and documents show.
pub fn history_headers(text: Text) -> [String; 8] {
    [
        "id",
        "setting",
        "outcome",
        "statusBefore",
        "statusAfter",
        "previousValue",
        "newValue",
        "effect",
    ]
    .map(|column| text(&format!("audit.report.column.{column}")))
}

/// The history table rows, with the same wording as HTML and JSON.
pub fn history_rows(report: &Report, text: Text, history: &[HistoryEntry]) -> Vec<[String; 8]> {
    let status = |status| text(&format!("audit.status.{}", status_code(status)));
    history
        .iter()
        .map(|entry| {
            [
                entry.item.clone(),
                text(&target_key(&entry.target)),
                outcome_text(entry, text),
                status(entry.was),
                status_of(report, &entry.item).map_or_else(String::new, status),
                entry.before.clone(),
                entry.after.clone(),
                effect_text(entry.effect, text),
            ]
        })
        .collect()
}

fn history_html(out: &mut String, report: &Report, text: Text, history: &[HistoryEntry]) {
    let headers = history_headers(text);
    let rows = history_rows(report, text, history)
        .into_iter()
        .map(Vec::from)
        .collect::<Vec<_>>();
    let _ = writeln!(out, "<h2>{}</h2>", escape(&text("audit.report.history")));
    table(out, &headers, &rows);
}

/// The history columns of one CSV row; empty for an item nothing was done to.
pub fn history_cells(id: &str, text: Text, history: &[HistoryEntry]) -> [String; 3] {
    let entries: Vec<&HistoryEntry> = history.iter().filter(|entry| entry.item == id).collect();
    let Some(first) = entries.first() else {
        return Default::default();
    };
    let changes = entries
        .iter()
        .map(|entry| {
            let mut change = format!(
                "{}: {} -> {}",
                text(&target_key(&entry.target)),
                entry.before,
                entry.after
            );
            if entry.effect.is_some() {
                let _ = write!(change, " ({})", effect_text(entry.effect, text));
            }
            change
        })
        .collect::<Vec<_>>()
        .join("; ");
    [
        text(&format!("audit.status.{}", status_code(first.was))),
        outcome_text(first, text),
        changes,
    ]
}

// ---- JSON --------------------------------------------------------------------

/// The serialized report with each finding's wording added. A hidden value is
/// `null` with `"hidden": true`, and a hidden list keeps only its length.
pub fn json(report: &Report, text: Text, options: &Options) -> Value {
    let findings = report
        .findings
        .iter()
        .map(|finding| finding_json(finding, text, options))
        .collect::<Vec<_>>();
    json!({
        "schema": report.schema,
        "standard": report.standard,
        "assetId": options.asset_id,
        "profile": report.profile,
        "os": report.os,
        "domain": report.domain,
        "elevated": report.elevated,
        "checkedAt": report.checked_at,
        "durationMs": report.duration_ms,
        "sensitiveIncluded": options.include_sensitive,
        "disclaimer": text("audit.report.disclaimer"),
        "summary": report.summary,
        "compliance": report.summary.compliance(),
        "partial": partial_count(report),
        "findings": findings,
    })
}

fn finding_json(finding: &Finding, text: Text, options: &Options) -> Value {
    let facts = finding
        .facts
        .iter()
        .map(|fact| {
            let mut entry = json!({
                "key": fact.key,
                "label": text(&format!("audit.fact.{}", fact.key)),
                "sensitive": fact.sensitive,
            });
            if hidden(fact, options) {
                entry["value"] = Value::Null;
                entry["hidden"] = Value::Bool(true);
                if let FactValue::List(items) = &fact.value {
                    entry["count"] = items.len().into();
                }
            } else {
                entry["value"] = json!(fact.value);
            }
            entry
        })
        .collect::<Vec<_>>();
    let mut entry = json!({
        "id": finding.id,
        "status": finding.status,
        "partial": finding.partial,
        "reason": finding.reason,
        "reasonText": finding.reason.map(|_| reason_text(finding, text)),
        "facts": facts,
    });
    if let Some(item) = catalog::find(finding.id) {
        entry["area"] = json!(item.area);
        entry["severity"] = json!(item.severity);
        entry["grade"] = json!(item.grade);
    }
    for field in ["title", "criterion", "remedy", "impact"] {
        entry[field] = text(&title_key(finding.id, field)).into();
    }
    if let Some(value) = exception_text(finding, options) {
        entry["exception"] = value.into();
    }
    entry
}

// ---- CSV ---------------------------------------------------------------------

/// One row per item, UTF-8 with a BOM so spreadsheets read it as such.
pub fn csv(report: &Report, text: Text, options: &Options) -> String {
    csv_rows(report, text, options, &[])
}

fn csv_rows(report: &Report, text: Text, options: &Options, history: &[HistoryEntry]) -> String {
    let mut out = String::from("\u{feff}");
    let headers = [
        "assetId",
        "standard",
        "profile",
        "checkedAt",
        "privilege",
        "id",
        "area",
        "severity",
        "title",
        "status",
        "reason",
        "evidence",
        "criterion",
        "remedy",
        "impact",
        "grade",
    ]
    .map(|column| text(&format!("audit.report.column.{column}")));
    let mut headers = headers.to_vec();
    let exceptions = report
        .findings
        .iter()
        .any(|finding| exception_text(finding, options).is_some());
    if exceptions {
        headers.push(text("audit.report.column.exception"));
    }
    if !history.is_empty() {
        headers.extend(
            ["statusBefore", "outcome", "changes"]
                .map(|column| text(&format!("audit.report.column.{column}"))),
        );
    }
    push_row(&mut out, &headers);
    let asset = options.asset_id.clone().unwrap_or_default();
    let checked_at = utc(report.checked_at);
    let profile = text(&format!(
        "audit.report.profile.{}",
        profile_code(report.profile)
    ));
    let privilege = privilege_text(report, text);
    for finding in &report.findings {
        let item = catalog::find(finding.id);
        let facts = evidence(finding, text, options)
            .into_iter()
            .map(|(label, value)| format!("{label}: {value}"))
            .collect::<Vec<_>>()
            .join("; ");
        let mut row = vec![
            asset.clone(),
            report.standard.to_owned(),
            profile.clone(),
            checked_at.clone(),
            privilege.clone(),
            finding.id.to_owned(),
            item.map_or_else(String::new, |item| area_text(item.area, text)),
            severity_text(finding.id, text),
            text(&title_key(finding.id, "title")),
            status_text(finding, text),
            reason_text(finding, text),
            facts,
            text(&title_key(finding.id, "criterion")),
            text(&title_key(finding.id, "remedy")),
            text(&title_key(finding.id, "impact")),
            item.map_or_else(String::new, |item| {
                text(&format!("audit.grade.{}", grade_code(item.grade)))
            }),
        ];
        if exceptions {
            row.push(exception_text(finding, options).unwrap_or("").to_owned());
        }
        if !history.is_empty() {
            row.extend(history_cells(finding.id, text, history));
        }
        push_row(&mut out, &row);
    }
    out
}

/// Quotes a cell, and marks one a spreadsheet would run as a formula as text.
pub(crate) fn cell(value: &str) -> String {
    let formula = value.starts_with([
        '=', '+', '-', '@', '\t', '\r', '\n', '\u{ff1d}', '\u{ff0b}', '\u{ff0d}', '\u{ff20}',
    ]);
    let guard = if formula { "'" } else { "" };
    format!("\"{guard}{}\"", value.replace('"', "\"\""))
}

pub(crate) fn push_row(out: &mut String, values: &[String]) {
    let row = values.iter().map(|value| cell(value)).collect::<Vec<_>>();
    out.push_str(&row.join(","));
    out.push_str("\r\n");
}

// ---- HTML --------------------------------------------------------------------

/// Filters characters that could disguise a name: control characters and
/// direction overrides become U+FFFD, while newline and tab stay. Documents
/// use the same filter as HTML.
pub fn filter_text(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for character in value.chars() {
        match character {
            '\n' | '\t' => out.push(character),
            '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}' => out.push('\u{fffd}'),
            other if other.is_control() => out.push('\u{fffd}'),
            other => out.push(other),
        }
    }
    out
}

/// Escapes text for element content and quoted attributes. Control and
/// direction-override characters could disguise an account or path name.
pub(crate) fn escape(value: &str) -> String {
    let filtered = filter_text(value);
    let mut out = String::with_capacity(filtered.len());
    for character in filtered.chars() {
        match character {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            other => out.push(other),
        }
    }
    out
}

pub(crate) const STYLE: &str = "\
body{font-family:'Segoe UI','Malgun Gothic','Yu Gothic UI',sans-serif;font-size:14px;line-height:1.5;color:#1b1f24;background:#fff;max-width:980px;margin:0 auto;padding:24px}\
h1{font-size:22px}h2{font-size:18px;margin-top:28px;border-bottom:2px solid #1b1f24;padding-bottom:4px}h3{font-size:15px;margin:0 0 6px}\
table{border-collapse:collapse;width:100%;margin:8px 0}th,td{border:1px solid #c9ced6;padding:4px 8px;text-align:left;vertical-align:top}th{background:#f1f3f6}th,td:first-child{white-space:nowrap}\
dl{display:grid;grid-template-columns:max-content 1fr;gap:2px 12px;margin:0}dt{font-weight:600}dd{margin:0;overflow-wrap:anywhere}\
ul{margin:0;padding-left:18px}.notice{border-left:4px solid #9a6700;background:#fff8e5;padding:6px 12px;margin:8px 0}\
.item{border:1px solid #c9ced6;border-left-width:6px;border-radius:4px;padding:10px 12px;margin:10px 0}\
.good{border-left-color:#1a7f37}.vulnerable{border-left-color:#b42318}.manual{border-left-color:#9a6700}.notApplicable{border-left-color:#8c959f}.unreadable{border-left-color:#57606a}\
.blank{border-bottom:1px solid #8c959f;min-height:2.4em}\
figure{margin:8px 0;break-inside:avoid}img{max-width:100%;border:1px solid #c9ced6}\
@media print{@page{margin:14mm}body{max-width:none;padding:0;font-size:11px}.item,tr{break-inside:avoid}h2,h3{break-after:avoid}thead{display:table-header-group}th,.item,.notice{-webkit-print-color-adjust:exact;print-color-adjust:exact}}";

/// A table whose cells are escaped here.
pub(crate) fn table(out: &mut String, headers: &[String], rows: &[Vec<String>]) {
    out.push_str("<table><thead><tr>");
    for header in headers {
        let _ = write!(out, "<th>{}</th>", escape(header));
    }
    out.push_str("</tr></thead><tbody>");
    for row in rows {
        out.push_str("<tr>");
        for value in row {
            let _ = write!(out, "<td>{}</td>", escape(value));
        }
        out.push_str("</tr>");
    }
    out.push_str("</tbody></table>\n");
}

pub(crate) fn term(out: &mut String, name: &str, value: &str) {
    let _ = write!(out, "<dt>{}</dt><dd>{}</dd>", escape(name), escape(value));
}

fn count_cells(summary: &Summary) -> Vec<String> {
    [
        summary.total,
        summary.good,
        summary.vulnerable,
        summary.manual,
        summary.not_applicable,
        summary.unreadable,
    ]
    .map(|count| count.to_string())
    .to_vec()
}

/// Counts per area or severity, skipping groups without items.
fn breakdown<K: Copy + PartialEq>(
    report: &Report,
    text: Text,
    [heading, column]: [&str; 2],
    groups: &[(K, String)],
    of: impl Fn(&catalog::Item) -> K,
    out: &mut String,
) {
    let mut headers = vec![text(column), text("audit.report.total")];
    for status in [
        "good",
        "vulnerable",
        "manual",
        "notApplicable",
        "unreadable",
    ] {
        headers.push(text(&format!("audit.status.{status}")));
    }
    let rows = groups
        .iter()
        .filter_map(|(key, name)| {
            let summary =
                Summary::of(report.findings.iter().filter(|finding| {
                    catalog::find(finding.id).is_some_and(|item| of(item) == *key)
                }));
            (summary.total > 0).then(|| {
                let mut row = vec![name.clone()];
                row.extend(count_cells(&summary));
                row
            })
        })
        .collect::<Vec<_>>();
    let _ = writeln!(out, "<h2>{}</h2>", escape(&text(heading)));
    table(out, &headers, &rows);
}

pub fn html(report: &Report, text: Text, options: &Options) -> String {
    html_page(report, text, options, &[], &[])
}

fn html_page(
    report: &Report,
    text: Text,
    options: &Options,
    history: &[HistoryEntry],
    pictures: &[(String, Vec<u8>)],
) -> String {
    let label = |key: &str| text(&format!("audit.report.{key}"));
    let mut out = String::from("<!doctype html>\n");
    let _ = write!(
        out,
        "<html lang=\"{}\"><head><meta charset=\"utf-8\">\
         <meta http-equiv=\"Content-Security-Policy\" content=\"default-src 'none'; style-src 'unsafe-inline'; img-src data:\">\
         <meta name=\"viewport\" content=\"width=device-width,initial-scale=1\">\
         <title>{}</title><style>{STYLE}</style></head><body>\n<h1>{}</h1>\n<dl>",
        escape(&label("lang")),
        escape(&label("title")),
        escape(&label("title")),
    );
    term(&mut out, &label("column.standard"), &label("standardName"));
    if let Some(asset) = &options.asset_id {
        term(&mut out, &label("column.assetId"), asset);
    }
    term(
        &mut out,
        &label("column.profile"),
        &label(&format!("profile.{}", profile_code(report.profile))),
    );
    term(
        &mut out,
        &label("column.checkedAt"),
        options
            .checked_at
            .as_deref()
            .unwrap_or(&utc(report.checked_at)),
    );
    term(&mut out, &label("os"), &os_text(report));
    term(
        &mut out,
        &label("domain.label"),
        &label(&format!("domain.{}", domain_code(report.domain))),
    );
    term(
        &mut out,
        &label("column.privilege"),
        &privilege_text(report, text),
    );
    out.push_str("</dl>\n");

    let mut notices = vec!["disclaimer"];
    notices.push(if options.include_sensitive {
        "sensitiveShown"
    } else {
        "sensitiveHidden"
    });
    if !report.elevated {
        notices.push("standardNotice");
    }
    if report.profile == Profile::Server && report.os.build >= SERVER_2025_BUILD {
        notices.push("beyondStandard");
    }
    for notice in notices {
        let _ = writeln!(out, "<p class=\"notice\">{}</p>", escape(&label(notice)));
    }

    // Conclusion first: the totals and what to fix.
    let _ = writeln!(out, "<h2>{}</h2>\n<dl>", escape(&label("summary")));
    term(
        &mut out,
        &label("compliance"),
        &compliance_text(&report.summary),
    );
    term(
        &mut out,
        &label("complianceRule"),
        &label("complianceFormula"),
    );
    term(
        &mut out,
        &label("unreadableCount"),
        &report.summary.unreadable.to_string(),
    );
    term(
        &mut out,
        &label("partialCount"),
        &partial_count(report).to_string(),
    );
    out.push_str("</dl>\n");
    let mut headers = vec![label("total")];
    for status in [
        "good",
        "vulnerable",
        "manual",
        "notApplicable",
        "unreadable",
    ] {
        headers.push(text(&format!("audit.status.{status}")));
    }
    table(&mut out, &headers, &[count_cells(&report.summary)]);
    if !history.is_empty() {
        history_html(&mut out, report, text, history);
    }

    let mut vulnerable = report
        .findings
        .iter()
        .filter(|finding| finding.status == Status::Vulnerable)
        .collect::<Vec<_>>();
    // Stable: catalog order within a severity.
    vulnerable.sort_by_key(|finding| catalog::find(finding.id).map(|item| item.severity));
    let _ = writeln!(out, "<h2>{}</h2>", escape(&label("priority")));
    if vulnerable.is_empty() {
        let _ = writeln!(out, "<p>{}</p>", escape(&label("noVulnerable")));
    } else {
        let headers = ["id", "severity", "title", "remedy"].map(|c| label(&format!("column.{c}")));
        let rows = vulnerable
            .iter()
            .map(|finding| {
                vec![
                    finding.id.to_owned(),
                    severity_text(finding.id, text),
                    text(&title_key(finding.id, "title")),
                    text(&title_key(finding.id, "remedy")),
                ]
            })
            .collect::<Vec<_>>();
        table(&mut out, &headers, &rows);
    }

    let areas = [
        Area::Account,
        Area::Service,
        Area::Patch,
        Area::Log,
        Area::Security,
    ]
    .map(|area| (area, area_text(area, text)));
    breakdown(
        report,
        text,
        ["audit.report.byArea", "audit.report.column.area"],
        &areas,
        |item| item.area,
        &mut out,
    );
    let severities = [Severity::High, Severity::Medium, Severity::Low].map(|severity| {
        (
            severity,
            text(&format!("audit.severity.{}", severity_code(severity))),
        )
    });
    breakdown(
        report,
        text,
        ["audit.report.bySeverity", "audit.report.column.severity"],
        &severities,
        |item| item.severity,
        &mut out,
    );

    let _ = writeln!(out, "<h2>{}</h2>", escape(&label("items")));
    for finding in &report.findings {
        item_html(&mut out, finding, text, options, pictures);
    }
    out.push_str("</body></html>\n");
    out
}

fn base64(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for group in bytes.chunks(3) {
        let joined = group
            .iter()
            .fold(0u32, |joined, byte| joined << 8 | u32::from(*byte))
            << (8 * (3 - group.len()));
        for index in 0..4 {
            out.push(if index <= group.len() {
                DIGITS[(joined >> (18 - 6 * index) & 63) as usize] as char
            } else {
                '='
            });
        }
    }
    out
}

fn item_html(
    out: &mut String,
    finding: &Finding,
    text: Text,
    options: &Options,
    pictures: &[(String, Vec<u8>)],
) {
    let column = |key: &str| text(&format!("audit.report.column.{key}"));
    let _ = write!(
        out,
        "<section class=\"item {}\"><h3>{} {}</h3><dl>",
        status_code(finding.status),
        escape(finding.id),
        escape(&text(&title_key(finding.id, "title"))),
    );
    term(out, &column("status"), &status_text(finding, text));
    if let Some(item) = catalog::find(finding.id) {
        term(out, &column("area"), &area_text(item.area, text));
        term(out, &column("severity"), &severity_text(finding.id, text));
        // The guide's list and its own page disagree on this one.
        if finding.id == "W-47" {
            term(out, &column("note"), &text("audit.report.severityNote"));
        }
        term(
            out,
            &column("grade"),
            &text(&format!("audit.grade.{}", grade_code(item.grade))),
        );
    }
    if finding.reason.is_some() {
        term(out, &column("reason"), &reason_text(finding, text));
    }
    let facts = evidence(finding, text, options);
    if !facts.is_empty() {
        let _ = write!(out, "<dt>{}</dt><dd><ul>", escape(&column("evidence")));
        for (label, value) in facts {
            let _ = write!(out, "<li>{}: {}</li>", escape(&label), escape(&value));
        }
        out.push_str("</ul></dd>");
    }
    for field in ["criterion", "remedy", "impact"] {
        term(out, &column(field), &text(&title_key(finding.id, field)));
    }
    // The guide lets a justified exception count as good: leave room for it.
    if matches!(finding.status, Status::Vulnerable | Status::Manual) {
        match exception_text(finding, options) {
            Some(value) => term(out, &column("exception"), value),
            None => {
                let _ = write!(
                    out,
                    "<dt>{}</dt><dd class=\"blank\"></dd>",
                    escape(&column("exception"))
                );
            }
        }
    }
    out.push_str("</dl>");
    let caption = text("audit.evidence.picture");
    for (item, png) in pictures {
        if item != finding.id {
            continue;
        }
        let _ = write!(
            out,
            "<figure><img alt=\"{}\" src=\"data:image/png;base64,{}\"><figcaption>{}</figcaption></figure>",
            escape(&caption),
            base64(png),
            escape(&caption)
        );
    }
    out.push_str("</section>\n");
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::fs;

    use super::{
        Format, HistoryEntry, Options, base64, cell, escape, filter_text, render,
        render_with_history, render_with_history_and_pictures, save, save_bytes, utc,
    };
    use crate::audit::{
        Domain, Fact, FactValue, Finding, OsInfo, Profile, Report, Status, Summary,
    };

    fn sample() -> Report {
        let findings = vec![
            Finding::new("W-01", Status::Vulnerable)
                .fact(Fact::sensitive(
                    "accounts",
                    FactValue::List(vec![
                        "<script>alert(1)</script>".into(),
                        "secret-user".into(),
                    ]),
                ))
                .fact(Fact::sensitive(
                    "path",
                    FactValue::Text("secret-path".into()),
                ))
                .fact(Fact::new(
                    "name",
                    FactValue::Text("=cmd|'/c calc'!A1".into()),
                )),
        ];
        Report {
            schema: 1,
            standard: "KISA-2026",
            profile: Profile::Server,
            os: OsInfo {
                name: "Windows <Server>".into(),
                build: 26100,
                revision: 1,
                server_core: false,
            },
            domain: Domain::Standalone,
            elevated: false,
            checked_at: 0,
            duration_ms: 1,
            summary: Summary::of(&findings),
            findings,
        }
    }

    #[test]
    fn sensitive_values_are_hidden_in_every_format_by_default() {
        let report = sample();
        let key = |key: &str| key.to_owned();
        for format in [Format::Html, Format::Json, Format::Csv] {
            let out = render(format, &report, &key, &Options::default());
            assert!(!out.contains("secret-"), "{format:?}");
            assert!(!out.contains("alert(1)"), "{format:?}");
            let shown = Options {
                include_sensitive: true,
                ..Options::default()
            };
            let out = render(format, &report, &key, &shown);
            assert!(
                out.contains("secret-user") && out.contains("secret-path"),
                "{format:?}"
            );
        }
        let json: serde_json::Value =
            serde_json::from_str(&render(Format::Json, &report, &key, &Options::default()))
                .unwrap();
        let fact = &json["findings"][0]["facts"][0];
        assert_eq!(fact["hidden"], true);
        assert_eq!(fact["count"], 2);
        assert!(fact["value"].is_null());
    }

    #[test]
    fn every_value_in_the_page_is_escaped() {
        let report = sample();
        let options = Options {
            include_sensitive: true,
            asset_id: Some("\"><img src=x>".into()),
            checked_at: None,
            exceptions: Default::default(),
        };
        let key = |key: &str| format!("<{key}>");
        let page = render(Format::Html, &report, &key, &options);
        assert!(!page.contains("<script") && !page.contains("<img"));
        assert!(!page.contains("<audit.") && !page.contains("<Server>"));
        assert!(page.contains("&lt;script&gt;alert(1)&lt;/script&gt;"));
        assert_eq!(escape("a&b'\u{202e}\u{0}"), "a&amp;b&#39;\u{fffd}\u{fffd}");
    }

    #[test]
    fn cells_that_would_run_as_formulas_become_text() {
        for start in ["=1", "+1", "-1", "@a", "\ta", "\ra"] {
            assert_eq!(cell(start), format!("\"'{start}\""));
        }
        assert_eq!(cell("a=1,\"b\""), "\"a=1,\"\"b\"\"\"");
        let options = Options {
            asset_id: Some("=HYPERLINK(1)".into()),
            ..Options::default()
        };
        let out = render(
            Format::Csv,
            &sample(),
            &|key: &str| key.to_owned(),
            &options,
        );
        assert!(out.starts_with('\u{feff}'));
        assert!(out.contains("\r\n\"'=HYPERLINK(1)\","));
    }

    #[test]
    fn history_is_written_out_and_leaves_a_report_without_it_alone() {
        let report = sample();
        let key = |key: &str| key.to_owned();
        let options = Options::default();
        let history = [HistoryEntry {
            item: "W-01".into(),
            target: "lsa.value".into(),
            was: Status::Vulnerable,
            result: "applied",
            before: "<old>".into(),
            after: "=1+1".into(),
            effect: Some("restart"),
            partial: true,
        }];
        for format in [Format::Html, Format::Json, Format::Csv] {
            let plain = render(format, &report, &key, &options);
            assert_eq!(
                render_with_history(format, &report, &key, &options, &[]),
                plain,
                "{format:?}"
            );
            assert!(!plain.contains("audit.outcome."), "{format:?}");
            let full = render_with_history(format, &report, &key, &options, &history);
            for expected in [
                "audit.outcome.applied",
                "audit.report.partlyRemedied",
                "audit.effect.restart",
                "lsa_value",
            ] {
                assert!(full.contains(expected), "{format:?}: {expected}");
            }
        }
        let page = render_with_history(Format::Html, &report, &key, &options, &history);
        assert!(page.contains("&lt;old&gt;") && !page.contains("<old>"));
        // Every row keeps the same number of cells.
        let sheet = render_with_history(Format::Csv, &report, &key, &options, &history);
        let cells: Vec<usize> = sheet
            .lines()
            .map(|line| line.split("\",\"").count())
            .collect();
        assert!(cells.windows(2).all(|pair| pair[0] == pair[1]), "{cells:?}");
    }

    #[test]
    fn pictures_are_embedded_in_their_item_cards() {
        let report = sample();
        let key = |key: &str| key.to_owned();
        let options = Options::default();
        let png = b"\x89PNG\r\n\x1a\npicture".to_vec();
        let pictures = [("W-01".to_owned(), png)];
        let page =
            render_with_history_and_pictures(Format::Html, &report, &key, &options, &[], &pictures);
        assert_eq!(page.matches("<img ").count(), 1);
        assert_eq!(page.matches("data:image/png;base64,").count(), 1);
        assert!(page.contains("img-src data:"));
        assert_eq!(page.matches("<figure>").count(), 1);
        let without = render(Format::Html, &report, &key, &options);
        assert!(!without.contains("<img "));
        assert_eq!(
            render_with_history_and_pictures(Format::Json, &report, &key, &options, &[], &pictures),
            render_with_history(Format::Json, &report, &key, &options, &[]),
        );
        for (plain, encoded) in [("", ""), ("f", "Zg=="), ("fo", "Zm8="), ("foo", "Zm9v")] {
            assert_eq!(base64(plain.as_bytes()), encoded);
        }
    }

    #[test]
    fn unix_time_becomes_a_utc_date() {
        assert_eq!(utc(0), "1970-01-01T00:00:00Z");
        assert_eq!(utc(951_827_696_000), "2000-02-29T12:34:56Z");
        assert_eq!(utc(1_798_761_599_999), "2026-12-31T23:59:59Z");
    }

    #[test]
    fn an_existing_file_is_only_replaced_when_asked() {
        let directory =
            std::env::temp_dir().join(format!("goodgood-audit-report-{}", std::process::id()));
        fs::create_dir_all(&directory).unwrap();
        let path = directory.join("report.html");
        save(&path, "first", false).unwrap();
        let error = save(&path, "second", false).unwrap_err();
        assert_eq!(error.kind(), std::io::ErrorKind::AlreadyExists);
        assert_eq!(fs::read_to_string(&path).unwrap(), "first");
        // The same file is written, so what it carries stays: its permissions,
        // and this stream standing in for them.
        let stream = directory.join("report.html:mark");
        fs::write(&stream, "kept").unwrap();
        save(&path, "third", true).unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "third");
        assert_eq!(fs::read_to_string(&stream).unwrap(), "kept");
        assert_eq!(fs::read_dir(&directory).unwrap().count(), 1);
        fs::remove_dir_all(&directory).unwrap();
    }

    #[test]
    fn the_character_filter_matches_what_escape_keeps() {
        for value in [
            "plain",
            "a&b<c>\"d\"'e'",
            "line\nline\ttab",
            "bidi \u{202a}\u{202e}\u{2066}\u{2069} end",
            "control \u{0}\u{1}\u{7f} end",
            "한글 <제목>",
        ] {
            let filtered = filter_text(value);
            let escaped = filtered
                .replace('&', "&amp;")
                .replace('<', "&lt;")
                .replace('>', "&gt;")
                .replace('"', "&quot;")
                .replace('\'', "&#39;");
            assert_eq!(escape(value), escaped, "{value:?}");
        }
        assert_eq!(
            filter_text("a\n\tb\u{202e}c\u{0}d"),
            "a\n\tb\u{fffd}c\u{fffd}d"
        );
    }

    #[test]
    fn an_exception_reason_fills_the_field_only_for_vulnerable_and_manual_items() {
        let report = sample();
        let key = |key: &str| format!("[{key}]");
        let mut options = Options {
            exceptions: BTreeMap::from([
                ("W-01".into(), "approved <script> & tested".into()),
                ("W-99".into(), "hidden other item".into()),
            ]),
            ..Options::default()
        };
        let html = render(Format::Html, &report, &key, &options);
        assert!(
            html.contains(
                "[audit.report.column.exception]</dt><dd>approved &lt;script&gt; &amp; tested</dd>"
            ),
            "{html}"
        );
        assert!(!html.contains("hidden other item"));
        assert_eq!(html.matches("class=\"blank\"").count(), 0);
        let json = render(Format::Json, &report, &key, &options);
        assert!(json.contains("\"exception\":\"approved <script> & tested\""));
        assert!(!json.contains("hidden other item"));
        let csv = render(Format::Csv, &report, &key, &options);
        assert!(csv.contains("\"approved <script> & tested\""));
        assert!(!csv.contains("hidden other item"));

        options.exceptions.clear();
        let json = render(Format::Json, &report, &key, &options);
        assert!(!json.contains("\"exception\""));
        let csv = render(Format::Csv, &report, &key, &options);
        assert!(!csv.contains("audit.report.column.exception"));
        let html = render(Format::Html, &report, &key, &options);
        assert_eq!(html.matches("class=\"blank\"").count(), 1);
    }

    #[test]
    #[allow(clippy::permissions_set_readonly_false)]
    fn bytes_are_saved_exactly_and_a_failed_overwrite_keeps_the_old_file() {
        let directory = std::env::temp_dir().join(format!(
            "goodgood-audit-report-bytes-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&directory);
        fs::create_dir_all(&directory).unwrap();
        let path = directory.join("report.hwpx");
        let bytes = [0u8, 1, 2, 0xff, 0xfe];
        save_bytes(&path, &bytes, false).unwrap();
        assert_eq!(fs::read(&path).unwrap(), bytes);
        let error = save_bytes(&path, b"second", false).unwrap_err();
        assert_eq!(error.kind(), std::io::ErrorKind::AlreadyExists);
        assert_eq!(fs::read(&path).unwrap(), bytes);
        save_bytes(&path, b"second", true).unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"second");

        // A read-only target refuses replacement on Windows; either way the
        // file is never left half-written and no temporary file remains.
        let mut permissions = fs::metadata(&path).unwrap().permissions();
        permissions.set_readonly(true);
        fs::set_permissions(&path, permissions).unwrap();
        match save_bytes(&path, b"third", true) {
            Err(_) => assert_eq!(fs::read(&path).unwrap(), b"second"),
            Ok(()) => assert_eq!(fs::read(&path).unwrap(), b"third"),
        }
        let names: Vec<String> = fs::read_dir(&directory)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, ["report.hwpx"]);

        let mut permissions = fs::metadata(&path).unwrap().permissions();
        permissions.set_readonly(false);
        fs::set_permissions(&path, permissions).unwrap();

        // A directory in place of the target cannot be replaced by the file.
        let target = directory.join("target.hwpx");
        fs::create_dir(&target).unwrap();
        assert!(save_bytes(&target, b"x", true).is_err());
        assert!(target.is_dir());
        let remaining: Vec<String> = fs::read_dir(&directory)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(remaining.len(), 2);
        assert!(remaining.iter().all(|name| !name.ends_with(".tmp")));
        fs::remove_dir_all(&directory).unwrap();
    }
}
