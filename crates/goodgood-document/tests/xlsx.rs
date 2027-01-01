//! The XLSX encoder writes the model back unchanged and is deterministic.

use std::collections::BTreeMap;
use std::io::{Cursor, Read};

use goodgood_document::{Font, Format, encode};
use quick_xml::Reader;
use quick_xml::events::Event;

mod support;

fn entry(archive: &mut zip::ZipArchive<Cursor<&[u8]>>, name: &str) -> String {
    let mut file = archive
        .by_name(name)
        .unwrap_or_else(|_| panic!("{name} is missing"));
    let mut out = String::new();
    file.read_to_string(&mut out).expect("utf-8 part");
    out
}

fn local(name: &[u8]) -> String {
    let name = String::from_utf8_lossy(name);
    name.rsplit(':').next().unwrap_or(&name).to_owned()
}

fn text(content: &[u8]) -> String {
    let decoded = std::str::from_utf8(content).expect("utf-8 text");
    quick_xml::escape::unescape(decoded)
        .map(|value| value.into_owned())
        .unwrap_or_else(|_| decoded.to_owned())
}

fn reference(entity: &quick_xml::events::BytesRef<'_>) -> Option<char> {
    if let Ok(Some(character)) = entity.resolve_char_ref() {
        return Some(character);
    }
    let name: &[u8] = entity.as_ref();
    match name {
        b"amp" => Some('&'),
        b"lt" => Some('<'),
        b"gt" => Some('>'),
        b"quot" => Some('"'),
        b"apos" => Some('\''),
        _ => None,
    }
}

fn attribute(event: &quick_xml::events::BytesStart<'_>, wanted: &str) -> Option<String> {
    event.attributes().flatten().find_map(|attr| {
        let key = String::from_utf8_lossy(attr.key.as_ref()).into_owned();
        (key == wanted).then(|| {
            attr.normalized_value(quick_xml::XmlVersion::Implicit1_0)
                .map(|value| value.into_owned())
                .unwrap_or_default()
        })
    })
}

/// Sheet names in workbook order.
fn sheet_names(workbook: &str) -> Vec<String> {
    let mut reader = Reader::from_str(workbook);
    let mut names = Vec::new();
    loop {
        match reader.read_event().expect("workbook") {
            Event::Start(e) | Event::Empty(e) if local(e.name().as_ref()) == "sheet" => {
                if let Some(name) = attribute(&e, "name") {
                    names.push(name);
                }
            }
            Event::Eof => break,
            _ => {}
        }
    }
    names
}

/// The shared string table in index order.
fn shared_strings(xml: &str) -> Vec<String> {
    let mut reader = Reader::from_str(xml);
    let mut out = Vec::new();
    let mut current: Option<String> = None;
    let mut in_text = false;
    loop {
        match reader.read_event().expect("shared strings") {
            Event::Start(e) if local(e.name().as_ref()) == "si" => current = Some(String::new()),
            Event::End(e) if local(e.name().as_ref()) == "si" => {
                out.push(current.take().unwrap_or_default());
            }
            Event::Start(e) if local(e.name().as_ref()) == "t" => in_text = true,
            Event::End(e) if local(e.name().as_ref()) == "t" => in_text = false,
            Event::Text(t) if in_text => {
                if let Some(value) = current.as_mut() {
                    value.push_str(&text(t.as_ref()));
                }
            }
            Event::GeneralRef(r) if in_text => {
                if let (Some(value), Some(character)) = (current.as_mut(), reference(&r)) {
                    value.push(character);
                }
            }
            Event::Eof => break,
            _ => {}
        }
    }
    out
}

/// `A1` to `(row, column)`, both zero based.
fn position(cell: &str) -> (u32, u32) {
    let letters: String = cell
        .chars()
        .take_while(|c| c.is_ascii_alphabetic())
        .collect();
    let digits: String = cell
        .chars()
        .skip_while(|c| c.is_ascii_alphabetic())
        .collect();
    let column = letters
        .bytes()
        .fold(0u32, |acc, b| acc * 26 + u32::from(b - b'A' + 1))
        - 1;
    let row: u32 = digits.parse::<u32>().expect("row number") - 1;
    (row, column)
}

