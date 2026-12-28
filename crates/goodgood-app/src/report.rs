//! Turns an audit report into the document model and encodes report files.
//!
//! The wording and hiding rules come from `goodgood_core::audit::report` so
//! HTML, JSON, CSV and the document formats show the same report.

use std::fmt;
use std::path::Path;

use goodgood_core::audit::report as core_report;
use goodgood_core::audit::report::{HistoryEntry, Options};
use goodgood_core::audit::{Area, Finding, Profile, Report, Severity, Status, Summary, catalog};
use goodgood_document::{
    Align, Cell, Document, Field, Font, Record, Sheet, Span, Table, Text as DocText,
};

/// The report file formats the program writes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    Html,
    Json,
    Csv,
    Pdf,
    Hwpx,
    Xlsx,
}

impl Format {
    /// Reads a format name such as `html` or `HWPX`, in any case.
    pub fn from_name(name: &str) -> Option<Self> {
        match name.to_ascii_lowercase().as_str() {
            "html" => Some(Self::Html),
            "json" => Some(Self::Json),
            "csv" => Some(Self::Csv),
            "pdf" => Some(Self::Pdf),
            "hwpx" => Some(Self::Hwpx),
            "xlsx" => Some(Self::Xlsx),
            _ => None,
        }
    }

    /// The format a file name asks for by its extension, in any case.
    pub fn from_extension(path: &Path) -> Option<Self> {
        path.extension()
            .and_then(|extension| extension.to_str())
            .and_then(Self::from_name)
    }

    /// The extension and name of the format, without the dot.
    pub fn extension(self) -> &'static str {
        match self {
            Self::Html => "html",
            Self::Json => "json",
            Self::Csv => "csv",
            Self::Pdf => "pdf",
            Self::Hwpx => "hwpx",
            Self::Xlsx => "xlsx",
        }
    }

    /// Whether the format is a document rather than text.
    pub fn is_document(self) -> bool {
        matches!(self, Self::Pdf | Self::Hwpx | Self::Xlsx)
    }

    /// The core text format, for the three text formats.
    pub fn core(self) -> Option<core_report::Format> {
        match self {
            Self::Html => Some(core_report::Format::Html),
            Self::Json => Some(core_report::Format::Json),
            Self::Csv => Some(core_report::Format::Csv),
            Self::Pdf | Self::Hwpx | Self::Xlsx => None,
        }
    }
}

/// The bytes of an encoded report and what could not be drawn exactly.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Output {
    pub bytes: Vec<u8>,
    /// Characters drawn as an empty box because no font had a glyph for them.
    pub missing_glyphs: usize,
}

/// Why a report could not be encoded.
#[derive(Debug)]
pub enum Error {
    Io(std::io::Error),
    Document(goodgood_document::Error),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(error) => write!(f, "{error}"),
            Self::Document(error) => write!(f, "{error}"),
        }
    }
}

impl std::error::Error for Error {}

impl From<std::io::Error> for Error {
    fn from(error: std::io::Error) -> Self {
        Self::Io(error)
    }
}

impl From<goodgood_document::Error> for Error {
    fn from(error: goodgood_document::Error) -> Self {
        Self::Document(error)
    }
}

/// First Windows Server 2025 build; the guide's server items stop at 2022.
const SERVER_2025_BUILD: u32 = 26100;

fn filtered(value: &str) -> String {
    core_report::filter_text(value)
}

fn doc_text(value: &str) -> DocText {
    DocText::plain(filtered(value))
}

fn bold_text(value: &str) -> DocText {
    DocText::from(vec![Span::bold(filtered(value))])
}

fn field(label: &str, value: &str) -> Field {
    Field::new(filtered(label), doc_text(value))
}

fn cell(value: &str) -> Cell {
    Cell::new(doc_text(value))
}

