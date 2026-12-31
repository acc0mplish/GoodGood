//! The HWPX encoder writes the seven parts, resolves every id its section
//! and header refer to, and gives the same bytes for the same document.

use std::collections::{BTreeSet, HashSet};
use std::io::{Cursor, Read};

use goodgood_document::{Font, Format, encode};
use quick_xml::Reader;
use quick_xml::events::Event;

mod support;

const PARTS: [&str; 7] = [
    "mimetype",
    "version.xml",
    "META-INF/container.xml",
    "META-INF/manifest.xml",
    "Contents/content.hpf",
    "Contents/header.xml",
    "Contents/section0.xml",
];

fn local(name: &[u8]) -> String {
    let name = String::from_utf8_lossy(name);
    name.rsplit(':').next().unwrap_or(&name).to_owned()
}

fn parts(bytes: &[u8]) -> Vec<(String, zip::CompressionMethod, Vec<u8>)> {
    let mut archive = zip::ZipArchive::new(Cursor::new(bytes)).expect("zip archive");
    (0..archive.len())
        .map(|index| {
            let mut file = archive.by_index(index).expect("entry");
            let name = file.name().expect("entry name").into_owned();
            let method = file.compression();
            let mut data = Vec::new();
            file.read_to_end(&mut data).expect("entry data");
            (name, method, data)
        })
        .collect()
}

fn part<'a>(parts: &'a [(String, zip::CompressionMethod, Vec<u8>)], name: &str) -> &'a str {
    let (_, _, data) = parts
        .iter()
        .find(|(entry, _, _)| entry == name)
        .unwrap_or_else(|| panic!("{name} is missing"));
    std::str::from_utf8(data).expect("utf-8 part")
}

/// The content of every `<hp:t>` element, unescaped, in document order.
fn texts(section: &str) -> Vec<String> {
    let mut reader = Reader::from_str(section);
    let mut out = Vec::new();
    let mut current = String::new();
    let mut depth = 0usize;
    loop {
        match reader.read_event().expect("section xml") {
            Event::Start(e) if local(e.name().as_ref()) == "t" => {
                depth += 1;
                current.clear();
            }
            Event::Empty(e) if local(e.name().as_ref()) == "t" && depth == 0 => {
                out.push(String::new())
            }
            Event::End(e) if local(e.name().as_ref()) == "t" => {
                depth -= 1;
                if depth == 0 {
                    out.push(std::mem::take(&mut current));
                }
            }
            Event::Text(t) if depth > 0 => {
                let decoded = std::str::from_utf8(t.as_ref()).expect("utf-8 text");
                let value = quick_xml::escape::unescape(decoded)
                    .map(|value| value.into_owned())
                    .unwrap_or_else(|_| decoded.to_owned());
                current.push_str(&value);
            }
            Event::GeneralRef(r) if depth > 0 => {
                if let Some(character) = reference(&r) {
                    current.push(character);
                }
            }
            Event::Eof => break,
            _ => {}
        }
    }
    out
}

/// The character an entity reference such as `&amp;` stands for.
fn reference(reference: &quick_xml::events::BytesRef<'_>) -> Option<char> {
    if let Ok(Some(character)) = reference.resolve_char_ref() {
        return Some(character);
    }
    let name: &[u8] = reference.as_ref();
    match name {
        b"amp" => Some('&'),
        b"lt" => Some('<'),
        b"gt" => Some('>'),
        b"quot" => Some('"'),
        b"apos" => Some('\''),
        _ => None,
    }
}

/// Ids defined by the header elements named `tag` (its `id` attribute).
fn defined(header: &str, tag: &str) -> HashSet<String> {
    let mut reader = Reader::from_str(header);
    let mut out = HashSet::new();
    loop {
        match reader.read_event().expect("header xml") {
            Event::Start(e) | Event::Empty(e) if local(e.name().as_ref()) == tag => {
                for attr in e.attributes().flatten() {
                    let key = String::from_utf8_lossy(attr.key.as_ref()).into_owned();
                    if key == "id" {
                        out.insert(
                            attr.normalized_value(quick_xml::XmlVersion::Implicit1_0)
                                .map(|value| value.into_owned())
                                .unwrap_or_default(),
                        );
                    }
                }
            }
            Event::Eof => break,
            _ => {}
        }
    }
    out
}