/// The non-empty cells of a worksheet by position.
fn cells(xml: &str, shared: &[String]) -> BTreeMap<(u32, u32), String> {
    let mut reader = Reader::from_str(xml);
    let mut out = BTreeMap::new();
    let mut current: Option<((u32, u32), String, String)> = None;
    let mut in_value = false;
    loop {
        match reader.read_event().expect("worksheet") {
            Event::Start(e) if local(e.name().as_ref()) == "c" => {
                let reference = attribute(&e, "r").expect("cell reference");
                let kind = attribute(&e, "t").unwrap_or_default();
                current = Some((position(&reference), kind, String::new()));
            }
            Event::End(e) if local(e.name().as_ref()) == "c" => {
                if let Some((position, kind, value)) = current.take() {
                    let value = match kind.as_str() {
                        "s" => shared
                            .get(value.trim().parse::<usize>().unwrap_or(usize::MAX))
                            .cloned()
                            .unwrap_or_default(),
                        _ => value,
                    };
                    if !value.is_empty() {
                        out.insert(position, value);
                    }
                }
            }
            Event::Start(e) if local(e.name().as_ref()) == "v" => in_value = true,
            Event::End(e) if local(e.name().as_ref()) == "v" => in_value = false,
            Event::Text(t) => {
                let inline = current
                    .as_ref()
                    .is_some_and(|(_, kind, _)| kind == "inlineStr");
                if (in_value || inline)
                    && let Some((_, _, value)) = current.as_mut()
                {
                    value.push_str(&text(t.as_ref()));
                }
            }
            Event::GeneralRef(r) => {
                let inline = current
                    .as_ref()
                    .is_some_and(|(_, kind, _)| kind == "inlineStr");
                if (in_value || inline)
                    && let (Some((_, _, value)), Some(character)) =
                        (current.as_mut(), reference(&r))
                {
                    value.push(character);
                }
            }
            Event::Eof => break,
            _ => {}
        }
    }
    out
}

/// The sheet names and each sheet's cells, in workbook order.
struct Parsed {
    names: Vec<String>,
    sheets: Vec<BTreeMap<(u32, u32), String>>,
}

fn parse(bytes: &[u8]) -> Parsed {
    let mut archive = zip::ZipArchive::new(Cursor::new(bytes)).expect("zip archive");
    let names = sheet_names(&entry(&mut archive, "xl/workbook.xml"));
    let shared = shared_strings(&entry(&mut archive, "xl/sharedStrings.xml"));
    let sheets = (0..names.len())
        .map(|index| {
            let xml = entry(
                &mut archive,
                &format!("xl/worksheets/sheet{}.xml", index + 1),
            );
            cells(&xml, &shared)
        })
        .collect();
    Parsed { names, sheets }
}