fn end_cell(value: &str) -> Cell {
    Cell::aligned(doc_text(value), Align::End)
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

fn status_headers(text: core_report::Text) -> Vec<Cell> {
    [
        "good",
        "vulnerable",
        "manual",
        "notApplicable",
        "unreadable",
    ]
    .iter()
    .map(|status| cell(&text(&format!("audit.status.{status}"))))
    .collect()
}

/// The document model in the order of the HTML report: the summary and
/// breakdowns, each item as a record, and the history when there is one.
pub fn document(
    report: &Report,
    text: core_report::Text,
    options: &Options,
    history: &[HistoryEntry],
    font: Font,
) -> Document {
    let report_label = |key: &str| filtered(&text(&format!("audit.report.{key}")));
    let column = |key: &str| filtered(&text(&format!("audit.report.column.{key}")));
    let title = report_label("title");
    let checked_at = options
        .checked_at
        .clone()
        .unwrap_or_else(|| core_report::utc(report.checked_at));
    // Document metadata keeps an ISO moment; a localized display time falls
    // back to the check's UTC time so the spreadsheet writer can read it.
    let metadata_time = if goodgood_document::text::instant(&checked_at).is_some() {
        checked_at.clone()
    } else {
        core_report::utc(report.checked_at)
    };
    let mut document = Document::new(
        title.clone(),
        goodgood_core::i18n::locale().tag(),
        filtered(&metadata_time),
        font,
    );
    document.header = Some(doc_text(&title));
    document.footer = Some(doc_text(&report_label("standardName")));

    {
        let sheet = document.sheet(report_label("summary"));
        let mut fields = vec![field(
            &report_label("column.standard"),
            &report_label("standardName"),
        )];
        if let Some(asset) = &options.asset_id {
            fields.push(field(&report_label("column.assetId"), asset));
        }
        fields.push(field(
            &report_label("column.profile"),
            &text(&format!(
                "audit.report.profile.{}",
                core_report::profile_code(report.profile)
            )),
        ));
        fields.push(field(&report_label("column.checkedAt"), &checked_at));
        fields.push(field(&report_label("os"), &core_report::os_text(report)));
        fields.push(field(
            &report_label("domain.label"),
            &text(&format!(
                "audit.report.domain.{}",
                core_report::domain_code(report.domain)
            )),
        ));
        fields.push(field(
            &report_label("column.privilege"),
            &core_report::privilege_text(report, text),
        ));
        sheet.fields(fields);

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
            sheet.notice(doc_text(&report_label(notice)));
        }

        sheet.heading(2, doc_text(&report_label("summary")));
        sheet.fields(vec![
            field(
                &report_label("compliance"),
                &core_report::compliance_text(&report.summary),
            ),
            field(
                &report_label("complianceRule"),
                &report_label("complianceFormula"),
            ),
            field(
                &report_label("unreadableCount"),
                &report.summary.unreadable.to_string(),
            ),
            field(
                &report_label("partialCount"),
                &core_report::partial_count(report).to_string(),
            ),
        ]);
        let mut headers = vec![cell(&report_label("total"))];
        headers.extend(status_headers(text));
        let row = count_cells(&report.summary)
            .iter()
            .map(|count| end_cell(count))
            .collect();
        sheet.table(Table {
            header: headers,
            rows: vec![row],
        });

        let mut vulnerable = report
            .findings
            .iter()
            .filter(|finding| finding.status == Status::Vulnerable)
            .collect::<Vec<_>>();
        // Stable: catalog order within a severity.
        vulnerable.sort_by_key(|finding| catalog::find(finding.id).map(|item| item.severity));
        sheet.heading(2, doc_text(&report_label("priority")));
        if vulnerable.is_empty() {
            sheet.paragraph(doc_text(&report_label("noVulnerable")));
        } else {
            let headers = ["id", "severity", "title", "remedy"]
                .map(|key| cell(&column(key)))
                .to_vec();
            let rows = vulnerable
                .iter()
                .map(|finding| {
                    vec![
                        cell(finding.id),
                        cell(&core_report::severity_text(finding.id, text)),
                        cell(&text(&core_report::title_key(finding.id, "title"))),
                        cell(&text(&core_report::title_key(finding.id, "remedy"))),
                    ]
                })
                .collect();
            sheet.table(Table {
                header: headers,
                rows,
            });
        }

        let areas = [
            Area::Account,
            Area::Service,
            Area::Patch,
            Area::Log,
            Area::Security,
        ]
        .map(|area| (area, core_report::area_text(area, text)));
        breakdown(
            sheet,
            report,
            text,
            &report_label("byArea"),
            &column("area"),
            &areas,
            |item| item.area,
        );
        let severities = [Severity::High, Severity::Medium, Severity::Low].map(|severity| {
            (
                severity,
                text(&format!(
                    "audit.severity.{}",
                    core_report::severity_code(severity)
                )),
            )
        });
        breakdown(
            sheet,
            report,
            text,
            &report_label("bySeverity"),
            &column("severity"),
            &severities,
            |item| item.severity,
        );
    }

    {
        let sheet = document.sheet(report_label("items"));
        let records = report
            .findings
            .iter()
            .map(|finding| item_record(finding, text, options))
            .collect();
        sheet.records(column("title"), records);
    }

    if !history.is_empty() {
        let sheet = document.sheet(report_label("history"));
        let headers = core_report::history_headers(text)
            .iter()
            .map(|header| cell(header))
            .collect();
        let rows = core_report::history_rows(report, text, history)
            .iter()
            .map(|row| row.iter().map(|value| cell(value)).collect())
            .collect();
        sheet.table(Table {
            header: headers,
            rows,
        });
    }

    document
}