/// Every attribute value named `wanted` under elements of `tag` in `xml`.
fn references(xml: &str, tag: &str, wanted: &str) -> Vec<String> {
    let mut reader = Reader::from_str(xml);
    let mut out = Vec::new();
    loop {
        match reader.read_event().expect("xml") {
            Event::Start(e) | Event::Empty(e) if local(e.name().as_ref()) == tag => {
                for attr in e.attributes().flatten() {
                    let key = String::from_utf8_lossy(attr.key.as_ref()).into_owned();
                    if key == wanted {
                        out.push(
                            attr.normalized_value(quick_xml::XmlVersion::Implicit1_0)
                                .map(|value| value.into_owned())
                                .unwrap_or_default(),
                        );
                    }
                }
            }
            Event::Eof => break,
            _ => {}
        }
    }
    out
}

/// Every attribute named `wanted`, on any element.
fn any_references(xml: &str, wanted: &str) -> Vec<String> {
    let mut reader = Reader::from_str(xml);
    let mut out = Vec::new();
    loop {
        match reader.read_event().expect("xml") {
            Event::Start(e) | Event::Empty(e) => {
                for attr in e.attributes().flatten() {
                    let key = String::from_utf8_lossy(attr.key.as_ref()).into_owned();
                    if key == wanted {
                        out.push(
                            attr.normalized_value(quick_xml::XmlVersion::Implicit1_0)
                                .map(|value| value.into_owned())
                                .unwrap_or_default(),
                        );
                    }
                }
            }
            Event::Eof => break,
            _ => {}
        }
    }
    out
}

fn well_formed(xml: &str) {
    let mut reader = Reader::from_str(xml);
    reader.config_mut().check_end_names = true;
    loop {
        match reader.read_event() {
            Ok(Event::Eof) => break,
            Ok(_) => {}
            Err(error) => panic!("not well formed: {error}"),
        }
    }
}