#[test]
fn the_model_comes_back_from_the_file() {
    let document = support::sample(Font::System);
    let bytes = encode(Format::Xlsx, &document).expect("encode xlsx");
    let parsed = parse(&bytes);
    assert_eq!(parsed.names, ["요약"]);
    let cells = &parsed.sheets[0];
    let values: Vec<&str> = cells.values().map(String::as_str).collect();

    // Headings, every text block and the table.
    assert!(values.contains(&"점검 개요"));
    assert!(values.contains(&"이 리포트에는 민감한 정보가 들어 있다."));
    assert!(values.contains(&"문단 첫 줄\n둘째 줄"));
    assert!(values.contains(&"• 첫째 항목"));
    assert!(values.contains(&"• 둘째 항목"));
    assert!(values.contains(&"A&B \"1\""));

    // A field: a label with its value to the right, across the merged columns.
    let (label_row, label_column) = cells
        .iter()
        .find(|(_, value)| value.as_str() == "기준")
        .map(|(position, _)| *position)
        .expect("the first field label");
    assert_eq!(label_column, 0);
    let value = cells
        .get(&(label_row, 1))
        .expect("the value beside the label");
    assert!(value.starts_with("KISA 주요 정보통신 기반 시설"));

    // A table: the header and the rows share columns.
    let (id_row, id_column) = cells
        .iter()
        .find(|(_, value)| value.as_str() == "W-01")
        .map(|(position, _)| *position)
        .expect("the first row");
    assert!(
        cells
            .get(&(id_row - 1, id_column))
            .is_some_and(|v| v == "ID")
    );
    assert_eq!(
        cells.get(&(id_row, id_column + 1)).map(String::as_str),
        Some("12")
    );
    assert_eq!(
        cells.get(&(id_row, id_column + 2)).map(String::as_str),
        Some("양호")
    );
    assert_eq!(
        cells.get(&(id_row + 1, id_column)).map(String::as_str),
        Some("W-02")
    );

    // The records become one row per item, a column to a label.
    let (header_row, _) = cells
        .iter()
        .find(|(_, value)| value.as_str() == "점검 항목")
        .map(|(position, _)| *position)
        .expect("the records header");
    assert!(header_row > id_row + 1);
    let records_header: Vec<&str> = cells
        .iter()
        .filter(|((row, _), _)| *row == header_row)
        .map(|(_, value)| value.as_str())
        .collect();
    assert!(records_header.contains(&"상태"));
    assert!(records_header.contains(&"판정 기준"));
    assert!(records_header.contains(&"조치 방법"));
    let (record_row, record_column) = cells
        .iter()
        .find(|(_, value)| value.as_str() == "W-02 암호 정책")
        .map(|(position, _)| *position)
        .expect("the second record");
    let row_values: Vec<&str> = cells
        .iter()
        .filter(|((row, _), _)| *row == record_row)
        .map(|(_, value)| value.as_str())
        .collect();
    assert!(row_values.contains(&"취약"));
    assert!(row_values.contains(&"설정에서 복잡성을 켠다"));
    assert!(row_values.contains(&"복잡성 설정"));
    assert!(!row_values.contains(&"상태")); // the labels are in the header only
    let _ = record_column;
}

#[test]
fn record_columns_follow_the_order_of_builder_calls() {
    let mut document =
        goodgood_document::Document::new("순서", "ko-KR", "2026-12-28T00:00:00Z", Font::System);
    let sheet = document.sheet("항목");
    sheet.records(
        "항목",
        vec![
            goodgood_document::Record::new("W-01")
                .field("첫째", "1")
                .list("목록", vec![goodgood_document::Text::from("증적")])
                .field("마지막", "3")
                .blank("예외"),
        ],
    );
    let bytes = encode(Format::Xlsx, &document).expect("encode xlsx");
    let parsed = parse(&bytes);
    let cells = &parsed.sheets[0];
    let (header_row, _) = cells
        .iter()
        .find(|(_, value)| value.as_str() == "목록")
        .map(|(position, _)| *position)
        .expect("the list column");
    let mut ordered: Vec<(u32, &str)> = cells
        .iter()
        .filter(|((row, _), _)| *row == header_row)
        .map(|((_, column), value)| (*column, value.as_str()))
        .collect();
    ordered.sort_by_key(|(column, _)| *column);
    let names: Vec<&str> = ordered.iter().map(|(_, value)| *value).collect();
    assert_eq!(
        names,
        ["항목", "첫째", "목록", "마지막"],
        "a blank-only column is left out: {names:?}"
    );
}