/// Counts per area or severity, skipping groups without items.
fn breakdown<K: Copy + PartialEq>(
    sheet: &mut Sheet,
    report: &Report,
    text: core_report::Text,
    heading: &str,
    column: &str,
    groups: &[(K, String)],
    of: impl Fn(&catalog::Item) -> K,
) {
    let mut headers = vec![cell(column), cell(&text("audit.report.total"))];
    headers.extend(status_headers(text));
    let rows = groups
        .iter()
        .filter_map(|(key, name)| {
            let summary =
                Summary::of(report.findings.iter().filter(|finding| {
                    catalog::find(finding.id).is_some_and(|item| of(item) == *key)
                }));
            (summary.total > 0).then(|| {
                let mut row = vec![cell(name)];
                row.extend(count_cells(&summary).iter().map(|count| end_cell(count)));
                row
            })
        })
        .collect();
    sheet.heading(2, doc_text(heading));
    sheet.table(Table {
        header: headers,
        rows,
    });
}

fn item_record(finding: &Finding, text: core_report::Text, options: &Options) -> Record {
    let column = |key: &str| filtered(&text(&format!("audit.report.column.{key}")));
    let title = format!(
        "{} {}",
        finding.id,
        text(&core_report::title_key(finding.id, "title"))
    );
    let mut record = Record::new(bold_text(&title));
    record = record.field(
        column("status"),
        doc_text(&core_report::status_text(finding, text)),
    );
    if let Some(item) = catalog::find(finding.id) {
        record = record.field(
            column("area"),
            doc_text(&core_report::area_text(item.area, text)),
        );
        record = record.field(
            column("severity"),
            doc_text(&core_report::severity_text(finding.id, text)),
        );
        // The guide's list and its own page disagree on this one.
        if finding.id == "W-47" {
            record = record.field(column("note"), doc_text(&text("audit.report.severityNote")));
        }
        record = record.field(
            column("grade"),
            doc_text(&text(&format!(
                "audit.grade.{}",
                core_report::grade_code(item.grade)
            ))),
        );
    }
    if finding.reason.is_some() {
        record = record.field(
            column("reason"),
            doc_text(&core_report::reason_text(finding, text)),
        );
    }
    let facts = core_report::evidence(finding, text, options);
    if !facts.is_empty() {
        let items = facts
            .into_iter()
            .map(|(label, value)| doc_text(&format!("{label}: {value}")))
            .collect();
        record.list = Some((column("evidence"), items));
    }
    for name in ["criterion", "remedy", "impact"] {
        record = record.field(
            column(name),
            doc_text(&text(&core_report::title_key(finding.id, name))),
        );
    }
    // The guide lets a justified exception count as good: leave room for it.
    if matches!(finding.status, Status::Vulnerable | Status::Manual) {
        record.blank = Some(column("exception"));
    }
    record
}

/// Encodes the report in the format. Text formats match the core renderers;
/// document formats go through the document encoder.
pub fn encode(
    format: Format,
    report: &Report,
    text: core_report::Text,
    options: &Options,
    history: &[HistoryEntry],
    font: Font,
) -> Result<Output, Error> {
    if let Some(core) = format.core() {
        let rendered = core_report::render_with_history(core, report, text, options, history);
        return Ok(Output {
            bytes: rendered.into_bytes(),
            missing_glyphs: 0,
        });
    }
    let document = document(report, text, options, history, font);
    let document_format = match format {
        Format::Pdf => goodgood_document::Format::Pdf,
        Format::Hwpx => goodgood_document::Format::Hwpx,
        Format::Xlsx => goodgood_document::Format::Xlsx,
        Format::Html | Format::Json | Format::Csv => unreachable!("handled above"),
    };
    let (bytes, notes) = goodgood_document::encode_with_notes(document_format, &document)?;
    Ok(Output {
        bytes,
        missing_glyphs: notes.missing_glyphs,
    })
}

