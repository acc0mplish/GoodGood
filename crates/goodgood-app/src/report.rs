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
    Accent, Align, Cell, Document, Field, Font, Record, Sheet, Span, Table, Text as DocText,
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
/// `pictures` holds PNG bytes by item number; the pictures of an item go into
/// its record in the order given.
pub fn document(
    report: &Report,
    text: core_report::Text,
    options: &Options,
    history: &[HistoryEntry],
    pictures: &[(String, Vec<u8>)],
    font: Font,
) -> Document {
    let report_label = |key: &str| filtered(&text(&format!("audit.report.{key}")));
    let column = |key: &str| filtered(&text(&format!("audit.report.column.{key}")));
    let title = report_label("title");
    let checked_at = options
        .checked_at
        .clone()
        .unwrap_or_else(|| core_report::utc(report.checked_at));
    // Metadata always comes from the report's own UTC time; a localized
    // display string belongs only in the field.
    let mut document = Document::new(
        title.clone(),
        goodgood_core::i18n::locale().tag(),
        core_report::utc(report.checked_at),
        font,
    );
    document.header = Some(doc_text(&title));
    document.footer = Some(doc_text(&report_label("standardName")));

    {
        let sheet = document.sheet(report_label("summary"));
        sheet.heading(1, doc_text(&title));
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
        sheet.heading(2, doc_text(&report_label("items")));
        let records = report
            .findings
            .iter()
            .map(|finding| item_record(finding, text, options, pictures))
            .collect();
        sheet.records(column("title"), records);
    }

    if !history.is_empty() {
        let sheet = document.sheet(report_label("history"));
        sheet.heading(2, doc_text(&report_label("history")));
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

fn item_record(
    finding: &Finding,
    text: core_report::Text,
    options: &Options,
    pictures: &[(String, Vec<u8>)],
) -> Record {
    let column = |key: &str| filtered(&text(&format!("audit.report.column.{key}")));
    let title = format!(
        "{} {}",
        finding.id,
        text(&core_report::title_key(finding.id, "title"))
    );
    let accent = match finding.status {
        Status::Good => Accent::Good,
        Status::Vulnerable => Accent::Vulnerable,
        Status::Manual => Accent::Manual,
        Status::NotApplicable => Accent::NotApplicable,
        Status::Unreadable => Accent::Unreadable,
    };
    let mut record = Record::new(bold_text(&title)).accent(accent);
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
        record = record.list(column("evidence"), items);
    }
    for name in ["criterion", "remedy", "impact"] {
        record = record.field(
            column(name),
            doc_text(&text(&core_report::title_key(finding.id, name))),
        );
    }
    // The guide lets a justified exception count as good: leave room for it,
    // with what the user wrote when there is a reason.
    if matches!(finding.status, Status::Vulnerable | Status::Manual) {
        match options
            .exceptions
            .get(finding.id)
            .map(String::as_str)
            .filter(|value| !value.trim().is_empty())
        {
            Some(value) => {
                record = record.field(column("exception"), doc_text(value));
            }
            None => record = record.blank(column("exception")),
        }
    }
    let caption = doc_text(&text("audit.evidence.picture"));
    for (item, png) in pictures {
        if item == finding.id {
            record = record.picture(png.clone(), Some(caption.clone()));
        }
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
    pictures: &[(String, Vec<u8>)],
    font: Font,
) -> Result<Output, Error> {
    if let Some(core) = format.core() {
        let rendered = core_report::render_with_history_and_pictures(
            core, report, text, options, history, pictures,
        );
        return Ok(Output {
            bytes: rendered.into_bytes(),
            missing_glyphs: 0,
        });
    }
    let document = document(report, text, options, history, pictures, font);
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
    use std::collections::BTreeMap;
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

    fn find_bytes(haystack: &[u8], needle: &[u8], from: usize) -> Option<usize> {
        haystack
            .get(from..)?
            .windows(needle.len())
            .position(|window| window == needle)
            .map(|position| position + from)
    }

    fn rfind_bytes(haystack: &[u8], needle: &[u8]) -> Option<usize> {
        if needle.is_empty() || haystack.len() < needle.len() {
            return None;
        }
        (0..=haystack.len() - needle.len())
            .rev()
            .find(|&start| &haystack[start..start + needle.len()] == needle)
    }

    fn pdf_objects(bytes: &[u8]) -> BTreeMap<usize, Vec<u8>> {
        let startxref = rfind_bytes(bytes, b"startxref").expect("startxref");
        let rest = std::str::from_utf8(&bytes[startxref + 9..]).expect("trailer");
        let xref: usize = rest
            .trim()
            .lines()
            .next()
            .expect("xref offset")
            .trim()
            .parse()
            .expect("xref number");
        let after = &bytes[xref + 5..];
        let line_end = after
            .iter()
            .position(|&byte| byte == b'\n')
            .expect("xref header");
        let header = std::str::from_utf8(&after[..line_end]).expect("xref header utf8");
        let count: usize = header[2..].parse().expect("object count");
        let mut position = xref + 5 + line_end + 1 + 20;
        let mut offsets = Vec::new();
        for id in 1..count {
            let entry = &bytes[position..position + 20];
            let offset: usize = std::str::from_utf8(&entry[..10])
                .expect("offset text")
                .parse()
                .expect("offset");
            offsets.push((id, offset));
            position += 20;
        }
        let mut objects = BTreeMap::new();
        for (index, (id, offset)) in offsets.iter().enumerate() {
            let header = format!("{id} 0 obj\n");
            let body_start = offset + header.len();
            let body_end = offsets
                .get(index + 1)
                .map(|(_, next)| *next)
                .unwrap_or(xref);
            let slice = &bytes[body_start..body_end];
            let body = slice
                .strip_suffix(b"\nendobj\n")
                .expect("object ends with endobj");
            objects.insert(*id, body.to_vec());
        }
        objects
    }

    fn pdf_stream(object: &[u8]) -> Vec<u8> {
        let marker = b"\nstream\n";
        let start = find_bytes(object, marker, 0).expect("stream marker");
        let end = rfind_bytes(object, b"\nendstream").expect("endstream marker");
        let payload = &object[start + marker.len()..end];
        if find_bytes(&object[..start], b"/Filter /FlateDecode", 0).is_some() {
            let mut out = Vec::new();
            flate2::read::ZlibDecoder::new(payload)
                .read_to_end(&mut out)
                .expect("inflate stream");
            out
        } else {
            payload.to_vec()
        }
    }

    fn pdf_ref(object: &[u8], key: &[u8]) -> usize {
        let start = find_bytes(object, key, 0).expect("reference key") + key.len();
        let rest = &object[start..];
        let mut end = 0;
        while rest.get(end).is_some_and(u8::is_ascii_digit) {
            end += 1;
        }
        std::str::from_utf8(&rest[..end])
            .expect("reference digits")
            .parse()
            .expect("reference number")
    }

    fn pdf_tounicode(cmap: &[u8]) -> BTreeMap<u16, char> {
        let text = std::str::from_utf8(cmap).expect("cmap utf8");
        let mut map = BTreeMap::new();
        let mut in_block = false;
        for line in text.lines() {
            let line = line.trim();
            if line.ends_with("beginbfchar") {
                in_block = true;
                continue;
            }
            if line.starts_with("endbfchar") {
                in_block = false;
                continue;
            }
            if !in_block {
                continue;
            }
            let mut parts = line.split("> <");
            let Some(first) = parts.next() else { continue };
            let Some(second) = parts.next() else { continue };
            let source = first.trim_start_matches('<').trim_end_matches('>');
            let target = second.trim_end_matches('>');
            let Ok(gid) = u16::from_str_radix(source, 16) else {
                continue;
            };
            let mut units = Vec::new();
            let mut valid = true;
            for chunk in target.as_bytes().chunks(4) {
                let Ok(part) = std::str::from_utf8(chunk) else {
                    valid = false;
                    break;
                };
                let Ok(unit) = u16::from_str_radix(part, 16) else {
                    valid = false;
                    break;
                };
                units.push(unit);
            }
            if !valid {
                continue;
            }
            let Ok(decoded) = String::from_utf16(&units) else {
                continue;
            };
            let mut chars = decoded.chars();
            if let (Some(ch), None) = (chars.next(), chars.next()) {
                map.insert(gid, ch);
            }
        }
        map
    }

    /// The drawn text of every page in content order, decoded with ToUnicode.
    fn pdf_page_texts(bytes: &[u8]) -> Vec<String> {
        let objects = pdf_objects(bytes);
        let pages = String::from_utf8_lossy(objects.get(&2).expect("page tree")).into_owned();
        let kids_start = pages.find("/Kids [").expect("kids start") + "/Kids [".len();
        let kids_end = pages[kids_start..].find(']').expect("kids end") + kids_start;
        let page_ids: Vec<usize> = pages[kids_start..kids_end]
            .split_whitespace()
            .filter_map(|token| token.parse::<usize>().ok())
            .filter(|id| *id > 0)
            .collect();
        let mut out = Vec::new();
        for page_id in page_ids {
            let page = objects.get(&page_id).expect("page object");
            let page_text = String::from_utf8_lossy(page).into_owned();
            let fonts_start =
                page_text.find("/Font << ").expect("font resources") + "/Font << ".len();
            let fonts_end = page_text[fonts_start..]
                .find(" >>")
                .expect("font resources end")
                + fonts_start;
            let mut maps: BTreeMap<String, BTreeMap<u16, char>> = BTreeMap::new();
            let mut tokens = page_text[fonts_start..fonts_end].split_whitespace();
            while let (Some(name), Some(id), Some(generation), Some(reference)) =
                (tokens.next(), tokens.next(), tokens.next(), tokens.next())
            {
                assert_eq!(generation, "0");
                assert_eq!(reference, "R");
                let type0 = objects
                    .get(&id.parse::<usize>().expect("font object id"))
                    .expect("font object");
                let cmap_id = pdf_ref(type0, b"/ToUnicode ");
                let cmap = pdf_stream(objects.get(&cmap_id).expect("ToUnicode object"));
                maps.insert(
                    name.trim_start_matches('/').to_owned(),
                    pdf_tounicode(&cmap),
                );
            }
            let content_id = pdf_ref(page, b"/Contents ");
            let content = pdf_stream(objects.get(&content_id).expect("content object"));
            let content = String::from_utf8_lossy(&content).into_owned();
            let mut current_font = String::new();
            let mut page_out = String::new();
            for line in content.lines() {
                if let Some(before_tf) = line.find(" Tf ")
                    && let Some(slash) = line[..before_tf].rfind('/')
                {
                    current_font = line[slash + 1..before_tf]
                        .chars()
                        .take_while(|ch| ch.is_ascii_alphanumeric())
                        .collect();
                }
                let Some(start) = line.find('<') else {
                    continue;
                };
                let Some(offset) = line[start..].find('>') else {
                    continue;
                };
                let hex = &line[start + 1..start + offset];
                if let Some(map) = maps.get(&current_font) {
                    for chunk in hex.as_bytes().chunks(4) {
                        let gid =
                            u16::from_str_radix(std::str::from_utf8(chunk).expect("glyph hex"), 16)
                                .expect("glyph id");
                        match map.get(&gid) {
                            Some(ch) => page_out.push(*ch),
                            None => page_out.push('\u{FFFD}'),
                        }
                    }
                    page_out.push('\n');
                }
            }
            out.push(page_out);
        }
        out
    }

    fn pdf_text(bytes: &[u8]) -> String {
        pdf_page_texts(bytes).join("\n")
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
                            for item in &record.items {
                                match item {
                                    goodgood_document::RecordItem::Field(field) => {
                                        out.push_str(&field.label);
                                        out.push('\n');
                                        push_text(&mut out, &field.value);
                                    }
                                    goodgood_document::RecordItem::List { label, items } => {
                                        out.push_str(label);
                                        out.push('\n');
                                        for item in items {
                                            push_text(&mut out, item);
                                        }
                                    }
                                    goodgood_document::RecordItem::Blank(label) => {
                                        out.push_str(label);
                                        out.push('\n');
                                    }
                                    goodgood_document::RecordItem::Picture { caption, .. } => {
                                        if let Some(caption) = caption {
                                            push_text(&mut out, caption);
                                        }
                                    }
                                }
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
    fn exception_reasons_replace_the_blank_line_in_documents() {
        let report = sample();
        let key = |key: &str| key.to_owned();
        let mut options = goodgood_core::audit::report::Options::default();
        options
            .exceptions
            .insert("W-01".into(), "accepted <reason>".into());
        options.exceptions.insert("W-02".into(), "not shown".into());
        let document = document(&report, &key, &options, &[], &[], Font::System);
        let text = all_text(&document);
        assert!(
            text.contains("audit.report.column.exception\naccepted <reason>\n"),
            "{text}"
        );
        assert!(!text.contains("not shown"));
        let records = document
            .sheets
            .iter()
            .flat_map(|sheet| &sheet.blocks)
            .find_map(|block| match block {
                Block::Records(records) => Some(&records.items),
                _ => None,
            })
            .expect("records");
        let field = |id: &str| {
            let record = records
                .iter()
                .find(|record| record.title.flat().starts_with(id))
                .expect("record");
            let value = record.items.iter().find_map(|item| match item {
                goodgood_document::RecordItem::Field(field)
                    if field.label == "audit.report.column.exception" =>
                {
                    Some(field.value.flat())
                }
                _ => None,
            });
            let blank = record.items.iter().any(|item| {
                matches!(
                    item,
                    goodgood_document::RecordItem::Blank(label)
                        if label == "audit.report.column.exception"
                )
            });
            (value, blank)
        };
        assert_eq!(field("W-01"), (Some("accepted <reason>".into()), false));
        assert_eq!(field("W-02"), (None, false));
        assert_eq!(field("W-03"), (None, true));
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
        let hidden_document = document(&report, &lookup, &options, &[], &[], Font::System);
        let hidden = all_text(&hidden_document);
        assert!(!hidden.contains(SECRET), "{hidden}");
        assert!(!hidden.contains(PATH), "{hidden}");
        let shown_options = goodgood_core::audit::report::Options {
            include_sensitive: true,
            ..options
        };
        let shown_document = document(&report, &lookup, &shown_options, &[], &[], Font::System);
        let shown = all_text(&shown_document);
        assert!(shown.contains(SECRET) && shown.contains(PATH), "{shown}");
    }

    fn utf16_hex(text: &str) -> String {
        let mut out = String::from("FEFF");
        for unit in text.encode_utf16() {
            out.push_str(&format!("{unit:04X}"));
        }
        out
    }

    #[test]
    fn documents_start_with_the_title_and_have_section_and_bookmark_titles() {
        let report = sample();
        let options = goodgood_core::audit::report::Options::default();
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
        let built = document(&report, &lookup, &options, &history, &[], Font::System);
        assert_eq!(
            built.sheets[0].blocks.first(),
            Some(&Block::Heading(1, DocText::plain("audit.report.title")))
        );
        assert_eq!(
            built.sheets[1].blocks.first(),
            Some(&Block::Heading(2, DocText::plain("audit.report.items")))
        );
        assert_eq!(
            built.sheets[2].blocks.first(),
            Some(&Block::Heading(2, DocText::plain("audit.report.history")))
        );
        assert_eq!(
            built.sheets[0]
                .blocks
                .iter()
                .filter(|block| matches!(block, Block::Heading(2, text) if text.flat() == "audit.report.summary"))
                .count(),
            1
        );

        let pdf = encode(
            Format::Pdf,
            &report,
            &lookup,
            &options,
            &history,
            &[],
            Font::System,
        )
        .unwrap();
        let text = pdf_text(&pdf.bytes);
        assert!(
            text.trim_start().starts_with("audit.report.title"),
            "page 1 does not start with the document title: {text}"
        );
        assert!(
            text.contains("audit.report.items") && text.contains("audit.report.history"),
            "section titles missing from PDF: {text}"
        );
        let pdf_bytes = String::from_utf8_lossy(&pdf.bytes);
        assert!(pdf_bytes.contains("/Type /Outlines"), "no PDF outlines");
        for name in [
            "audit.report.summary",
            "audit.report.items",
            "audit.report.history",
        ] {
            let title = format!("/Title <{}>", utf16_hex(name));
            assert!(pdf_bytes.contains(&title), "no bookmark titled {name}");
        }

        let hwpx = encode(
            Format::Hwpx,
            &report,
            &lookup,
            &options,
            &history,
            &[],
            Font::System,
        )
        .unwrap();
        let parts = zip_parts(&hwpx.bytes);
        let section = parts
            .iter()
            .find(|(name, _)| name == "Contents/section0.xml")
            .map(|(_, data)| String::from_utf8(data.clone()).unwrap())
            .expect("section0.xml");
        assert!(section.contains("audit.report.items"));
        assert!(section.contains("audit.report.history"));
        assert_eq!(
            section.matches("audit.report.summary").count(),
            1,
            "the summary title is duplicated in HWPX: {section}"
        );
    }

    #[test]
    fn a_report_without_findings_has_no_blank_pages() {
        let mut report = sample();
        report.findings.clear();
        report.summary = Summary::of(&report.findings);
        let options = goodgood_core::audit::report::Options::default();
        let pdf = encode(
            Format::Pdf,
            &report,
            &lookup,
            &options,
            &[],
            &[],
            Font::System,
        )
        .unwrap();
        let pages = pdf_page_texts(&pdf.bytes);
        assert!(pages.len() >= 2, "the items sheet still has its heading");
        let total = pages.len();
        for (index, page) in pages.iter().enumerate() {
            let number = format!("{} / {total}", index + 1);
            assert!(
                page.contains(&number),
                "page {} missing page number: {page}",
                index + 1
            );
            let mut rest = page.replace(&number, "");
            for chrome in ["audit.report.title", "audit.report.standardName"] {
                rest = rest.replace(chrome, "");
            }
            assert!(
                !rest.trim().is_empty(),
                "page {} is blank: {page}",
                index + 1
            );
        }
        assert!(
            pages
                .last()
                .is_some_and(|page| page.contains("audit.report.items")),
            "the last page is not the items heading: {pages:?}"
        );
    }

    /// A one-pixel PNG, for the formats that carry pictures.
    fn picture() -> Vec<u8> {
        const DATA: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg==";
        let value = |byte: u8| -> u32 {
            match byte {
                b'A'..=b'Z' => u32::from(byte - b'A'),
                b'a'..=b'z' => u32::from(byte - b'a') + 26,
                b'0'..=b'9' => u32::from(byte - b'0') + 52,
                b'+' => 62,
                b'/' => 63,
                _ => 0,
            }
        };
        let mut out = Vec::new();
        let mut acc = 0u32;
        let mut bits = 0u32;
        for &byte in DATA.as_bytes() {
            if byte == b'=' {
                break;
            }
            acc = (acc << 6) | value(byte);
            bits += 6;
            if bits >= 8 {
                bits -= 8;
                out.push((acc >> bits) as u8);
            }
        }
        out
    }

    #[test]
    fn item_pictures_go_into_every_report_format_and_empty_is_left_out() {
        let report = sample();
        let options = goodgood_core::audit::report::Options::default();
        let png = picture();
        assert!(png.starts_with(b"\x89PNG\r\n\x1a\n"));
        let pictures = [
            ("W-01".to_owned(), png.clone()),
            ("W-01".to_owned(), png.clone()),
            ("W-02".to_owned(), png.clone()),
        ];
        let built = document(&report, &lookup, &options, &[], &pictures, Font::System);
        let records = built.sheets[1]
            .blocks
            .iter()
            .find_map(|block| match block {
                Block::Records(records) => Some(&records.items),
                _ => None,
            })
            .expect("items sheet records");
        let picture_count = |record: &goodgood_document::Record| {
            record
                .items
                .iter()
                .filter(|item| matches!(item, goodgood_document::RecordItem::Picture { .. }))
                .count()
        };
        assert_eq!(picture_count(&records[0]), 2);
        assert_eq!(picture_count(&records[1]), 1);
        assert_eq!(picture_count(&records[2]), 0);

        let html = encode(
            Format::Html,
            &report,
            &lookup,
            &options,
            &[],
            &pictures,
            Font::System,
        )
        .unwrap();
        let html = String::from_utf8(html.bytes).unwrap();
        assert_eq!(html.matches("<img ").count(), 3, "{html}");
        assert_eq!(html.matches("data:image/png;base64,").count(), 3);

        let pdf = encode(
            Format::Pdf,
            &report,
            &lookup,
            &options,
            &[],
            &pictures,
            Font::System,
        )
        .unwrap();
        let pdf_text = String::from_utf8_lossy(&pdf.bytes);
        assert_eq!(pdf_text.matches("/Subtype /Image").count(), 3);
        assert!(pdf_text.contains("/XObject << /Im1 "), "{pdf_text}");

        let xlsx = encode(
            Format::Xlsx,
            &report,
            &lookup,
            &options,
            &[],
            &pictures,
            Font::System,
        )
        .unwrap();
        let parts = zip_parts(&xlsx.bytes);
        let media = parts
            .iter()
            .filter(|(name, _)| name.starts_with("xl/media/"))
            .count();
        assert!(media >= 1, "no media part");
        let drawing = parts
            .iter()
            .find(|(name, _)| name == "xl/drawings/drawing1.xml")
            .map(|(_, data)| String::from_utf8_lossy(data).into_owned())
            .expect("drawing1.xml");
        assert_eq!(drawing.matches("<xdr:from>").count(), 3, "{drawing}");

        let hwpx = encode(
            Format::Hwpx,
            &report,
            &lookup,
            &options,
            &[],
            &pictures,
            Font::System,
        )
        .unwrap();
        let parts = zip_parts(&hwpx.bytes);
        let images = parts
            .iter()
            .filter(|(name, _)| name.starts_with("BinData/"))
            .count();
        assert_eq!(images, 3);
        let section = parts
            .iter()
            .find(|(name, _)| name == "Contents/section0.xml")
            .map(|(_, data)| String::from_utf8_lossy(data).into_owned())
            .expect("section0.xml");
        assert_eq!(section.matches("<hp:pic ").count(), 3);
        let content = parts
            .iter()
            .find(|(name, _)| name == "Contents/content.hpf")
            .map(|(_, data)| String::from_utf8_lossy(data).into_owned())
            .expect("content.hpf");
        assert_eq!(content.matches("isEmbeded=\"1\"").count(), 3);

        // No pictures: nothing is added to any format.
        let empty = encode(
            Format::Html,
            &report,
            &lookup,
            &options,
            &[],
            &[],
            Font::System,
        )
        .unwrap();
        assert!(!String::from_utf8(empty.bytes).unwrap().contains("<img "));
        let pdf = encode(
            Format::Pdf,
            &report,
            &lookup,
            &options,
            &[],
            &[],
            Font::System,
        )
        .unwrap();
        assert!(!String::from_utf8_lossy(&pdf.bytes).contains("/Subtype /Image"));
        let xlsx = encode(
            Format::Xlsx,
            &report,
            &lookup,
            &options,
            &[],
            &[],
            Font::System,
        )
        .unwrap();
        assert!(
            !zip_parts(&xlsx.bytes)
                .iter()
                .any(|(name, _)| name.starts_with("xl/media/"))
        );
        let hwpx = encode(
            Format::Hwpx,
            &report,
            &lookup,
            &options,
            &[],
            &[],
            Font::System,
        )
        .unwrap();
        assert!(
            !zip_parts(&hwpx.bytes)
                .iter()
                .any(|(name, _)| name.starts_with("BinData/"))
        );
    }

    #[test]
    fn item_records_take_the_status_colour_accent() {
        use goodgood_document::Accent;
        let report = sample();
        let options = goodgood_core::audit::report::Options::default();
        let built = document(&report, &lookup, &options, &[], &[], Font::System);
        let records = built.sheets[1]
            .blocks
            .iter()
            .find_map(|block| match block {
                Block::Records(records) => Some(&records.items),
                _ => None,
            })
            .expect("items sheet records");
        let accents: Vec<Option<Accent>> = records.iter().map(|record| record.accent).collect();
        assert_eq!(
            accents,
            [
                Some(Accent::Vulnerable),
                Some(Accent::Good),
                Some(Accent::Manual),
                Some(Accent::Unreadable),
            ]
        );
    }

    #[test]
    fn item_parts_keep_the_html_order_in_every_format() {
        let report = sample();
        let options = goodgood_core::audit::report::Options::default();
        // Short labels stay on one line in the PDF layout.
        let short = |key: &str| match key {
            "audit.report.column.reason" => "reason".to_owned(),
            "audit.report.column.evidence" => "evidence".to_owned(),
            "audit.report.column.criterion" => "criterion".to_owned(),
            "audit.report.column.remedy" => "remedy".to_owned(),
            "audit.report.column.impact" => "impact".to_owned(),
            "audit.items.W-01.title" => "itemtitle".to_owned(),
            other => other.to_owned(),
        };
        let labels = ["reason", "evidence", "criterion", "remedy", "impact"];
        let marker = "W-01 itemtitle";
        let assert_order = |what: &str, text: &str| {
            let item_at = text
                .find(marker)
                .unwrap_or_else(|| panic!("{what}: no W-01 item title"));
            let section = &text[item_at..];
            let mut last = 0;
            for label in labels {
                let at = section
                    .find(label)
                    .unwrap_or_else(|| panic!("{what}: missing {label}"));
                assert!(at >= last, "{what}: {label} comes before the previous part");
                last = at;
            }
        };
        let html = encode(
            Format::Html,
            &report,
            &short,
            &options,
            &[],
            &[],
            Font::System,
        )
        .unwrap();
        assert_order("html", &String::from_utf8(html.bytes).unwrap());
        let hwpx = encode(
            Format::Hwpx,
            &report,
            &short,
            &options,
            &[],
            &[],
            Font::System,
        )
        .unwrap();
        let parts = zip_parts(&hwpx.bytes);
        let section = parts
            .iter()
            .find(|(name, _)| name == "Contents/section0.xml")
            .map(|(_, data)| String::from_utf8(data.clone()).unwrap())
            .expect("section0.xml");
        assert_order("hwpx", &section);
        let pdf = encode(
            Format::Pdf,
            &report,
            &short,
            &options,
            &[],
            &[],
            Font::System,
        )
        .unwrap();
        assert_order("pdf", &pdf_text(&pdf.bytes));
    }

    #[test]
    fn encoded_documents_keep_sensitive_values_out_of_every_part() {
        let report = sample();
        let key = lookup;
        let options = goodgood_core::audit::report::Options::default();
        let parts_text = |format: Format, bytes: &[u8]| -> Vec<String> {
            if format == Format::Pdf {
                vec![pdf_text(bytes)]
            } else {
                zip_parts(bytes)
                    .into_iter()
                    .map(|(_, data)| String::from_utf8_lossy(&data).into_owned())
                    .collect()
            }
        };
        for format in [Format::Hwpx, Format::Xlsx, Format::Pdf] {
            let hidden = encode(format, &report, &key, &options, &[], &[], Font::System).unwrap();
            let texts = parts_text(format, &hidden.bytes);
            assert!(!texts.is_empty(), "{format:?}");
            for content in &texts {
                assert!(
                    !content.contains(SECRET) && !content.contains("secret-user"),
                    "{format:?}"
                );
            }
            let shown_options = goodgood_core::audit::report::Options {
                include_sensitive: true,
                ..options.clone()
            };
            let shown = encode(
                format,
                &report,
                &key,
                &shown_options,
                &[],
                &[],
                Font::System,
            )
            .unwrap();
            let texts = parts_text(format, &shown.bytes);
            let found = texts
                .iter()
                .any(|content| content.contains(SECRET) && content.contains("secret-user"));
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
            exceptions: Default::default(),
        };
        for format in [
            Format::Html,
            Format::Json,
            Format::Csv,
            Format::Hwpx,
            Format::Xlsx,
            Format::Pdf,
        ] {
            let first = encode(format, &report, &lookup, &options, &[], &[], Font::System).unwrap();
            let second =
                encode(format, &report, &lookup, &options, &[], &[], Font::System).unwrap();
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
        let plain = document(&report, &lookup, &options, &[], &[], Font::System);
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
        let with_history = document(&report, &lookup, &options, &history, &[], Font::System);
        assert_eq!(with_history.sheets.len(), 3);
        let text = all_text(&with_history);
        assert!(text.contains("W-01") && text.contains("old") && text.contains("new"));
        let encoded = encode(
            Format::Xlsx,
            &report,
            &lookup,
            &options,
            &history,
            &[],
            Font::System,
        )
        .unwrap();
        let workbook = zip_parts(&encoded.bytes)
            .into_iter()
            .find(|(name, _)| name == "xl/workbook.xml")
            .map(|(_, data)| String::from_utf8(data).unwrap())
            .expect("workbook");
        assert_eq!(workbook.matches("<sheet ").count(), 1);
        let encoded = encode(
            Format::Xlsx,
            &report,
            &lookup,
            &options,
            &[],
            &[],
            Font::System,
        )
        .unwrap();
        let workbook = zip_parts(&encoded.bytes)
            .into_iter()
            .find(|(name, _)| name == "xl/workbook.xml")
            .map(|(_, data)| String::from_utf8(data).unwrap())
            .expect("workbook");
        assert_eq!(workbook.matches("<sheet ").count(), 1);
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
            let output =
                encode(format, &report, &lookup, &options, &[], &[], Font::System).unwrap();
            let expected = goodgood_core::audit::report::render(core, &report, &lookup, &options);
            assert_eq!(output.bytes, expected.into_bytes(), "{format:?}");
            assert_eq!(output.missing_glyphs, 0);
        }
    }

    #[test]
    fn metadata_takes_the_reports_utc_time_and_display_keeps_the_local_string() {
        let mut report = sample();
        report.checked_at = 1_735_689_600_000;
        let utc = goodgood_core::audit::report::utc(report.checked_at);
        let options = goodgood_core::audit::report::Options {
            checked_at: Some("2026-12-28 17:06:15 (UTC+09:00)".into()),
            ..Default::default()
        };
        let built = document(&report, &lookup, &options, &[], &[], Font::System);
        assert_eq!(built.checked_at, utc);
        let shown = all_text(&built);
        assert!(shown.contains("2026-12-28 17:06:15 (UTC+09:00)"), "{shown}");
        let xlsx = encode(
            Format::Xlsx,
            &report,
            &lookup,
            &options,
            &[],
            &[],
            Font::System,
        )
        .unwrap();
        let core = zip_parts(&xlsx.bytes)
            .into_iter()
            .find(|(name, _)| name == "docProps/core.xml")
            .map(|(_, data)| String::from_utf8(data).unwrap())
            .expect("core properties");
        assert!(core.contains(&utc[..19]), "{core}");
        let pdf = encode(
            Format::Pdf,
            &report,
            &lookup,
            &options,
            &[],
            &[],
            Font::System,
        )
        .unwrap();
        let digits: String = utc.chars().filter(char::is_ascii_digit).collect();
        let pdf_bytes = String::from_utf8_lossy(&pdf.bytes);
        assert!(
            pdf_bytes.contains(&format!("/CreationDate (D:{digits}Z)")),
            "PDF metadata did not use the UTC time"
        );

        // A display string that is not a valid spreadsheet date stays out of
        // the metadata, so encoding does not fail with a date range error.
        let invalid = goodgood_core::audit::report::Options {
            checked_at: Some("2026-02-31".into()),
            ..Default::default()
        };
        let built = document(&report, &lookup, &invalid, &[], &[], Font::System);
        assert_eq!(built.checked_at, utc);
        assert!(all_text(&built).contains("2026-02-31"));
        assert!(
            encode(
                Format::Xlsx,
                &report,
                &lookup,
                &invalid,
                &[],
                &[],
                Font::System
            )
            .is_ok()
        );
        assert!(
            encode(
                Format::Pdf,
                &report,
                &lookup,
                &invalid,
                &[],
                &[],
                Font::System
            )
            .is_ok()
        );
    }
}