#[test]
fn records_are_text_only_and_rows_stay_contiguous() {
    use goodgood_document::{Document, Record, Text};
    let mut document = Document::new("그림", "ko-KR", "2026-12-28T00:00:00Z", Font::System);
    let sheet = document.sheet("항목별 결과");
    sheet.records(
        "점검 항목",
        vec![
            Record::new("W-01")
                .field("상태", "양호")
                .picture(support::picture(8, 4), Some(Text::plain("증적")))
                .picture(support::picture(4, 4), None),
            Record::new("W-02")
                .field("상태", "취약")
                .picture(support::picture(2, 6), Some(Text::plain("증적"))),
            Record::new("W-03"),
        ],
    );
    let bytes = encode(Format::Xlsx, &document).expect("encode xlsx");
    let mut archive = zip::ZipArchive::new(Cursor::new(bytes.as_slice())).expect("zip");
    let names: Vec<String> = (0..archive.len())
        .map(|index| {
            archive
                .by_index(index)
                .expect("entry")
                .name()
                .expect("name")
                .into_owned()
        })
        .collect();
    assert!(
        !names
            .iter()
            .any(|name| name.starts_with("xl/media/") || name.contains("drawing")),
        "XLSX keeps only text: {names:?}"
    );
    let parsed = parse(&bytes);
    let cells = &parsed.sheets[0];
    let (header_row, _) = cells
        .iter()
        .find(|(_, value)| value.as_str() == "점검 항목")
        .map(|(position, _)| *position)
        .expect("records header");
    let header_columns: BTreeMap<u32, &str> = cells
        .iter()
        .filter(|((row, _), _)| *row == header_row)
        .map(|((_, column), value)| (*column, value.as_str()))
        .collect();
    assert_eq!(
        header_columns.values().copied().collect::<Vec<_>>(),
        vec!["점검 항목", "상태"]
    );
    let row_of = |title: &str| {
        cells
            .iter()
            .find(|(_, value)| value.as_str() == title)
            .map(|((row, _), _)| *row)
            .unwrap_or_else(|| panic!("missing row {title}"))
    };
    let first = row_of("W-01");
    let second = row_of("W-02");
    let third = row_of("W-03");
    assert_eq!(second, first + 1, "pictures no longer add extra rows");
    assert_eq!(third, second + 1);
    assert_eq!(cells.get(&(third, 1)).map(String::as_str), Some("-"));
}