#[cfg(test)]
mod tests {
    use std::io::Read;
    use std::path::Path;

    use goodgood_core::audit::{
        Domain, Fact, FactValue, Finding, OsInfo, Profile, Report, SCHEMA, STANDARD, Status,
        Summary,
    };
    use goodgood_document::{Block, Font, Text as DocText};
    use sha2::{Digest, Sha256};

    use super::Format;
    use super::{document, encode};

    const SECRET: &str = "SECRET-ACCOUNT";
    const PATH: &str = "C:\\Users\\secret-user";

    fn sample() -> Report {
        let findings = vec![
            Finding::new("W-01", Status::Vulnerable)
                .because("passwordStrengthUnknown")
                .fact(Fact::sensitive(
                    "administratorName",
                    FactValue::Text(SECRET.to_owned()),
                ))
                .fact(Fact::sensitive("path", FactValue::Text(PATH.to_owned())))
                .fact(Fact::new(
                    "logsNotOverwritten",
                    FactValue::Text("none".into()),
                )),
            Finding::new("W-02", Status::Good)
                .fact(Fact::new("guestEnabled", FactValue::Flag(false))),
            Finding::new("W-03", Status::Manual).partial(),
            Finding::new("W-47", Status::Unreadable),
        ];
        Report {
            schema: SCHEMA,
            standard: STANDARD,
            profile: Profile::Server,
            os: OsInfo {
                name: "Windows Server".to_owned(),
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

    fn lookup(key: &str) -> String {
        key.to_owned()
    }

    /// Reads every part of a ZIP archive, inflating deflated entries.
    fn zip_parts(bytes: &[u8]) -> Vec<(String, Vec<u8>)> {
        let eocd = (0..bytes.len().saturating_sub(3))
            .rev()
            .find(|&index| bytes[index..index + 4] == [0x50, 0x4b, 0x05, 0x06])
            .expect("end of central directory");
        let entries = u16::from_le_bytes(bytes[eocd + 10..eocd + 12].try_into().unwrap()) as usize;
        let mut offset =
            u32::from_le_bytes(bytes[eocd + 16..eocd + 20].try_into().unwrap()) as usize;
        let mut out = Vec::new();
        for _ in 0..entries {
            assert_eq!(bytes[offset..offset + 4], [0x50, 0x4b, 0x01, 0x02]);
            let method = u16::from_le_bytes(bytes[offset + 10..offset + 12].try_into().unwrap());
            let compressed =
                u32::from_le_bytes(bytes[offset + 20..offset + 24].try_into().unwrap()) as usize;
            let name_len =
                u16::from_le_bytes(bytes[offset + 28..offset + 30].try_into().unwrap()) as usize;
            let extra_len =
                u16::from_le_bytes(bytes[offset + 30..offset + 32].try_into().unwrap()) as usize;
            let comment_len =
                u16::from_le_bytes(bytes[offset + 32..offset + 34].try_into().unwrap()) as usize;
            let local =
                u32::from_le_bytes(bytes[offset + 42..offset + 46].try_into().unwrap()) as usize;
            let name =
                String::from_utf8(bytes[offset + 46..offset + 46 + name_len].to_vec()).unwrap();
            assert_eq!(bytes[local..local + 4], [0x50, 0x4b, 0x03, 0x04]);
            let local_name_len =
                u16::from_le_bytes(bytes[local + 26..local + 28].try_into().unwrap()) as usize;
            let local_extra_len =
                u16::from_le_bytes(bytes[local + 28..local + 30].try_into().unwrap()) as usize;
            let start = local + 30 + local_name_len + local_extra_len;
            let data = &bytes[start..start + compressed];
            let raw = match method {
                0 => data.to_vec(),
                8 => {
                    let mut inflated = Vec::new();
                    flate2::read::DeflateDecoder::new(data)
                        .read_to_end(&mut inflated)
                        .expect("deflated part");
                    inflated
                }
                other => panic!("unexpected compression {other}"),
            };
            out.push((name, raw));
            offset += 46 + name_len + extra_len + comment_len;
        }
        out
    }

    fn push_text(out: &mut String, text: &DocText) {
        out.push_str(&text.flat());
        out.push('\n');
    }

    fn all_text(document: &goodgood_document::Document) -> String {
        let mut out = String::new();
        for sheet in &document.sheets {
            for block in &sheet.blocks {
                match block {
                    Block::Heading(_, text) => push_text(&mut out, text),
                    Block::Fields(fields) => {
                        for field in fields {
                            out.push_str(&field.label);
                            out.push('\n');
                            push_text(&mut out, &field.value);
                        }
                    }
                    Block::Paragraph(paragraph) => push_text(&mut out, &paragraph.text),
                    Block::List(items) => {
                        for item in items {
                            push_text(&mut out, item);
                        }
                    }
                    Block::Table(table) => {
                        for cell in &table.header {
                            push_text(&mut out, &cell.text);
                        }
                        for row in &table.rows {
                            for cell in row {
                                push_text(&mut out, &cell.text);
                            }
                        }
                    }
                    Block::Records(records) => {
                        out.push_str(&records.title);
                        out.push('\n');
                        for record in &records.items {
                            push_text(&mut out, &record.title);
                            for field in &record.fields {
                                out.push_str(&field.label);
                                out.push('\n');
                                push_text(&mut out, &field.value);
                            }
                            if let Some((label, items)) = &record.list {
                                out.push_str(label);
                                out.push('\n');
                                for item in items {
                                    push_text(&mut out, item);
                                }
                            }
                            if let Some(blank) = &record.blank {
                                out.push_str(blank);
                                out.push('\n');
                            }
                        }
                    }
                    Block::PageBreak => {}
                }
            }
        }
        out
    }

    #[test]
    fn formats_map_names_and_extensions() {
        assert_eq!(Format::from_name("HTML"), Some(Format::Html));
        assert_eq!(Format::from_name("json"), Some(Format::Json));
        assert_eq!(Format::from_name("Csv"), Some(Format::Csv));
        assert_eq!(Format::from_name("pdf"), Some(Format::Pdf));
        assert_eq!(Format::from_name("HwPx"), Some(Format::Hwpx));
        assert_eq!(Format::from_name("xlsx"), Some(Format::Xlsx));
        assert_eq!(Format::from_name("docx"), None);
        assert_eq!(
            Format::from_extension(Path::new("report.HWPX")),
            Some(Format::Hwpx)
        );
        assert_eq!(
            Format::from_extension(Path::new("report.xlsx")),
            Some(Format::Xlsx)
        );
        assert_eq!(
            Format::from_extension(Path::new("report.pdf")),
            Some(Format::Pdf)
        );
        assert_eq!(Format::from_extension(Path::new("report")), None);
        assert_eq!(Format::from_extension(Path::new("report.txt")), None);
        assert_eq!(Format::Xlsx.extension(), "xlsx");
        assert!(Format::Pdf.is_document() && Format::Hwpx.is_document());
        assert!(Format::Xlsx.is_document());
        assert!(!Format::Html.is_document() && !Format::Csv.is_document());
        assert!(Format::Html.core().is_some() && Format::Json.core().is_some());
        assert!(Format::Csv.core().is_some());
        assert!(Format::Pdf.core().is_none() && Format::Hwpx.core().is_none());
        assert!(Format::Xlsx.core().is_none());
    }

    #[test]
    fn documents_hide_sensitive_values_unless_asked() {
        let report = sample();
        let options = goodgood_core::audit::report::Options::default();
        let hidden_document = document(&report, &lookup, &options, &[], Font::System);
        let hidden = all_text(&hidden_document);
        assert!(!hidden.contains(SECRET), "{hidden}");
        assert!(!hidden.contains(PATH), "{hidden}");
        let shown_options = goodgood_core::audit::report::Options {
            include_sensitive: true,
            ..options
        };
        let shown_document = document(&report, &lookup, &shown_options, &[], Font::System);
        let shown = all_text(&shown_document);
        assert!(shown.contains(SECRET) && shown.contains(PATH), "{shown}");
    }

    #[test]
    fn encoded_documents_keep_sensitive_values_out_of_every_part() {
        let report = sample();
        let key = lookup;
        let options = goodgood_core::audit::report::Options::default();
        for format in [Format::Hwpx, Format::Xlsx] {
            let hidden = encode(format, &report, &key, &options, &[], Font::System).unwrap();
            let parts = zip_parts(&hidden.bytes);
            assert!(!parts.is_empty(), "{format:?}");
            for (name, data) in &parts {
                let content = String::from_utf8_lossy(data);
                assert!(
                    !content.contains(SECRET) && !content.contains("secret-user"),
                    "{format:?} {name}"
                );
            }
            let shown_options = goodgood_core::audit::report::Options {
                include_sensitive: true,
                ..options.clone()
            };
            let shown = encode(format, &report, &key, &shown_options, &[], Font::System).unwrap();
            let parts = zip_parts(&shown.bytes);
            let found = parts.iter().any(|(_, data)| {
                let content = String::from_utf8_lossy(data);
                content.contains(SECRET) && content.contains("secret-user")
            });
            assert!(found, "{format:?}");
            assert_eq!(hidden.missing_glyphs, 0);
        }
    }

    #[test]
    fn the_same_report_encodes_to_the_same_bytes() {
        let report = sample();
        let options = goodgood_core::audit::report::Options {
            include_sensitive: true,
            asset_id: Some("SRV-7".into()),
            checked_at: Some("2026-12-28T09:30:07Z".into()),
        };
        for format in [
            Format::Html,
            Format::Json,
            Format::Csv,
            Format::Hwpx,
            Format::Xlsx,
        ] {
            let first = encode(format, &report, &lookup, &options, &[], Font::System).unwrap();
            let second = encode(format, &report, &lookup, &options, &[], Font::System).unwrap();
            assert_eq!(
                Sha256::digest(&first.bytes),
                Sha256::digest(&second.bytes),
                "{format:?}"
            );
        }
    }

    #[test]
    fn the_history_sheet_appears_only_with_history() {
        let report = sample();
        let options = goodgood_core::audit::report::Options::default();
        let plain = document(&report, &lookup, &options, &[], Font::System);
        assert_eq!(plain.sheets.len(), 2);
        let history = [goodgood_core::audit::report::HistoryEntry {
            item: "W-01".into(),
            target: "lsa.value".into(),
            was: Status::Vulnerable,
            result: "applied",
            before: "old".into(),
            after: "new".into(),
            effect: Some("restart"),
            partial: true,
        }];
        let with_history = document(&report, &lookup, &options, &history, Font::System);
        assert_eq!(with_history.sheets.len(), 3);
        let text = all_text(&with_history);
        assert!(text.contains("W-01") && text.contains("old") && text.contains("new"));
        let encoded = encode(
            Format::Xlsx,
            &report,
            &lookup,
            &options,
            &history,
            Font::System,
        )
        .unwrap();
        let workbook = zip_parts(&encoded.bytes)
            .into_iter()
            .find(|(name, _)| name == "xl/workbook.xml")
            .map(|(_, data)| String::from_utf8(data).unwrap())
            .expect("workbook");
        assert_eq!(workbook.matches("<sheet ").count(), 3);
        let encoded = encode(Format::Xlsx, &report, &lookup, &options, &[], Font::System).unwrap();
        let workbook = zip_parts(&encoded.bytes)
            .into_iter()
            .find(|(name, _)| name == "xl/workbook.xml")
            .map(|(_, data)| String::from_utf8(data).unwrap())
            .expect("workbook");
        assert_eq!(workbook.matches("<sheet ").count(), 2);
    }

    #[test]
    fn text_formats_match_the_core_renderers() {
        let report = sample();
        let options = goodgood_core::audit::report::Options::default();
        for (format, core) in [
            (Format::Html, goodgood_core::audit::report::Format::Html),
            (Format::Json, goodgood_core::audit::report::Format::Json),
            (Format::Csv, goodgood_core::audit::report::Format::Csv),
        ] {
            let output = encode(format, &report, &lookup, &options, &[], Font::System).unwrap();
            let expected = goodgood_core::audit::report::render(core, &report, &lookup, &options);
            assert_eq!(output.bytes, expected.into_bytes(), "{format:?}");
            assert_eq!(output.missing_glyphs, 0);
        }
    }

    #[test]
    fn a_localized_checked_time_falls_back_to_utc_for_metadata() {
        let report = sample();
        let options = goodgood_core::audit::report::Options {
            checked_at: Some("12/28/2026 5:06:15 PM (UTC+09:00)".into()),
            ..Default::default()
        };
        let built = document(&report, &lookup, &options, &[], Font::System);
        assert_eq!(built.checked_at, "1970-01-01T00:00:00Z");
        assert!(encode(Format::Xlsx, &report, &lookup, &options, &[], Font::System).is_ok());
        let iso = goodgood_core::audit::report::Options {
            checked_at: Some("2026-12-28T09:30:07Z".into()),
            ..Default::default()
        };
        let built = document(&report, &lookup, &iso, &[], Font::System);
        assert_eq!(built.checked_at, "2026-12-28T09:30:07Z");
    }
}
