//! The PDF encoder writes a well-formed PDF 1.7, subsets the bundled fonts,
//! repeats table headers, draws missing characters as boxes and gives the same
//! bytes for the same document.

use std::collections::{BTreeMap, BTreeSet};
use std::io::Read;

use goodgood_document::font::Family;
use goodgood_document::{
    Accent, Align, Cell, Document, Field, Font, Format, Record, Table, Text, encode_with_notes,
};
use skrifa::instance::{LocationRef, Size};
use skrifa::{FontRef, MetadataProvider, Tag};

mod support;

fn find(haystack: &[u8], needle: &[u8], from: usize) -> Option<usize> {
    haystack
        .get(from..)?
        .windows(needle.len())
        .position(|window| window == needle)
        .map(|position| position + from)
}

fn rfind(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || haystack.len() < needle.len() {
        return None;
    }
    (0..=haystack.len() - needle.len())
        .rev()
        .find(|&start| &haystack[start..start + needle.len()] == needle)
}

struct Pdf {
    objects: BTreeMap<usize, Vec<u8>>,
    startxref: usize,
    xref: usize,
}

fn parse_pdf(bytes: &[u8]) -> Pdf {
    assert!(bytes.starts_with(b"%PDF-1.7"), "bad header");
    assert!(bytes.ends_with(b"%%EOF"), "bad trailer");
    let startxref = rfind(bytes, b"startxref").expect("startxref");
    let rest = std::str::from_utf8(&bytes[startxref + 9..]).expect("trailer");
    let xref: usize = rest
        .trim()
        .lines()
        .next()
        .expect("xref offset")
        .trim()
        .parse()
        .expect("xref number");
    assert!(
        bytes[xref..].starts_with(b"xref\n0 "),
        "xref does not start a table"
    );
    let after = &bytes[xref + 5..];
    let line_end = after
        .iter()
        .position(|&byte| byte == b'\n')
        .expect("xref header");
    let header = std::str::from_utf8(&after[..line_end]).expect("xref header utf8");
    let count: usize = header[2..].parse().expect("object count");
    let mut position = xref + 5 + line_end + 1;
    assert_eq!(&bytes[position..position + 20], b"0000000000 65535 f \n");
    position += 20;
    let mut offsets = Vec::new();
    for id in 1..count {
        let entry = &bytes[position..position + 20];
        let offset: usize = std::str::from_utf8(&entry[..10])
            .expect("offset text")
            .parse()
            .expect("offset");
        let prefix = format!("{id} 0 obj");
        assert!(
            bytes[offset..].starts_with(prefix.as_bytes()),
            "object {id} offset {offset} does not point at its header"
        );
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
    let trailer_start = rfind(bytes, b"\ntrailer\n").expect("trailer") + b"\ntrailer\n".len();
    let trailer_text = String::from_utf8_lossy(&bytes[trailer_start..startxref]);
    assert!(trailer_text.contains(&format!("/Size {count}")));
    assert!(trailer_text.contains("/Root 1 0 R"));
    assert!(trailer_text.contains("/Info "));
    Pdf {
        objects,
        startxref,
        xref,
    }
}

fn stream_bytes(object: &[u8]) -> Vec<u8> {
    let marker = b"\nstream\n";
    let start = find(object, marker, 0).expect("stream marker");
    let header = &object[..start];
    let end = rfind(object, b"\nendstream").expect("endstream marker");
    let payload = &object[start + marker.len()..end];
    if find(header, b"/Filter /FlateDecode", 0).is_some() {
        let mut decoder = flate2::read::ZlibDecoder::new(payload);
        let mut out = Vec::new();
        decoder.read_to_end(&mut out).expect("inflate stream");
        out
    } else {
        payload.to_vec()
    }
}

fn is_stream(object: &[u8]) -> bool {
    find(object, b"\nstream\n", 0).is_some()
}

fn extract_ref(object: &[u8], key: &[u8]) -> usize {
    let start = find(object, key, 0)
        .unwrap_or_else(|| panic!("missing {:?}", String::from_utf8_lossy(key)))
        + key.len();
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

fn page_object_ids(pdf: &Pdf) -> Vec<usize> {
    let tree = String::from_utf8_lossy(&pdf.objects[&2]).into_owned();
    let start = tree.find("/Kids [").expect("kids start") + "/Kids [".len();
    let end = tree[start..].find(']').expect("kids end") + start;
    let tokens: Vec<&str> = tree[start..end].split_whitespace().collect();
    let mut ids = Vec::new();
    let mut index = 0;
    while index + 2 < tokens.len() {
        if tokens[index + 1] == "0" && tokens[index + 2] == "R" {
            ids.push(tokens[index].parse().expect("page id"));
            index += 3;
        } else {
            index += 1;
        }
    }
    ids
}

fn utf16_title(object: &[u8]) -> String {
    let text = String::from_utf8_lossy(object);
    let start = text.find("/Title <").expect("title start") + "/Title <".len();
    let end = text[start..].find('>').expect("title end") + start;
    let hex = &text[start..end];
    assert!(hex.starts_with("FEFF"), "title is not UTF-16BE: {hex}");
    let units: Vec<u16> = hex
        .as_bytes()
        .chunks(4)
        .map(|chunk| {
            u16::from_str_radix(std::str::from_utf8(chunk).expect("hex"), 16).expect("unit")
        })
        .collect();
    String::from_utf16(&units)
        .expect("utf16")
        .trim_start_matches('\u{FEFF}')
        .to_owned()
}

#[test]
fn the_outline_bookmarks_each_sheet_on_its_first_page() {
    let mut document = Document::new("책갈피", "ko-KR", "2026-12-28T00:00:00Z", Font::Pretendard);
    for name in ["첫째 시트", "둘째 시트", "셋째 시트"] {
        let sheet = document.sheet(name);
        sheet.heading(2, format!("{name} 본문"));
    }
    let (bytes, _) = encode_ok(&document);
    let pdf = parse_pdf(&bytes);
    let page_ids = page_object_ids(&pdf);
    assert_eq!(page_ids.len(), 3);
    let catalog = &pdf.objects[&1];
    let root_id = extract_ref(catalog, b"/Outlines ");
    let root = String::from_utf8_lossy(&pdf.objects[&root_id]);
    assert!(root.contains("/Type /Outlines"), "{root}");
    assert!(root.contains("/Count 3"), "{root}");
    let names = ["첫째 시트", "둘째 시트", "셋째 시트"];
    let mut outline_id = extract_ref(root.as_bytes(), b"/First ");
    for (index, name) in names.iter().enumerate() {
        let body = pdf.objects.get(&outline_id).expect("outline item");
        assert_eq!(&utf16_title(body), name);
        assert_eq!(
            extract_ref(body, b"/Dest ["),
            page_ids[index],
            "bookmark {index} does not point at its sheet's first page"
        );
        if index + 1 < names.len() {
            outline_id = extract_ref(body, b"/Next ");
        } else {
            assert!(find(body, b"/Next ", 0).is_none());
        }
    }
}

struct Page {
    fonts: BTreeMap<String, usize>,
    content: Vec<u8>,
}

fn pages(pdf: &Pdf) -> Vec<Page> {
    let mut out = Vec::new();
    for body in pdf.objects.values() {
        if find(body, b"/Type /Page ", 0).is_none() {
            continue;
        }
        assert!(
            find(body, b"/MediaBox [0 0 595.28 841.84]", 0).is_some(),
            "page is not A4"
        );
        let text = String::from_utf8_lossy(body).into_owned();
        let start = text.find("/Font << ").expect("font resources") + "/Font << ".len();
        let end = text[start..].find(" >>").expect("font resources end") + start;
        let mut fonts = BTreeMap::new();
        let tokens: Vec<&str> = text[start..end].split_whitespace().collect();
        for chunk in tokens.chunks(4) {
            if let [name, id, generation, reference] = chunk {
                assert_eq!(*generation, "0");
                assert_eq!(*reference, "R");
                fonts.insert(
                    name.trim_start_matches('/').to_owned(),
                    id.parse::<usize>().expect("font object id"),
                );
            }
        }
        let content_id = extract_ref(body, b"/Contents ");
        let content = stream_bytes(pdf.objects.get(&content_id).expect("content stream object"));
        out.push(Page { fonts, content });
    }
    out
}

fn parse_tounicode(data: &[u8]) -> BTreeMap<u16, char> {
    let text = std::str::from_utf8(data).expect("cmap utf8");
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

fn page_font_maps(pdf: &Pdf, page: &Page) -> BTreeMap<String, BTreeMap<u16, char>> {
    let mut out = BTreeMap::new();
    for (name, type0_id) in &page.fonts {
        let type0 = pdf.objects.get(type0_id).expect("type0 font");
        let to_unicode_id = extract_ref(type0, b"/ToUnicode ");
        let cmap = stream_bytes(pdf.objects.get(&to_unicode_id).expect("ToUnicode stream"));
        out.insert(name.clone(), parse_tounicode(&cmap));
    }
    out
}

/// The drawn lines of a page in content order, decoded through ToUnicode.
fn page_lines(pdf: &Pdf, page: &Page) -> Vec<String> {
    let maps = page_font_maps(pdf, page);
    let content = std::str::from_utf8(&page.content).expect("content utf8");
    let mut lines: Vec<String> = Vec::new();
    let mut current_font = String::new();
    let mut current_y: Option<f32> = None;
    for line in content.lines() {
        if let Some(before_tf) = line.find(" Tf ") {
            let prefix = &line[..before_tf];
            if let Some(slash) = prefix.rfind('/') {
                current_font = prefix[slash + 1..]
                    .chars()
                    .take_while(|ch| ch.is_ascii_alphanumeric())
                    .collect();
            }
        }
        if let Some(tm) = line.find(" Tm ") {
            let prefix = &line[..tm];
            let numbers: Vec<&str> = prefix.split_whitespace().collect();
            if let Some(y) = numbers.last().and_then(|value| value.parse::<f32>().ok())
                && current_y.is_none_or(|previous| (y - previous).abs() > 0.01)
            {
                lines.push(String::new());
                current_y = Some(y);
            }
        }
        let Some(start) = line.find('<') else {
            continue;
        };
        let Some(offset) = line[start..].find('>') else {
            continue;
        };
        let hex = &line[start + 1..start + offset];
        let map = maps.get(&current_font);
        let mut decoded = String::new();
        for chunk in hex.as_bytes().chunks(4) {
            let Ok(part) = std::str::from_utf8(chunk) else {
                decoded.push('\u{FFFD}');
                continue;
            };
            let Ok(gid) = u16::from_str_radix(part, 16) else {
                decoded.push('\u{FFFD}');
                continue;
            };
            match map.and_then(|entries| entries.get(&gid)) {
                Some(ch) => decoded.push(*ch),
                None => decoded.push('\u{FFFD}'),
            }
        }
        if let Some(last) = lines.last_mut() {
            last.push_str(&decoded);
        } else {
            lines.push(decoded);
        }
    }
    lines
}

fn page_text(pdf: &Pdf, page: &Page) -> String {
    page_lines(pdf, page).join("\n")
}

#[derive(Clone, Debug)]
struct TextRun {
    x: f32,
    y: f32,
    size: f32,
    color: [f32; 3],
    text: String,
    width: f32,
}

fn page_text_runs(pdf: &Pdf, page: &Page) -> Vec<TextRun> {
    let maps = page_font_maps(pdf, page);
    let widths = font_widths(pdf, page);
    let content = std::str::from_utf8(&page.content).expect("content utf8");
    let mut runs = Vec::new();
    for line in content.lines() {
        let tokens: Vec<&str> = line.split_whitespace().collect();
        let Some(tf) = tokens.iter().position(|token| *token == "Tf") else {
            continue;
        };
        let Some(rg) = tokens.iter().position(|token| *token == "rg") else {
            continue;
        };
        let Some(tm) = tokens.iter().position(|token| *token == "Tm") else {
            continue;
        };
        if tf < 2 || rg < 3 || tm < 2 || tokens.len() <= tm + 2 {
            continue;
        }
        let Ok(size) = tokens[tf - 1].parse::<f32>() else {
            continue;
        };
        let Ok(x) = tokens[tm - 2].parse::<f32>() else {
            continue;
        };
        let Ok(y) = tokens[tm - 1].parse::<f32>() else {
            continue;
        };
        let Ok(r) = tokens[rg - 3].parse::<f32>() else {
            continue;
        };
        let Ok(g) = tokens[rg - 2].parse::<f32>() else {
            continue;
        };
        let Ok(b) = tokens[rg - 1].parse::<f32>() else {
            continue;
        };
        let font = tokens[tf - 2].trim_start_matches('/').to_owned();
        let hex = tokens[tm + 1].trim_start_matches('<').trim_end_matches('>');
        let map = maps.get(&font);
        let width_table = widths.get(&font);
        let mut text = String::new();
        let mut width = 0.0;
        for chunk in hex.as_bytes().chunks(4) {
            let Ok(part) = std::str::from_utf8(chunk) else {
                continue;
            };
            let Ok(gid) = u16::from_str_radix(part, 16) else {
                continue;
            };
            match map.and_then(|entries| entries.get(&gid)) {
                Some(ch) => text.push(*ch),
                None => text.push('\u{FFFD}'),
            }
            width += width_table
                .and_then(|table| table.get(&gid))
                .copied()
                .unwrap_or(1000.0)
                / 1000.0
                * size;
        }
        runs.push(TextRun {
            x,
            y,
            size,
            color: [r, g, b],
            text,
            width,
        });
    }
    runs
}

#[allow(dead_code)]
#[derive(Clone, Debug)]
struct FillRect {
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    color: [f32; 3],
}

fn fill_rects(page: &Page) -> Vec<FillRect> {
    let content = std::str::from_utf8(&page.content).expect("content utf8");
    let mut out = Vec::new();
    for line in content.lines() {
        let tokens: Vec<&str> = line.split_whitespace().collect();
        if tokens.len() != 10 || tokens[3] != "rg" || tokens[8] != "re" || tokens[9] != "f" {
            continue;
        }
        let values: Vec<f32> = tokens[..8]
            .iter()
            .enumerate()
            .filter(|(index, _)| *index != 3)
            .filter_map(|(_, value)| value.parse::<f32>().ok())
            .collect();
        if values.len() != 7 {
            continue;
        }
        out.push(FillRect {
            x: values[3],
            y: values[4],
            w: values[5],
            h: values[6],
            color: [values[0], values[1], values[2]],
        });
    }
    out
}

fn color_is(actual: [f32; 3], expected: [u8; 3]) -> bool {
    actual
        .iter()
        .zip(expected)
        .all(|(actual, expected)| (actual - f32::from(expected) / 255.0).abs() < 0.001)
}

fn encode_ok(document: &Document) -> (Vec<u8>, goodgood_document::Notes) {
    encode_with_notes(Format::Pdf, document).expect("encode pdf")
}

fn subset_num_glyphs(subset: &[u8]) -> u16 {
    assert_eq!(
        u16::from_be_bytes([subset[0], subset[1]]),
        0x0001,
        "subset is not TrueType"
    );
    let tables = u16::from_be_bytes([subset[4], subset[5]]) as usize;
    for index in 0..tables {
        let at = 12 + index * 16;
        if &subset[at..at + 4] == b"maxp" {
            let offset = u32::from_be_bytes(subset[at + 8..at + 12].try_into().unwrap()) as usize;
            return u16::from_be_bytes([subset[offset + 4], subset[offset + 5]]);
        }
    }
    panic!("subset has no maxp table");
}

fn font_subset_objects(pdf: &Pdf) -> Vec<(String, Vec<u8>, Vec<u8>, String)> {
    let mut out = Vec::new();
    for body in pdf.objects.values() {
        if find(body, b"/Subtype /CIDFontType2", 0).is_none() {
            continue;
        }
        let text = String::from_utf8_lossy(body).into_owned();
        let base = text
            .split("/BaseFont /")
            .nth(1)
            .and_then(|rest| rest.split_whitespace().next())
            .expect("base font")
            .to_owned();
        let descriptor_id = extract_ref(body, b"/FontDescriptor ");
        let descriptor = pdf.objects.get(&descriptor_id).expect("font descriptor");
        let file_id = extract_ref(descriptor, b"/FontFile2 ");
        let subset = stream_bytes(pdf.objects.get(&file_id).expect("font file stream"));
        let widths = text
            .split("/W ")
            .nth(1)
            .and_then(|rest| rest.split(']').next())
            .map(|rest| format!("{rest}]"))
            .unwrap_or_default();
        out.push((base, subset, widths.into_bytes(), text));
    }
    out
}

#[test]
fn structure_xref_streams_and_metadata() {
    let document = support::sample(Font::System);
    let (bytes, _) = encode_ok(&document);
    let pdf = parse_pdf(&bytes);
    assert!(pdf.objects.contains_key(&1));
    assert!(pdf.objects.contains_key(&2));
    assert!(pdf.startxref > pdf.xref);

    let mut streams = 0;
    for body in pdf.objects.values() {
        if is_stream(body) {
            let decoded = stream_bytes(body);
            streams += 1;
            // Every compressed stream must inflate; the font streams start
            // with the TrueType signature.
            if find(body, b"/Length1 ", 0).is_some() {
                assert!(decoded.starts_with(&[0x00, 0x01, 0x00, 0x00]));
            } else {
                assert!(!decoded.is_empty());
            }
        }
    }
    assert!(streams >= 4, "expected content, font, ToUnicode streams");

    let catalog = &pdf.objects[&1];
    let catalog_text = String::from_utf8_lossy(catalog);
    assert!(catalog_text.contains("/Lang (ko-KR)"));
    assert!(catalog_text.contains("/Type /Catalog"));

    let info: Vec<&Vec<u8>> = pdf
        .objects
        .values()
        .filter(|body| find(body, b"/Producer (GoodGood)", 0).is_some())
        .collect();
    assert_eq!(info.len(), 1, "one Info dictionary");
    let info_text = String::from_utf8_lossy(info[0]);
    assert!(info_text.contains("/Title <FEFF"));
    assert!(info_text.contains("/CreationDate (D:20261228093007Z)"));
    assert!(!info_text.contains("/ModDate"));
    assert!(!info_text.contains("/Author"));
    assert!(!info_text.contains("/Creator"));

    let page_list = pages(&pdf);
    assert!(page_list.len() >= 2);
    for page in &page_list {
        let content = std::str::from_utf8(&page.content).expect("content");
        assert!(content.contains("Tj"));
    }
}

#[test]
fn subset_font_has_only_used_glyphs_and_tounicode_round_trips() {
    let mut document = Document::new(
        "글꼴 시험",
        "ko-KR",
        "2026-12-28T09:30:07Z",
        Font::Pretendard,
    );
    let sheet = document.sheet("본문");
    sheet.paragraph("가나다 ABC 123");

    let (bytes, notes) = encode_ok(&document);
    assert_eq!(notes.missing_glyphs, 0);
    let pdf = parse_pdf(&bytes);
    let page_list = pages(&pdf);
    assert_eq!(page_list.len(), 1);
    let lines = page_lines(&pdf, &page_list[0]);
    assert!(
        lines.iter().any(|line| line == "가나다 ABC 123"),
        "ToUnicode does not reproduce the paragraph: {lines:?}"
    );
    let all_text: String = lines.concat();
    assert!(!all_text.contains('\u{FFFD}'), "unmapped CID in content");
    assert!(all_text.contains("1 / 1"));

    let fonts = font_subset_objects(&pdf);
    assert_eq!(fonts.len(), 1, "only the regular face is used");
    let (_, subset, widths, cid_object) = &fonts[0];
    assert!(cid_object.contains("/DW 1000"));
    assert!(widths.starts_with(b"["));
    assert!(cid_object.contains("/CIDToGIDMap /Identity"));

    let faces = Family::Pretendard.load().expect("bundled font");
    let original = faces.regular;
    let expected = expected_subset_glyphs(original, &all_text);
    assert_eq!(
        usize::from(subset_num_glyphs(subset)),
        expected,
        "subset glyph count does not match used glyphs plus composites and .notdef"
    );

    // The widths are corrected with the face's units per em.
    let font = FontRef::from_index(original, 0).expect("font");
    let metrics = font.metrics(Size::unscaled(), LocationRef::default());
    let upem = metrics.units_per_em as f32;
    let widths_text = std::str::from_utf8(widths).expect("widths");
    let mut numbers = widths_text.split(|c: char| !c.is_ascii_digit() && c != '.');
    let values: Vec<f32> = numbers
        .by_ref()
        .filter(|part| !part.is_empty())
        .filter_map(|part| part.parse::<f32>().ok())
        .collect();
    assert!(values.len() >= 2);
    let maximum = 1000.0 * upem;
    assert!(
        values
            .iter()
            .all(|value| *value > 0.0 && *value <= maximum + 1.0)
    );
}

fn expected_subset_glyphs(data: &[u8], text: &str) -> usize {
    let font = FontRef::from_index(data, 0).expect("original font");
    let charmap = font.charmap();
    let metrics = font.metrics(Size::unscaled(), LocationRef::default());
    let glyph_count = metrics.glyph_count as usize;
    let head = font.table_data(Tag::new(b"head")).expect("head");
    let long_loca = i16::from_be_bytes([head.as_bytes()[50], head.as_bytes()[51]]) != 0;
    let loca = font.table_data(Tag::new(b"loca")).expect("loca");
    let glyf = font.table_data(Tag::new(b"glyf")).expect("glyf");
    let (loca, glyf) = (loca.as_bytes(), glyf.as_bytes());
    let components = |gid: u16| -> Vec<u16> {
        let index = usize::from(gid);
        if index >= glyph_count {
            return Vec::new();
        }
        let (start, end) = if long_loca {
            let start =
                u32::from_be_bytes(loca[index * 4..index * 4 + 4].try_into().unwrap()) as usize;
            let end = u32::from_be_bytes(
                loca[(index + 1) * 4..(index + 1) * 4 + 4]
                    .try_into()
                    .unwrap(),
            ) as usize;
            (start, end)
        } else {
            let start =
                u16::from_be_bytes(loca[index * 2..index * 2 + 2].try_into().unwrap()) as usize * 2;
            let end = u16::from_be_bytes(
                loca[(index + 1) * 2..(index + 1) * 2 + 2]
                    .try_into()
                    .unwrap(),
            ) as usize
                * 2;
            (start, end)
        };
        let Some(body) = glyf.get(start..end) else {
            return Vec::new();
        };
        if body.len() < 10 || i16::from_be_bytes([body[0], body[1]]) >= 0 {
            return Vec::new();
        }
        let mut out = Vec::new();
        let mut at = 10usize;
        while let Some(flags_bytes) = body.get(at..at + 4) {
            let flags = u16::from_be_bytes([flags_bytes[0], flags_bytes[1]]);
            let glyph = u16::from_be_bytes([flags_bytes[2], flags_bytes[3]]);
            out.push(glyph);
            at += 4;
            at += if flags & 0x0001 != 0 { 4 } else { 2 };
            if flags & 0x0008 != 0 {
                at += 2;
            } else if flags & 0x0040 != 0 {
                at += 4;
            } else if flags & 0x0080 != 0 {
                at += 8;
            }
            if flags & 0x0020 == 0 {
                break;
            }
        }
        out
    };
    let mut gids: BTreeSet<u16> = BTreeSet::new();
    let mut stack = Vec::new();
    for ch in text.chars() {
        if let Some(gid) = charmap.map(ch) {
            let id = gid.to_u32() as u16;
            if id != 0 && gids.insert(id) {
                stack.push(id);
            }
        }
    }
    while let Some(gid) = stack.pop() {
        for component in components(gid) {
            if usize::from(component) < glyph_count && gids.insert(component) {
                stack.push(component);
            }
        }
    }
    gids.len() + 1
}

#[test]
fn closing_punctuation_never_starts_a_wrapped_line() {
    let mut document = Document::new("줄바꿈", "ko-KR", "2026-12-28T00:00:00Z", Font::Pretendard);
    let repeated = "가.".repeat(120);
    let sheet = document.sheet("본문");
    sheet.paragraph(repeated.clone());
    let (bytes, _) = encode_ok(&document);
    let pdf = parse_pdf(&bytes);
    let page_list = pages(&pdf);
    let mut body = String::new();
    for page in &page_list {
        for line in page_lines(&pdf, page) {
            let trimmed = line.trim_end_matches("1 / 1");
            if let Some(first) = trimmed.chars().next() {
                assert_ne!(first, '.', "closing punctuation starts line: {trimmed:?}");
            }
            body.push_str(trimmed);
        }
    }
    assert!(
        body.starts_with(&repeated),
        "wrapped text lost characters: {} vs {}",
        body.len(),
        repeated.len()
    );
}

fn table_document(rows: usize) -> Document {
    let mut document = Document::new("표 시험", "ko-KR", "2026-12-28T00:00:00Z", Font::Pretendard);
    let sheet = document.sheet("표");
    let mut table = Table {
        header: vec![
            Cell::new("번호"),
            Cell::new("내용"),
            Cell::aligned("값", Align::End),
        ],
        rows: Vec::new(),
    };
    for index in 0..rows {
        table.rows.push(vec![
            Cell::new(format!("W-{index:03}")),
            Cell::new(format!("항목 설명 {index}")),
            Cell::aligned(format!("{index}"), Align::End),
        ]);
    }
    sheet.table(table);
    document
}

fn font_widths(pdf: &Pdf, page: &Page) -> BTreeMap<String, BTreeMap<u16, f32>> {
    let mut out = BTreeMap::new();
    for (name, type0_id) in &page.fonts {
        let type0 = pdf.objects.get(type0_id).expect("type0 font");
        let cid_id = extract_ref(type0, b"/DescendantFonts [");
        let cid = pdf.objects.get(&cid_id).expect("cid font");
        let text = String::from_utf8_lossy(cid);
        let start = text.find("/W ").expect("widths start") + "/W ".len();
        let end = text.find("/CIDToGIDMap").expect("widths end");
        let tokens: Vec<&str> = text[start..end].split_whitespace().collect();
        let mut widths = BTreeMap::new();
        let mut index = 0;
        while index + 1 < tokens.len() {
            if let (Ok(gid), Some(width)) = (
                tokens[index].trim_start_matches('[').parse::<u16>(),
                tokens[index + 1]
                    .trim_start_matches('[')
                    .trim_end_matches(']')
                    .parse::<f32>()
                    .ok(),
            ) {
                widths.insert(gid, width);
            }
            index += 2;
        }
        out.insert(name.clone(), widths);
    }
    out
}

#[test]
fn long_closing_punctuation_stays_inside_the_text_width() {
    let mut document = Document::new("점", "ko-KR", "2026-12-28T00:00:00Z", Font::Pretendard);
    let text = ".".repeat(500);
    let sheet = document.sheet("본문");
    sheet.paragraph(text);
    let (bytes, _) = encode_ok(&document);
    let pdf = parse_pdf(&bytes);
    let page_list = pages(&pdf);
    let mut seen = 0;
    let mut lines_drawn = 0;
    let right_edge = 595.28 - 14.0 * 72.0 / 25.4;
    for page in &page_list {
        let widths = font_widths(&pdf, page);
        let content = std::str::from_utf8(&page.content).expect("content");
        for line in content.lines() {
            let Some(start) = line.find('<') else {
                continue;
            };
            let Some(offset) = line[start..].find('>') else {
                continue;
            };
            let tm = line.find(" Tm ").expect("text matrix");
            let numbers: Vec<&str> = line[..tm].split_whitespace().collect();
            let x: f32 = numbers[numbers.len() - 2].parse().expect("x");
            let tf = line.find(" Tf ").expect("font operator");
            let font_tokens: Vec<&str> = line[..tf].split_whitespace().collect();
            let font = font_tokens[font_tokens.len() - 2].trim_start_matches('/');
            let size: f32 = font_tokens[font_tokens.len() - 1]
                .parse()
                .expect("font size");
            let table = widths.get(font).expect("font widths");
            let hex = &line[start + 1..start + offset];
            lines_drawn += 1;
            let mut advance = 0.0;
            for chunk in hex.as_bytes().chunks(4) {
                let gid =
                    u16::from_str_radix(std::str::from_utf8(chunk).expect("hex"), 16).expect("gid");
                advance += table.get(&gid).copied().unwrap_or(1000.0) / 1000.0 * size;
                if (size - 10.5).abs() < 0.01 {
                    seen += 1;
                }
            }
            assert!(
                x + advance <= right_edge + 0.05,
                "text run ends at {} beyond {}",
                x + advance,
                right_edge
            );
        }
    }
    assert_eq!(seen, 500, "every punctuation mark was drawn");
    assert!(lines_drawn > 1, "the long line should wrap");
}

#[test]
fn table_header_repeats_on_every_page() {
    let document = table_document(160);
    let (bytes, _) = encode_ok(&document);
    let pdf = parse_pdf(&bytes);
    let page_list = pages(&pdf);
    assert!(page_list.len() >= 3, "table did not span pages");
    let total = page_list.len();
    for (index, page) in page_list.iter().enumerate() {
        let text = page_text(&pdf, page);
        assert!(text.contains("번호"), "page {} lost header", index + 1);
        assert!(text.contains("내용"), "page {} lost header", index + 1);
        assert!(text.contains("값"), "page {} lost header", index + 1);
        assert!(
            text.contains(&format!("{} / {}", index + 1, total)),
            "page {} has no page number: {text}",
            index + 1
        );
    }
}

fn multiline(lines: usize, prefix: &str) -> String {
    (0..lines)
        .map(|index| format!("{prefix} {index}"))
        .collect::<Vec<_>>()
        .join("\n")
}

#[test]
fn a_header_taller_than_a_page_is_split_and_the_table_ends() {
    let mut document = Document::new(
        "긴 머리글",
        "ko-KR",
        "2026-12-28T00:00:00Z",
        Font::Pretendard,
    );
    let sheet = document.sheet("표");
    sheet.table(Table {
        header: vec![Cell::new(multiline(52, "머리글"))],
        rows: vec![vec![Cell::new("데이터 행")]],
    });
    let (bytes, _) = encode_ok(&document);
    let pdf = parse_pdf(&bytes);
    let page_list = pages(&pdf);
    assert_eq!(
        page_list.len(),
        2,
        "a 52-line header and a row span two pages"
    );
    let first = page_text(&pdf, &page_list[0]);
    let second = page_text(&pdf, &page_list[1]);
    assert!(first.contains("머리글 0"), "{first}");
    assert!(first.contains("머리글 40"), "{first}");
    assert!(!first.contains("머리글 51"), "{first}");
    assert!(second.contains("머리글 51"), "{second}");
    assert!(second.contains("데이터 행"), "{second}");
    assert!(first.contains("1 / 2") && second.contains("2 / 2"));
}

#[test]
fn a_header_only_table_taller_than_a_page_ends() {
    let mut document = Document::new(
        "긴 머리글",
        "ko-KR",
        "2026-12-28T00:00:00Z",
        Font::Pretendard,
    );
    let sheet = document.sheet("표");
    sheet.table(Table {
        header: vec![Cell::new(multiline(52, "머리글"))],
        rows: Vec::new(),
    });
    let (bytes, _) = encode_ok(&document);
    let pdf = parse_pdf(&bytes);
    let page_list = pages(&pdf);
    assert_eq!(page_list.len(), 2);
    let all: String = page_list
        .iter()
        .map(|page| page_text(&pdf, page))
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        all.contains("머리글 0") && all.contains("머리글 51"),
        "{all}"
    );
}

#[test]
fn a_tall_header_and_a_tall_row_both_split_and_end() {
    let mut document = Document::new("긴 행", "ko-KR", "2026-12-28T00:00:00Z", Font::Pretendard);
    let sheet = document.sheet("표");
    sheet.table(Table {
        header: vec![Cell::new(multiline(60, "머리글"))],
        rows: vec![vec![Cell::new(multiline(180, "줄"))]],
    });
    let (bytes, _) = encode_ok(&document);
    let pdf = parse_pdf(&bytes);
    let page_list = pages(&pdf);
    assert!(page_list.len() >= 4, "both header and row were split");
    let all: String = page_list
        .iter()
        .map(|page| page_text(&pdf, page))
        .collect::<Vec<_>>()
        .join("\n");
    for expected in [
        "머리글 0",
        "머리글 51",
        "머리글 59",
        "줄 0",
        "줄 100",
        "줄 179",
    ] {
        assert!(all.contains(expected), "missing {expected:?}");
    }
}

#[test]
fn a_row_taller_than_a_page_is_split() {
    let mut document = Document::new("긴 행", "ko-KR", "2026-12-28T00:00:00Z", Font::Pretendard);
    let sheet = document.sheet("표");
    let mut text = String::new();
    for index in 0..180 {
        if index > 0 {
            text.push('\n');
        }
        text.push_str(&format!("줄 {index}"));
    }
    let table = Table {
        header: vec![Cell::new("항목")],
        rows: vec![vec![Cell::new(text)]],
    };
    sheet.table(table);
    let (bytes, _) = encode_ok(&document);
    let pdf = parse_pdf(&bytes);
    let page_list = pages(&pdf);
    assert!(page_list.len() >= 4, "tall row was not split");
    let mut combined = String::new();
    for page in &page_list {
        let text = page_text(&pdf, page);
        assert!(text.contains("항목"));
        combined.push_str(&text);
    }
    for index in [0usize, 50, 100, 179] {
        assert!(combined.contains(&format!("줄 {index}")));
    }
}

#[test]
fn page_break_header_footer_and_numbers() {
    let mut document = Document::new("쪽 나눔", "ko-KR", "2026-12-28T00:00:00Z", Font::Pretendard);
    document.header = Some(Text::plain("머리말"));
    document.footer = Some(Text::plain("꼬리말"));
    let sheet = document.sheet("본문");
    sheet.paragraph("첫 쪽");
    sheet.page_break();
    sheet.paragraph("둘째 쪽");
    let (bytes, _) = encode_ok(&document);
    let pdf = parse_pdf(&bytes);
    let page_list = pages(&pdf);
    assert_eq!(page_list.len(), 2);
    let first = page_text(&pdf, &page_list[0]);
    let second = page_text(&pdf, &page_list[1]);
    assert!(first.contains("첫 쪽"));
    assert!(!first.contains("둘째 쪽"));
    assert!(first.contains("꼬리말"));
    assert!(first.contains("1 / 2"));
    assert!(
        !first.contains("머리말"),
        "header must not appear on page 1"
    );
    assert!(second.contains("둘째 쪽"));
    assert!(second.contains("머리말"));
    assert!(second.contains("꼬리말"));
    assert!(second.contains("2 / 2"));
}

#[test]
fn missing_glyph_is_drawn_as_empty_box_and_counted() {
    let mut document = Document::new("빈 상자", "ko-KR", "2026-12-28T00:00:00Z", Font::Pretendard);
    let sheet = document.sheet("본문");
    sheet.paragraph("A\u{10FFFD}B\u{10FFFD}");
    let (bytes, notes) = encode_ok(&document);
    assert_eq!(notes.missing_glyphs, 2);
    let pdf = parse_pdf(&bytes);
    let page_list = pages(&pdf);
    assert_eq!(page_list.len(), 1);
    let content = std::str::from_utf8(&page_list[0].content).expect("content");
    assert_eq!(content.matches("re S").count(), 2, "two empty boxes");
    let text = page_text(&pdf, &page_list[0]);
    assert!(text.contains('A'));
    assert!(text.contains('B'));
    assert!(!text.contains('\u{10FFFD}'));
}

#[test]
fn bundled_font_missing_char_uses_a_system_fallback_when_available() {
    let windows = std::env::var_os("WINDIR").filter(|value| !value.is_empty());
    let dir = match windows {
        Some(windows) => std::path::PathBuf::from(windows).join("Fonts"),
        None => std::path::PathBuf::from(r"C:\Windows\Fonts"),
    };
    let candidates = [
        "malgun.ttf",
        "malgunbd.ttf",
        "YuGothR.ttc",
        "YuGothB.ttc",
        "meiryo.ttc",
        "seguisym.ttf",
    ];
    let any = candidates
        .iter()
        .any(|name| std::fs::symlink_metadata(dir.join(name)).is_ok());
    if !any {
        eprintln!(
            "skipping fallback font test: no candidate font in {}",
            dir.display()
        );
        return;
    }
    // Kana is drawn by a system Japanese font, and CJK ideographs (which
    // Pretendard lacks) need one too.
    let mut document = Document::new(
        "대체 글꼴",
        "ko-KR",
        "2026-12-28T00:00:00Z",
        Font::Pretendard,
    );
    let sheet = document.sheet("본문");
    sheet.paragraph("あいう漢字");
    let (bytes, notes) = encode_ok(&document);
    assert_eq!(
        notes.missing_glyphs, 0,
        "fallback font did not provide kana and kanji"
    );
    let pdf = parse_pdf(&bytes);
    let page_list = pages(&pdf);
    let text: String = page_list.iter().map(|page| page_text(&pdf, page)).collect();
    assert!(text.contains("あいう漢字"));
    let fonts = font_subset_objects(&pdf);
    assert!(
        fonts.len() >= 2,
        "no fallback font was embedded: {:?}",
        fonts.iter().map(|font| &font.0).collect::<Vec<_>>()
    );
}

#[test]
fn kana_uses_a_japanese_fallback_before_malgun() {
    let windows = std::env::var_os("WINDIR").filter(|value| !value.is_empty());
    let dir = match windows {
        Some(windows) => std::path::PathBuf::from(windows).join("Fonts"),
        None => std::path::PathBuf::from(r"C:\Windows\Fonts"),
    };
    let japanese = ["YuGothR.ttc", "YuGothB.ttc", "meiryo.ttc"];
    let any = japanese
        .iter()
        .any(|name| std::fs::symlink_metadata(dir.join(name)).is_ok());
    if !any {
        eprintln!(
            "skipping Japanese fallback test: no Japanese font in {}",
            dir.display()
        );
        return;
    }
    let mut document = Document::new("가나", "ja-JP", "2026-12-28T00:00:00Z", Font::Pretendard);
    let sheet = document.sheet("본문");
    sheet.paragraph("あいう漢字");
    let (bytes, notes) = encode_ok(&document);
    assert_eq!(notes.missing_glyphs, 0);
    let pdf = parse_pdf(&bytes);
    let fonts = font_subset_objects(&pdf);
    let bases: Vec<&str> = fonts.iter().map(|font| font.0.as_str()).collect();
    assert!(
        bases
            .iter()
            .any(|name| name.contains("YuGothic") || name.contains("Meiryo")),
        "Japanese text did not use a Japanese font: {bases:?}"
    );
    assert!(
        !bases.iter().any(|name| name.contains("MalgunGothic")),
        "Japanese text fell back to MalgunGothic: {bases:?}"
    );
}

#[test]
fn the_same_document_gives_the_same_bytes_and_checked_at_is_used() {
    let document = support::sample(Font::Freesentation);
    let (first, _) = encode_ok(&document);
    let (second, _) = encode_ok(&document);
    assert_eq!(first, second);
    let pdf = parse_pdf(&first);
    let info: Vec<&Vec<u8>> = pdf
        .objects
        .values()
        .filter(|body| find(body, b"/Producer (GoodGood)", 0).is_some())
        .collect();
    assert_eq!(info.len(), 1);
    let info_text = String::from_utf8_lossy(info[0]);
    assert!(info_text.contains("/CreationDate (D:20261228093007Z)"));
}

#[test]
fn sample_document_contains_every_block() {
    let document = support::sample(Font::System);
    let (bytes, notes) = encode_ok(&document);
    assert_eq!(notes.missing_glyphs, 0);
    let pdf = parse_pdf(&bytes);
    let page_list = pages(&pdf);
    assert!(page_list.len() >= 2, "page break did not add a page");
    let total = page_list.len();
    let mut texts = Vec::new();
    for (index, page) in page_list.iter().enumerate() {
        let text = page_text(&pdf, page);
        assert!(text.contains(&format!("{} / {}", index + 1, total)));
        texts.push(text);
    }
    let first = &texts[0];
    for expected in [
        "점검 개요",
        "기준",
        "KISA 주요 정보통신 기반 시설 기술적 취약점 분석·평가 방법",
        "자산 ID",
        "A&B \"1\"",
        "이 리포트에는 민감한 정보가 들어 있다.",
        "문단 첫 줄",
        "둘째 줄",
        "첫째 항목",
        "둘째 항목",
        "ID",
        "수",
        "결과",
        "W-01",
        "12",
        "양호",
        "W-02",
        "3",
        "취약",
    ] {
        assert!(
            first.contains(expected),
            "page 1 missing {expected:?}: {first}"
        );
    }
    let later: String = texts[1..].join("\n");
    for expected in [
        "점검 결과",
        "W-01 계정 정책",
        "상태",
        "양호",
        "판정 기준",
        "암호 길이 8자 이상",
        "W-02 암호 정책",
        "조치 방법",
        "설정에서 복잡성을 켠다",
    ] {
        assert!(
            later.contains(expected),
            "later page missing {expected:?}: {later}"
        );
    }
    let content: String = page_list
        .iter()
        .map(|page| String::from_utf8_lossy(&page.content).into_owned())
        .collect();
    assert!(
        content.contains("1 0.9725 0.898 rg"),
        "notice background missing"
    );
    assert!(
        content.contains("0.9451 0.9529 0.9647 rg"),
        "table header background missing"
    );
}

#[test]
fn a_trailing_empty_sheet_does_not_add_a_blank_page() {
    let mut document = Document::new("빈 꼬리", "ko-KR", "2026-12-28T00:00:00Z", Font::Pretendard);
    let sheet = document.sheet("본문");
    sheet.paragraph("내용");
    let empty = document.sheet("빈 목록");
    empty.records("항목", Vec::new());
    let (bytes, _) = encode_ok(&document);
    let pdf = parse_pdf(&bytes);
    let page_list = pages(&pdf);
    assert_eq!(page_list.len(), 1, "empty sheet left a blank trailing page");
    let text = page_text(&pdf, &page_list[0]);
    assert!(text.contains("내용"));
    assert!(text.contains("1 / 1"));
}

#[test]
fn fields_keep_the_label_and_value() {
    let mut document = Document::new("필드", "ko-KR", "2026-12-28T00:00:00Z", Font::Pretendard);
    let sheet = document.sheet("요약");
    sheet.fields(vec![
        Field::new("레이블", "값"),
        Field::new("두 번째", "여러 줄\n값"),
    ]);
    let (bytes, _) = encode_ok(&document);
    let pdf = parse_pdf(&bytes);
    let text = page_text(&pdf, &pages(&pdf)[0]);
    for expected in ["레이블", "값", "두 번째", "여러 줄"] {
        assert!(text.contains(expected), "missing {expected:?} in {text}");
    }
}

#[test]
fn item_cards_draw_status_accent_two_column_grid_and_borders() {
    let mut document = Document::new("카드", "ko-KR", "2026-12-28T00:00:00Z", Font::Pretendard);
    let sheet = document.sheet("점검 결과");
    sheet.records(
        "점검 항목",
        vec![
            Record::new("Item")
                .accent(Accent::Vulnerable)
                .field("status", "vulnerable")
                .field("long label", "value here"),
        ],
    );
    let (bytes, _) = encode_ok(&document);
    let pdf = parse_pdf(&bytes);
    let page_list = pages(&pdf);
    let page = &page_list[0];
    let content = String::from_utf8_lossy(&page.content);
    assert!(
        content.lines().any(|line| {
            line.starts_with("0.7882 0.8078 0.8392 RG 0.75 w") && line.ends_with(" S")
        }),
        "card border missing: {content}"
    );
    assert!(
        content
            .lines()
            .any(|line| line.starts_with("0.7059 0.1373 0.0941 rg ") && line.ends_with(" f")),
        "vulnerable accent stripe missing: {content}"
    );

    let runs = page_text_runs(&pdf, page);
    assert!(
        runs.iter()
            .any(|run| run.text == "Item" && (run.size - 11.25).abs() < 0.01),
        "record title is not 11.25pt: {runs:?}"
    );
    let labels: Vec<&TextRun> = runs
        .iter()
        .filter(|run| run.text == "status" || run.text == "long label")
        .collect();
    assert_eq!(labels.len(), 2, "labels missing: {runs:?}");
    assert!((labels[0].x - labels[1].x).abs() < 0.01);
    assert!((labels[0].y - labels[1].y).abs() > 1.0);
    let max_label_width = labels.iter().map(|run| run.width).fold(0.0f32, f32::max);
    let values: Vec<&TextRun> = runs
        .iter()
        .filter(|run| run.text == "vulnerable" || run.text == "value here")
        .collect();
    assert_eq!(values.len(), 2, "values missing: {runs:?}");
    assert!((values[0].x - values[1].x).abs() < 0.01);
    let expected = labels[0].x + max_label_width + 12.0 * 0.75;
    assert!(
        (values[0].x - expected).abs() < 0.2,
        "value x {} is not after label x {} plus max label width {} and gap",
        values[0].x,
        labels[0].x,
        max_label_width
    );
    for run in &runs {
        if matches!(
            run.text.as_str(),
            "Item" | "status" | "long label" | "vulnerable" | "value here"
        ) {
            assert!(
                color_is(run.color, [0x1b, 0x1f, 0x24]),
                "body text {:?} is not #1b1f24",
                run.text
            );
        }
    }
}

#[test]
fn headings_table_notice_and_blank_lines_follow_the_stylesheet() {
    let mut document = Document::new("양식", "ko-KR", "2026-12-28T00:00:00Z", Font::Pretendard);
    let sheet = document.sheet("요약");
    sheet.heading(2, "Section");
    sheet.table(Table {
        header: vec![Cell::new("ID"), Cell::new("Value")],
        rows: vec![vec![
            Cell::new("LONG-IDENTIFIER-0123456789"),
            Cell::new("text"),
        ]],
    });
    sheet.notice("Notice text");
    sheet.records(
        "Items",
        vec![
            Record::new("Item")
                .accent(Accent::Manual)
                .field("status", "manual")
                .blank("exception"),
        ],
    );
    let (bytes, _) = encode_ok(&document);
    let pdf = parse_pdf(&bytes);
    let page_list = pages(&pdf);
    let rects: Vec<FillRect> = page_list.iter().flat_map(fill_rects).collect();
    assert!(
        rects.iter().any(|rect| {
            color_is(rect.color, [0x1b, 0x1f, 0x24])
                && (rect.h - 1.5).abs() < 0.02
                && rect.w > 500.0
        }),
        "h2 underline missing: {rects:?}"
    );
    assert!(
        rects
            .iter()
            .any(|rect| color_is(rect.color, [0xf1, 0xf3, 0xf6]) && rect.h > 10.0),
        "table header background missing: {rects:?}"
    );
    assert!(
        rects
            .iter()
            .any(|rect| color_is(rect.color, [0xff, 0xf8, 0xe5]) && rect.h > 10.0),
        "notice background missing: {rects:?}"
    );
    assert!(
        rects.iter().any(|rect| {
            color_is(rect.color, [0x9a, 0x67, 0x00]) && (rect.w - 3.0).abs() < 0.02
        }),
        "notice bar missing: {rects:?}"
    );
    assert!(
        rects.iter().any(|rect| {
            color_is(rect.color, [0x8c, 0x95, 0x9f])
                && (rect.h - 0.75).abs() < 0.02
                && rect.w > 50.0
        }),
        "blank ruled line missing: {rects:?}"
    );
    let content: String = page_list
        .iter()
        .map(|page| String::from_utf8_lossy(&page.content).into_owned())
        .collect();
    assert!(
        content.contains("0.7882 0.8078 0.8392 RG 0.75 w") && content.contains(" re S"),
        "table border missing"
    );
    let text = page_text(&pdf, &page_list[0]);
    assert!(
        text.contains("LONG-IDENTIFIER-0123456789"),
        "first table column wrapped: {text}"
    );
}

#[test]
fn item_cards_are_not_split_at_page_boundaries() {
    let mut document = Document::new("카드", "ko-KR", "2026-12-28T00:00:00Z", Font::Pretendard);
    let sheet = document.sheet("점검 결과");
    let records = (0..40)
        .map(|index| {
            Record::new(format!("T{index:02}"))
                .accent(Accent::Good)
                .field("key", format!("value {index}"))
        })
        .collect();
    sheet.records("항목", records);
    let (bytes, _) = encode_ok(&document);
    let pdf = parse_pdf(&bytes);
    let page_list = pages(&pdf);
    assert!(page_list.len() > 1, "cards did not span pages");
    for (index, page) in page_list.iter().enumerate() {
        let text = page_text(&pdf, page);
        let titles = text
            .lines()
            .filter(|line| {
                line.len() == 3
                    && line.starts_with('T')
                    && line[1..].chars().all(|ch| ch.is_ascii_digit())
            })
            .count();
        let content = String::from_utf8_lossy(&page.content);
        let frames = content
            .lines()
            .filter(|line| {
                line.starts_with("0.7882 0.8078 0.8392 RG 0.75 w") && line.ends_with(" S")
            })
            .count();
        assert_eq!(
            frames,
            titles,
            "page {} split a card: {frames} frames, {titles} titles",
            index + 1
        );
    }
}

#[test]
fn record_pictures_become_pdf_image_objects_and_draw_operators() {
    let mut document = Document::new("그림", "ko-KR", "2026-12-28T00:00:00Z", Font::Pretendard);
    let sheet = document.sheet("항목");
    sheet.records(
        "항목",
        vec![
            Record::new("W-01")
                .field("상태", "양호")
                .picture(support::picture(4, 2), Some(Text::plain("증적"))),
            Record::new("W-02")
                .field("상태", "취약")
                .picture(support::picture(2, 4), None),
            Record::new("W-03")
                .field("상태", "양호")
                .picture(Vec::new(), None),
        ],
    );
    let (bytes, _) = encode_ok(&document);
    let pdf = parse_pdf(&bytes);
    let images: Vec<&Vec<u8>> = pdf
        .objects
        .values()
        .filter(|body| find(body, b"/Subtype /Image", 0).is_some())
        .collect();
    assert_eq!(images.len(), 2, "empty pictures are left out");
    for body in &images {
        assert!(find(body, b"/ColorSpace /DeviceRGB", 0).is_some());
        assert!(find(body, b"/BitsPerComponent 8", 0).is_some());
        assert!(!stream_bytes(body).is_empty());
    }
    let page_list = pages(&pdf);
    let content: String = page_list
        .iter()
        .map(|page| String::from_utf8_lossy(&page.content).into_owned())
        .collect();
    assert_eq!(content.matches(" cm /Im").count(), 2, "{content}");
    assert!(content.contains(" Do Q"), "{content}");
    // The image resource is defined on the page that draws it.
    let resources: Vec<String> = pdf
        .objects
        .values()
        .filter(|body| find(body, b"/Type /Page ", 0).is_some())
        .map(|body| String::from_utf8_lossy(body).into_owned())
        .collect();
    let xobjects: Vec<&String> = resources
        .iter()
        .filter(|body| body.contains("/XObject << "))
        .collect();
    assert!(!xobjects.is_empty(), "image resources missing");
    for body in xobjects {
        assert!(body.contains("/Im1 "), "{body}");
    }
    let (again, _) = encode_ok(&document);
    assert_eq!(bytes, again, "two encodings differ");
}

#[test]
fn a_record_taller_than_a_page_is_split() {
    let mut document = Document::new("긴 카드", "ko-KR", "2026-12-28T00:00:00Z", Font::Pretendard);
    let sheet = document.sheet("점검 결과");
    let lines = (0..200)
        .map(|index| format!("line {index}"))
        .collect::<Vec<_>>()
        .join("\n");
    sheet.records(
        "항목",
        vec![
            Record::new("Tall")
                .accent(Accent::Manual)
                .field("long", lines),
        ],
    );
    let (bytes, _) = encode_ok(&document);
    let pdf = parse_pdf(&bytes);
    let page_list = pages(&pdf);
    assert!(page_list.len() >= 2, "tall card did not span pages");
    let all: String = page_list
        .iter()
        .map(|page| page_text(&pdf, page))
        .collect::<Vec<_>>()
        .join("\n");
    for index in [0usize, 50, 100, 199] {
        assert!(
            all.contains(&format!("line {index}")),
            "missing line {index}"
        );
    }
    let frames: usize = page_list
        .iter()
        .map(|page| {
            String::from_utf8_lossy(&page.content)
                .lines()
                .filter(|line| {
                    line.starts_with("0.7882 0.8078 0.8392 RG 0.75 w") && line.ends_with(" S")
                })
                .count()
        })
        .sum();
    assert!(frames >= page_list.len(), "split card chunks lack borders");
}