#[test]
fn the_package_is_the_seven_parts_with_mimetype_stored_first() {
    let document = support::sample(Font::System);
    let bytes = encode(Format::Hwpx, &document).expect("encode hwpx");
    let entries = parts(&bytes);
    let names: Vec<&str> = entries.iter().map(|(name, _, _)| name.as_str()).collect();
    assert_eq!(names, PARTS);
    assert_eq!(entries[0].1, zip::CompressionMethod::Stored);
    assert_eq!(entries[0].2.as_slice(), b"application/hwp+zip");
    for (name, method, _) in &entries[1..] {
        assert_eq!(*method, zip::CompressionMethod::Deflated, "{name}");
    }
    for name in &PARTS[1..] {
        well_formed(part(&entries, name));
    }
    assert!(part(&entries, "version.xml").contains(r#"xmlVersion="1.5""#));
    assert!(
        part(&entries, "Contents/content.hpf")
            .contains(r#"<opf:title>보안 점검 리포트 &lt;2026&gt;</opf:title>"#)
    );
    assert!(part(&entries, "Contents/content.hpf").contains("<opf:language>ko</opf:language>"));
    assert!(part(&entries, "Contents/section0.xml").contains(r#"width="59528" height="84186""#));
}

#[test]
fn the_same_document_gives_the_same_bytes() {
    let document = support::sample(Font::Freesentation);
    let first = encode(Format::Hwpx, &document).expect("encode");
    let second = encode(Format::Hwpx, &document).expect("encode");
    assert_eq!(first, second);
}

#[test]
fn the_section_refers_only_to_shapes_the_header_defines() {
    let document = support::sample(Font::Pretendard);
    let bytes = encode(Format::Hwpx, &document).expect("encode hwpx");
    let entries = parts(&bytes);
    let header = part(&entries, "Contents/header.xml");
    let section = part(&entries, "Contents/section0.xml");

    let char_prints = defined(header, "charPr");
    let para_prints = defined(header, "paraPr");
    let border_fills = defined(header, "borderFill");
    let styles = defined(header, "style");
    assert_eq!(char_prints.len(), 9);
    assert_eq!(para_prints.len(), 5);
    assert_eq!(border_fills.len(), 5);
    assert!(styles.contains("0"));

    for value in any_references(section, "charPrIDRef") {
        assert!(char_prints.contains(&value), "charPrIDRef {value}");
    }
    for value in any_references(section, "paraPrIDRef") {
        assert!(para_prints.contains(&value), "paraPrIDRef {value}");
    }
    for value in any_references(section, "borderFillIDRef") {
        assert!(border_fills.contains(&value), "borderFillIDRef {value}");
    }
    for value in any_references(section, "styleIDRef") {
        assert!(styles.contains(&value), "styleIDRef {value}");
    }
    // The first paragraph's outline numbering is the one the header declares.
    let numbering = defined(header, "numbering");
    for value in references(section, "secPr", "outlineShapeIDRef") {
        assert!(numbering.contains(&value), "outlineShapeIDRef {value}");
    }
    // Every font class points at the one face the header declares.
    let font_ids = defined(header, "font");
    assert_eq!(font_ids.len(), 1);
    for value in references(header, "fontRef", "hangul") {
        assert!(font_ids.contains(&value), "fontRef {value}");
    }
    assert!(header.contains(r#"face="Pretendard""#));
    assert!(!header.contains("맑은 고딕"));
}

#[test]
fn every_block_and_text_comes_back_in_the_section() {
    let document = support::sample(Font::System);
    let bytes = encode(Format::Hwpx, &document).expect("encode hwpx");
    let entries = parts(&bytes);
    let header = part(&entries, "Contents/header.xml");
    let section = part(&entries, "Contents/section0.xml");
    let all: String = texts(section).join("\n");

    for expected in [
        "점검 개요",
        "기준: ",
        "KISA 주요 정보통신 기반 시설",
        "A&B \"1\"",
        "이 리포트에는 민감한 정보가 들어 있다.",
        "문단 첫 줄",
        "둘째 줄",
        "• 첫째 항목",
        "• 둘째 항목",
        "점검 결과",
        "W-01 계정 정책",
        "상태",
        "양호",
        "판정 기준",
        "암호 길이 8자 이상",
        "W-02 암호 정책",
        "조치 방법",
        "설정에서 복잡성을 켠다",
        "W-01",
        "12",
        "취약",
    ] {
        assert!(all.contains(expected), "missing {expected:?} in {all}");
    }
    // A newline inside a paragraph is a line break inside the text.
    assert!(section.contains("문단 첫 줄<hp:lineBreak/>둘째 줄"));
    // A page break is the attribute of the paragraph that follows it.
    assert!(section.contains(r#"pageBreak="1""#), "no page break");
    // Headings and table headers are bold; the header defines the bold shape.
    assert!(header.contains("<hh:bold/>"));
    assert!(header.contains(r#"face="맑은 고딕""#));
}

#[test]
fn sheets_do_not_repeat_their_names_and_later_sheets_start_on_a_new_page() {
    use goodgood_document::{Document, Font};
    let mut document = Document::new("제목", "ko-KR", "2026-12-28T00:00:00Z", Font::System);
    document.sheet("요약").paragraph("첫 내용");
    document.sheet("점검 결과").paragraph("둘째 내용");
    let bytes = encode(Format::Hwpx, &document).expect("encode hwpx");
    let entries = parts(&bytes);
    let section = part(&entries, "Contents/section0.xml");
    let all = texts(section).join("\n");
    for expected in ["첫 내용", "둘째 내용"] {
        assert!(all.contains(expected), "missing {expected:?} in {all}");
    }
    assert!(
        !all.contains("요약") && !all.contains("점검 결과"),
        "sheet names were written as paragraphs: {all}"
    );
    let content = part(&entries, "Contents/content.hpf");
    assert!(content.contains("<opf:title>제목</opf:title>"));
    assert!(!content.contains("요약") && !content.contains("점검 결과"));
    assert_eq!(section.matches(r#"pageBreak="1""#).count(), 1);
    // The break belongs to the first paragraph of the second sheet.
    let at = section.find("둘째 내용").expect("second sheet content");
    let opened = &section[..at];
    let paragraph = opened.rfind("<hp:p ").expect("paragraph start");
    assert!(opened[paragraph..].contains(r#"pageBreak="1""#));
}

#[test]
fn the_table_header_cells_keep_their_alignment() {
    let document = support::sample(Font::System);
    let bytes = encode(Format::Hwpx, &document).expect("encode hwpx");
    let entries = parts(&bytes);
    let section = part(&entries, "Contents/section0.xml");
    let at = section
        .find("<hp:t>수</hp:t>")
        .expect("the centered header cell");
    let opened = &section[..at];
    let paragraph = opened.rfind("<hp:p ").expect("paragraph start");
    let close = section[paragraph..].find("</hp:p>").expect("paragraph end") + paragraph;
    let body = &section[paragraph..close];
    assert!(
        body.contains(r#"paraPrIDRef="1""#),
        "centered header uses left paragraph: {body}"
    );
    assert!(
        body.contains(r#"charPrIDRef="1""#),
        "header stays bold: {body}"
    );
}

#[test]
fn the_table_repeats_its_header_and_its_cells_cover_the_grid() {
    use goodgood_document::{Cell, Document, Table};
    let mut document = Document::new("표", "en-US", "2026-12-28T00:00:00Z", Font::System);
    let sheet = document.sheet("점검 결과");
    let mut table = Table {
        header: vec![
            Cell::new("ID"),
            Cell::aligned("수", goodgood_document::Align::Center),
            Cell::new("결과"),
        ],
        rows: Vec::new(),
    };
    table.rows.push(vec![
        Cell::new("W-01"),
        Cell::aligned("12", goodgood_document::Align::End),
        Cell::new("양호"),
    ]);
    table.rows.push(vec![
        Cell::new("W-02"),
        Cell::aligned("3", goodgood_document::Align::End),
        Cell::new("취약"),
    ]);
    sheet.table(table);
    let bytes = encode(Format::Hwpx, &document).expect("encode hwpx");
    let entries = parts(&bytes);
    let section = part(&entries, "Contents/section0.xml");

    assert!(section.contains(r#"repeatHeader="1""#));
    assert!(section.contains(r#"rowCnt="3" colCnt="3""#));
    assert_eq!(section.matches("<hp:tbl ").count(), 1);
    assert_eq!(section.matches("<hp:tr>").count(), 3);
    assert_eq!(section.matches("<hp:tc ").count(), 9);

    let mut addresses: BTreeSet<(u32, u32)> = BTreeSet::new();
    let mut reader = Reader::from_str(section);
    loop {
        match reader.read_event().expect("section xml") {
            Event::Start(e) | Event::Empty(e) if local(e.name().as_ref()) == "cellAddr" => {
                let mut column = None;
                let mut row = None;
                for attr in e.attributes().flatten() {
                    let key = String::from_utf8_lossy(attr.key.as_ref()).into_owned();
                    let value = attr
                        .normalized_value(quick_xml::XmlVersion::Implicit1_0)
                        .map(|value| value.into_owned())
                        .unwrap_or_default();
                    match key.as_str() {
                        "colAddr" => column = value.parse::<u32>().ok(),
                        "rowAddr" => row = value.parse::<u32>().ok(),
                        _ => {}
                    }
                }
                addresses.insert((row.expect("row"), column.expect("column")));
            }
            Event::Eof => break,
            _ => {}
        }
    }
    let expected: BTreeSet<(u32, u32)> = (0..3)
        .flat_map(|row| (0..3).map(move |column| (row, column)))
        .collect();
    assert_eq!(addresses, expected);

    // Every row's cell widths add up to the text width (A4 minus the 10 mm margins).
    let mut reader = Reader::from_str(section);
    let mut cell_widths: Vec<u32> = Vec::new();
    loop {
        match reader.read_event().expect("section xml") {
            Event::Start(e) | Event::Empty(e) if local(e.name().as_ref()) == "cellSz" => {
                for attr in e.attributes().flatten() {
                    if attr.key.as_ref() == b"width" {
                        let value = attr
                            .normalized_value(quick_xml::XmlVersion::Implicit1_0)
                            .expect("width");
                        cell_widths.push(value.parse::<u32>().expect("number"));
                    }
                }
            }
            Event::Eof => break,
            _ => {}
        }
    }
    assert_eq!(cell_widths.len(), 9);
    for row in cell_widths.chunks(3) {
        assert_eq!(row.iter().sum::<u32>(), 53_858);
    }
}

#[test]
fn the_page_margins_are_ten_millimetres_and_record_items_are_table_boxes() {
    use goodgood_document::{Accent, Cell, Document, Record, Table, Text};
    let mut document = Document::new("항목", "ko-KR", "2026-12-28T00:00:00Z", Font::System);
    let sheet = document.sheet("항목별 결과");
    sheet.records(
        "점검 항목",
        vec![
            Record::new("W-01 계정 정책")
                .accent(Accent::Good)
                .field("상태", "양호")
                .list("증적", vec![Text::from("첫 증적"), Text::from("둘째 증적")])
                .blank("예외 사유"),
            Record::new("W-02 암호 정책")
                .accent(Accent::Vulnerable)
                .field("상태", "취약"),
        ],
    );
    let bytes = encode(Format::Hwpx, &document).expect("encode hwpx");
    let entries = parts(&bytes);
    let section = part(&entries, "Contents/section0.xml");

    assert!(
        section.contains(
            r#"<hp:margin header="0" footer="0" gutter="0" left="2835" right="2835" top="2835" bottom="2835"/>"#
        ),
        "{section}"
    );

    // Each item is a two-column table box; the title cell is merged across
    // both columns and the covered cell is omitted.
    assert_eq!(section.matches("<hp:tbl ").count(), 2);
    assert!(section.contains(r#"rowCnt="4" colCnt="2""#), "{section}");
    assert!(section.contains(r#"rowCnt="2" colCnt="2""#), "{section}");
    assert!(
        section.contains(r#"endRowAddr="3" endColAddr="1""#),
        "{section}"
    );
    assert_eq!(section.matches("<hp:tr>").count(), 6);
    assert_eq!(section.matches("<hp:tc ").count(), 10);
    assert!(
        section.contains(
            r#"<hp:cellAddr colAddr="0" rowAddr="0"/><hp:cellSpan colSpan="2" rowSpan="1"/><hp:cellSz width="53858""#
        ),
        "{section}"
    );
    assert!(
        !section.contains(r#"<hp:cellAddr colAddr="1" rowAddr="0"/>"#),
        "{section}"
    );
    // A blank paragraph separates the item boxes.
    let first_end = section.find("</hp:tbl>").expect("first table end");
    let second_start = section[first_end..]
        .find("<hp:tbl ")
        .map(|offset| first_end + offset)
        .expect("second table start");
    let between = &section[first_end..second_start];
    assert!(
        between.contains("<hp:t/>") && between.contains("</hp:p><hp:p "),
        "{between}"
    );

    // A regular table keeps its single-column cells and spans.
    let mut document = Document::new("표", "en-US", "2026-12-28T00:00:00Z", Font::System);
    document.sheet("표").table(Table {
        header: vec![Cell::new("ID")],
        rows: vec![vec![Cell::new("W-01")]],
    });
    let bytes = encode(Format::Hwpx, &document).expect("encode hwpx");
    let entries = parts(&bytes);
    let section = part(&entries, "Contents/section0.xml");
    assert!(!section.contains(r#"colSpan="2""#), "{section}");
}

/// The text colour of the header's character shape `id`.
fn char_color(header: &str, id: &str) -> String {
    let needle = format!(r#"<hh:charPr id="{id}""#);
    let start = header.find(&needle).expect("character shape") + needle.len();
    let end = header[start..].find('>').expect("tag end") + start;
    let tag = &header[start..end];
    let at = tag.find(r#"textColor=""#).expect("textColor") + r#"textColor=""#.len();
    tag[at..].split('"').next().expect("colour").to_owned()
}

/// The charPr id used by the paragraph that draws `text`.
fn text_char_pr(section: &str, text: &str) -> String {
    let needle = format!("<hp:t>{text}</hp:t>");
    let at = section.find(&needle).expect("text in section");
    let start = section[..at].rfind("<hp:p ").expect("paragraph start");
    let body = &section[start..at];
    let run = body.rfind("charPrIDRef=\"").expect("run charPrIDRef") + "charPrIDRef=\"".len();
    body[run..].split('"').next().expect("charPr id").to_owned()
}

#[test]
fn record_pictures_are_bindata_parts_referenced_by_manifest_and_section() {
    use goodgood_document::{Document, Record, Text};
    let mut document = Document::new("그림", "ko-KR", "2026-12-28T00:00:00Z", Font::System);
    let sheet = document.sheet("항목별 결과");
    let first = support::picture(8, 4);
    let second = support::picture(4, 8);
    sheet.records(
        "점검 항목",
        vec![
            Record::new("W-01 계정 정책")
                .field("상태", "양호")
                .picture(first.clone(), Some(Text::plain("증적"))),
            Record::new("W-02 암호 정책")
                .field("상태", "취약")
                .picture(second.clone(), None),
        ],
    );
    let bytes = encode(Format::Hwpx, &document).expect("encode hwpx");
    let encoded_again = encode(Format::Hwpx, &document).expect("encode hwpx");
    assert_eq!(bytes, encoded_again, "two encodings differ");

    let entries = parts(&bytes);
    let names: Vec<&str> = entries.iter().map(|(name, _, _)| name.as_str()).collect();
    for base in PARTS {
        assert!(names.contains(&base), "missing {base}");
    }
    let data = |name: &str| -> Vec<u8> {
        entries
            .iter()
            .find(|(entry, _, _)| entry == name)
            .unwrap_or_else(|| panic!("missing {name}"))
            .2
            .clone()
    };
    assert_eq!(data("BinData/image1.png"), first);
    assert_eq!(data("BinData/image2.png"), second);
    let content = part(&entries, "Contents/content.hpf");
    let section = part(&entries, "Contents/section0.xml");
    well_formed(content);
    well_formed(section);
    assert!(content.contains(
        r#"<opf:item id="image1" href="BinData/image1.png" media-type="image/png" isEmbeded="1"/>"#
    ));
    assert!(content.contains(
        r#"<opf:item id="image2" href="BinData/image2.png" media-type="image/png" isEmbeded="1"/>"#
    ));
    let manifest_ids = defined(content, "item");
    let refs = references(section, "img", "binaryItemIDRef");
    assert_eq!(refs, ["image1", "image2"]);
    for reference in &refs {
        assert!(manifest_ids.contains(reference), "unresolved {reference}");
    }
    let pic_ids = references(section, "pic", "id");
    assert_eq!(pic_ids.len(), 2);
    assert_ne!(pic_ids[0], pic_ids[1], "picture ids repeat");
    assert_eq!(section.matches("<hp:pic ").count(), 2);
    // The wider picture fits the text width; the taller one fits the height.
    assert!(
        section.contains(r#"<hp:orgSz width="53292" height="26646"/>"#),
        "{section}"
    );
    assert!(
        section.contains(r#"<hp:orgSz width="22500" height="45000"/>"#),
        "{section}"
    );
    let pic_width = 53292u32;
    assert!(pic_width <= 53_858);
    // Hancom clips the picture to imgClip; a zero clip hides it completely.
    assert!(
        section.contains(r#"<hp:imgClip left="0" right="53292" top="0" bottom="26646"/>"#),
        "{section}"
    );
    assert!(section.contains(r#"<hp:imgClip left="0" right="22500" top="0" bottom="45000"/>"#));
    assert_eq!(
        section.matches(r#"effect="REAL_PIC" alpha="0"/>"#).count(),
        2
    );
    assert_eq!(section.matches("</hp:pic><hp:t/></hp:run>").count(), 2);

    // An empty picture is left out entirely.
    let mut empty = Document::new("빈 그림", "ko-KR", "2026-12-28T00:00:00Z", Font::System);
    empty.sheet("항목별 결과").records(
        "점검 항목",
        vec![
            Record::new("W-01")
                .field("상태", "양호")
                .picture(Vec::new(), Some(Text::plain("증적"))),
        ],
    );
    let bytes = encode(Format::Hwpx, &empty).expect("encode hwpx");
    let entries = parts(&bytes);
    let names: Vec<&str> = entries.iter().map(|(name, _, _)| name.as_str()).collect();
    assert_eq!(names, PARTS);
    assert!(!part(&entries, "Contents/section0.xml").contains("<hp:pic "));
}

#[test]
fn header_colours_tables_notices_and_item_titles_follow_the_stylesheet() {
    use goodgood_document::{Accent, Document, Record};
    let mut document = Document::new("색", "ko-KR", "2026-12-28T00:00:00Z", Font::System);
    let sheet = document.sheet("요약");
    sheet.notice("고지 문단");
    sheet.table(goodgood_document::Table {
        header: vec![goodgood_document::Cell::new("ID")],
        rows: vec![vec![goodgood_document::Cell::new("W-01")]],
    });
    let accents = [
        ("good", Accent::Good, "#1a7f37"),
        ("vulnerable", Accent::Vulnerable, "#b42318"),
        ("manual", Accent::Manual, "#9a6700"),
        ("notApplicable", Accent::NotApplicable, "#8c959f"),
        ("unreadable", Accent::Unreadable, "#57606a"),
    ];
    sheet.records(
        "항목",
        accents
            .iter()
            .map(|(id, accent, _)| Record::new(*id).accent(*accent).field("상태", *id))
            .collect(),
    );
    let bytes = encode(Format::Hwpx, &document).expect("encode hwpx");
    let entries = parts(&bytes);
    let header = part(&entries, "Contents/header.xml");
    let section = part(&entries, "Contents/section0.xml");

    assert_eq!(char_color(header, "0"), "#1b1f24");
    assert_eq!(char_color(header, "1"), "#1b1f24");
    assert_eq!(char_color(header, "3"), "#1b1f24");
    for (title, _, color) in accents {
        let id = text_char_pr(section, title);
        assert_eq!(char_color(header, &id), color);
    }
    // The record title shape is 11.25pt bold with space below.
    assert!(header.contains(r##"<hh:charPr id="5" height="1125" textColor="#b42318""##));
    assert!(header.contains(r##"<hh:paraPr id="3" tabPrIDRef="0""##));
    assert!(header.contains(r##"<hc:next value="450" unit="HWPUNIT"/>"##));

    // Table cells use the stylesheet border and header shading.
    let table_cell = header
        .find(r##"<hh:borderFill id="3""##)
        .expect("cell border fill");
    let table_cell = &header[table_cell..table_cell + 800];
    assert!(table_cell.contains(r##"color="#c9ced6""##));
    let table_header = header
        .find(r##"<hh:borderFill id="4""##)
        .expect("header border fill");
    let table_header = &header[table_header..table_header + 900];
    assert!(table_header.contains(r##"color="#c9ced6""##));
    assert!(table_header.contains(r##"faceColor="#f1f3f6""##));

    // The notice uses the tinted paragraph fill with a left bar.
    let notice = header
        .find(r##"<hh:borderFill id="5""##)
        .expect("notice border fill");
    let notice = &header[notice..notice + 1100];
    assert!(notice.contains(r##"faceColor="#fff8e5""##));
    assert!(notice.contains(r##"leftBorder type="SOLID""##));
    assert!(notice.contains(r##"color="#9a6700""##));
    assert!(header.contains(r##"<hh:paraPr id="4" tabPrIDRef="0""##));
    let notice_at = section.find("<hp:t>고지 문단</hp:t>").expect("notice text");
    let notice_start = section[..notice_at].rfind("<hp:p ").expect("notice start");
    let notice_open = &section[notice_start..notice_at];
    assert!(notice_open.contains(r##"paraPrIDRef="4""##));
}