#[test]
fn table_header_cells_keep_their_alignment() {
    let document = support::sample(Font::System);
    let bytes = encode(Format::Xlsx, &document).expect("encode xlsx");
    let mut archive = zip::ZipArchive::new(Cursor::new(bytes.as_slice())).expect("zip");
    let sheet = entry(&mut archive, "xl/worksheets/sheet1.xml");
    let styles = entry(&mut archive, "xl/styles.xml");
    let style_of = |cell: &str| -> usize {
        let needle = format!(r#"<c r="{cell}""#);
        let start = sheet
            .find(&needle)
            .unwrap_or_else(|| panic!("missing {cell}"))
            + needle.len();
        let end = sheet[start..].find('>').expect("cell tag end") + start;
        let tag = &sheet[start..end];
        let at = tag.find(" s=\"").expect("style attribute") + " s=\"".len();
        let digits: String = tag[at..].chars().take_while(char::is_ascii_digit).collect();
        digits.parse().expect("style index")
    };
    let xf = |index: usize| -> String {
        let start = styles.find("<cellXfs").expect("cellXfs");
        let end = styles[start..].find("</cellXfs>").expect("cellXfs end") + start;
        let entries: Vec<&str> = styles[start..end].split("<xf ").skip(1).collect();
        let entry = entries.get(index).unwrap_or_else(|| panic!("xf {index}"));
        let close = entry.find("/>").unwrap_or(entry.len());
        entry[..close].to_owned()
    };
    let id = style_of("A8");
    let center = style_of("B8");
    let result = style_of("C8");
    assert_eq!(id, result, "start-aligned headers share a style");
    assert_ne!(id, center, "center-aligned header has its own style");
    assert!(
        xf(center).contains(r#"horizontal="center""#),
        "{}",
        xf(center)
    );
    assert!(xf(id).contains(r#"horizontal="left""#), "{}", xf(id));
}

#[test]
fn the_same_document_gives_the_same_bytes() {
    let document = support::sample(Font::Pretendard);
    let first = encode(Format::Xlsx, &document).expect("encode");
    let second = encode(Format::Xlsx, &document).expect("encode");
    assert_eq!(first, second);
}

#[test]
fn properties_take_the_time_of_the_check_and_the_font_takes_the_setting() {
    let document = support::sample(Font::Pretendard);
    let bytes = encode(Format::Xlsx, &document).expect("encode");
    let mut archive = zip::ZipArchive::new(Cursor::new(bytes.as_slice())).expect("zip");
    let core = entry(&mut archive, "docProps/core.xml");
    assert!(core.contains("보안 점검 리포트 &lt;2026&gt;"), "{core}");
    assert!(core.contains("2026-12-28T09:30:07"), "{core}");
    let styles = entry(&mut archive, "xl/styles.xml");
    assert!(styles.contains("Pretendard"), "{styles}");
    assert!(!styles.contains("맑은 고딕"));

    let system = encode(Format::Xlsx, &support::sample(Font::System)).expect("encode");
    let mut archive = zip::ZipArchive::new(Cursor::new(system.as_slice())).expect("zip");
    let styles = entry(&mut archive, "xl/styles.xml");
    assert!(styles.contains("맑은 고딕"), "{styles}");
    assert!(!styles.contains("Pretendard"));
    assert!(!styles.contains("Freesentation"));
}

#[test]
fn a_table_that_heads_the_sheet_is_frozen_filtered_and_printed_landscape() {
    let mut document = support::table_first(Font::System);
    // A sheet is written only when it holds item records.
    document.sheets[0].records("항목", vec![goodgood_document::Record::new("W-03")]);
    let bytes = encode(Format::Xlsx, &document).expect("encode");
    let mut archive = zip::ZipArchive::new(Cursor::new(bytes.as_slice())).expect("zip");
    let sheet = entry(&mut archive, "xl/worksheets/sheet1.xml");
    assert!(sheet.contains("<pane"), "{sheet}");
    assert!(
        sheet.contains("xSplit=\"1\"") && sheet.contains("ySplit=\"1\""),
        "{sheet}"
    );
    assert!(sheet.contains("<autoFilter ref=\"A1:B3\"/>"), "{sheet}");
    assert!(sheet.contains("orientation=\"landscape\""), "{sheet}");
    assert!(sheet.contains("fitToPage=\"1\""), "{sheet}");
    assert!(sheet.contains("fitToHeight=\"0\""), "{sheet}");
    let workbook = entry(&mut archive, "xl/workbook.xml");
    assert!(workbook.contains("Print_Titles"), "{workbook}");
}

#[test]
fn every_sheet_with_content_is_written_in_order() {
    use goodgood_document::{Document, Record};
    let mut document = Document::new("제목", "ko-KR", "2026-12-28T00:00:00Z", Font::System);
    document.sheet("요약").paragraph("요약 내용");
    let items = document.sheet("항목별 결과");
    items.records(
        "점검 항목",
        vec![Record::new("W-01 계정 정책").field("상태", "양호")],
    );
    document.sheet("조치 내역").paragraph("조치 내용");
    document.sheet("빈 시트");
    let bytes = encode(Format::Xlsx, &document).expect("encode xlsx");
    let parsed = parse(&bytes);
    assert_eq!(parsed.names, ["요약", "항목별 결과", "조치 내역"]);
    let summary: Vec<&str> = parsed.sheets[0].values().map(String::as_str).collect();
    let records: Vec<&str> = parsed.sheets[1].values().map(String::as_str).collect();
    let history: Vec<&str> = parsed.sheets[2].values().map(String::as_str).collect();
    assert!(summary.contains(&"요약 내용"));
    assert!(records.contains(&"W-01 계정 정책"));
    assert!(history.contains(&"조치 내용"));
}

#[test]
fn a_table_further_down_the_sheet_still_freezes_filters_and_repeats() {
    let document = support::sample(Font::System);
    let bytes = encode(Format::Xlsx, &document).expect("encode");
    let mut archive = zip::ZipArchive::new(Cursor::new(bytes.as_slice())).expect("zip");
    let sheet = entry(&mut archive, "xl/worksheets/sheet1.xml");
    // Heading, fields, notice, paragraph and two list lines come first, so
    // the table header is on the eighth row.
    assert!(sheet.contains("<autoFilter ref=\"A8:C10\"/>"), "{sheet}");
    assert!(
        sheet.contains("xSplit=\"1\"") && sheet.contains("ySplit=\"8\""),
        "{sheet}"
    );
    let workbook = entry(&mut archive, "xl/workbook.xml");
    assert!(workbook.contains("Print_Titles"), "{workbook}");
    assert!(workbook.contains("$8:$8"), "{workbook}");
}

/// The style index of a cell in a worksheet XML.
fn cell_style(sheet: &str, cell: &str) -> usize {
    let needle = format!(r#"<c r="{cell}""#);
    let start = sheet
        .find(&needle)
        .unwrap_or_else(|| panic!("missing {cell}"))
        + needle.len();
    let end = sheet[start..].find('>').expect("cell tag end") + start;
    let tag = &sheet[start..end];
    let at = tag.find(" s=\"").expect("style attribute") + " s=\"".len();
    tag[at..]
        .chars()
        .take_while(char::is_ascii_digit)
        .collect::<String>()
        .parse()
        .expect("style index")
}

fn tag_attribute(tag: &str, name: &str) -> Option<String> {
    let needle = format!(r#"{name}=""#);
    let start = tag.find(&needle)? + needle.len();
    Some(tag[start..].split('"').next()?.to_owned())
}

fn cell_reference(row: u32, column: u32) -> String {
    let mut value = column + 1;
    let mut letters = String::new();
    while value > 0 {
        let remainder = (value - 1) % 26;
        letters.insert(0, (b'A' + remainder as u8) as char);
        value = (value - 1) / 26;
    }
    format!("{letters}{}", row + 1)
}

fn cell_xf(styles: &str, index: usize) -> String {
    let start = styles.find("<cellXfs").expect("cellXfs");
    let end = styles[start..].find("</cellXfs>").expect("cellXfs end") + start;
    let entries: Vec<&str> = styles[start..end].split("<xf ").skip(1).collect();
    let entry = entries.get(index).unwrap_or_else(|| panic!("xf {index}"));
    let close = entry.find("/>").unwrap_or(entry.len());
    entry[..close].to_owned()
}

fn style_entries(styles: &str, container: &str, item: &str) -> Vec<String> {
    let open = format!("<{container}");
    let start = styles.find(&open).expect("style container");
    let open_end = styles[start..].find('>').expect("container open end") + start + 1;
    let close = styles[open_end..]
        .find(&format!("</{container}>"))
        .expect("container close")
        + open_end;
    let mut rest = &styles[open_end..close];
    let item_open = format!("<{item}");
    let item_close = format!("</{item}>");
    let mut out = Vec::new();
    while let Some(at) = rest.find(&item_open) {
        let after = &rest[at + item_open.len()..];
        let first = after.chars().next().unwrap_or(' ');
        if !matches!(first, ' ' | '>' | '/') {
            rest = after;
            continue;
        }
        let tag_end = rest[at..].find('>').expect("item tag end") + at;
        let end = if rest[tag_end..].starts_with("/>") {
            tag_end + 2
        } else {
            rest[tag_end..]
                .find(&item_close)
                .map(|offset| tag_end + offset + item_close.len())
                .unwrap_or(tag_end + 1)
        };
        out.push(rest[at..end].to_owned());
        rest = &rest[end..];
    }
    out
}

#[test]
fn styles_follow_the_stylesheet_tokens_in_headers_body_status_notice_and_titles() {
    use goodgood_document::{Accent, Document, Record};
    let mut document = Document::new("색", "ko-KR", "2026-12-28T00:00:00Z", Font::System);
    let sheet = document.sheet("요약");
    sheet.heading(1, "제목");
    sheet.heading(2, "절");
    sheet.heading(3, "항목");
    sheet.notice("고지");
    sheet.table(goodgood_document::Table {
        header: vec![goodgood_document::Cell::new("ID")],
        rows: vec![vec![goodgood_document::Cell::new("W-01")]],
    });
    sheet.records(
        "점검 항목",
        vec![
            Record::new("Good item")
                .accent(Accent::Good)
                .field("상태", "양호"),
            Record::new("Vulnerable item")
                .accent(Accent::Vulnerable)
                .field("상태", "취약"),
        ],
    );
    let bytes = encode(Format::Xlsx, &document).expect("encode xlsx");
    let mut archive = zip::ZipArchive::new(Cursor::new(bytes.as_slice())).expect("zip");
    let sheet_xml = entry(&mut archive, "xl/worksheets/sheet1.xml");
    let styles = entry(&mut archive, "xl/styles.xml");

    // Body text colour and the heading sizes are in the font table.
    let fonts = style_entries(&styles, "fonts", "font");
    assert!(
        fonts.iter().any(|font| font.contains(r#"rgb="FF1B1F24""#)),
        "body font colour missing: {fonts:?}"
    );
    assert!(
        fonts.iter().any(|font| font.contains(r#"val="16.5""#))
            && fonts.iter().any(|font| font.contains(r#"val="13.5""#))
            && fonts.iter().any(|font| font.contains(r#"val="11.25""#)),
        "heading sizes missing: {fonts:?}"
    );

    // The table header has the stylesheet fill and border colours.
    let fills = style_entries(&styles, "fills", "fill");
    assert!(
        fills.iter().any(|fill| fill.contains(r#"rgb="FFF1F3F6""#)),
        "header fill missing: {fills:?}"
    );
    let borders = style_entries(&styles, "borders", "border");
    assert!(
        borders
            .iter()
            .any(|border| border.contains(r#"rgb="FFC9CED6""#)),
        "table border missing: {borders:?}"
    );
    assert!(
        fills.iter().any(|fill| fill.contains(r#"rgb="FFFFF8E5""#)),
        "notice fill missing: {fills:?}"
    );
    assert!(
        borders
            .iter()
            .any(|border| { border.contains("left") && border.contains(r#"rgb="FF9A6700""#) }),
        "notice left border missing: {borders:?}"
    );

    // The status cells are in the records table, a column to the right of
    // each item title.
    let parsed = parse(&bytes);
    let cell_of = |value: &str| -> String {
        let ((row, column), _) = parsed.sheets[0]
            .iter()
            .find(|(_, text)| text.as_str() == value)
            .unwrap_or_else(|| panic!("missing cell {value}"));
        cell_reference(*row, *column)
    };
    let status_style = |cell: &str, text: &str, background: &str| {
        let index = cell_style(&sheet_xml, cell);
        let entry = cell_xf(&styles, index);
        let font_id: usize = tag_attribute(&entry, "fontId")
            .expect("fontId")
            .parse()
            .expect("fontId number");
        let fill_id: usize = tag_attribute(&entry, "fillId")
            .expect("fillId")
            .parse()
            .expect("fillId number");
        assert!(
            fonts[font_id].contains(&format!(r#"rgb="{text}""#)),
            "{cell} font: {}",
            fonts[font_id]
        );
        assert!(
            fills[fill_id].contains(&format!(r#"rgb="{background}""#)),
            "{cell} fill: {}",
            fills[fill_id]
        );
    };
    status_style(&cell_of("양호"), "FF1A7F37", "FFE8F5EC");
    status_style(&cell_of("취약"), "FFB42318", "FFFDECEA");
}
