//! The printer page list has the same pages as PDF and keeps the characters
//! and positions the layout measured.

use goodgood_document::font::Family;
use goodgood_document::print::{FontFace, Op, Pages, pages};
use goodgood_document::{Document, Font, Format, Text, encode, encode_with_notes};

mod support;

fn pdf_page_count(bytes: &[u8]) -> usize {
    let marker = b"/Type /Pages";
    let start = bytes
        .windows(marker.len())
        .position(|window| window == marker)
        .expect("page tree");
    let rest = &bytes[start..];
    let count = b"/Count ";
    let at = rest
        .windows(count.len())
        .position(|window| window == count)
        .expect("page count")
        + count.len();
    let digits: Vec<u8> = rest[at..]
        .iter()
        .copied()
        .take_while(u8::is_ascii_digit)
        .collect();
    std::str::from_utf8(&digits)
        .expect("digits")
        .parse()
        .expect("page count digits")
}

fn text_lines(pages: &Pages) -> Vec<String> {
    let mut out = Vec::new();
    for page in &pages.pages {
        for op in &page.ops {
            if let Op::Text(text) = op {
                out.push(text.glyphs.iter().map(|glyph| glyph.ch).collect());
            }
        }
    }
    out
}

fn joined_text(pages: &Pages) -> String {
    text_lines(pages).concat()
}

#[test]
fn the_printer_pages_match_the_pdf_pages_and_keep_the_text() {
    let document = support::sample(Font::Pretendard);
    let pdf = encode(Format::Pdf, &document).expect("encode pdf");
    let printer = pages(&document).expect("layout for print");
    assert_eq!(printer.page_count(), pdf_page_count(&pdf));
    assert!(printer.page_count() > 1, "the sample breaks a page");
    let text = joined_text(&printer);
    for expected in [
        "점검 개요",
        "KISA 주요 정보통신 기반 시설",
        "이 리포트에는 민감한 정보가 들어 있다",
        "문단 첫 줄",
        "둘째 줄",
        "W-01",
        "양호",
        "W-01 계정 정책",
        "W-02 암호 정책",
        "암호 길이 8자 이상",
        "암호 길이 8자 이상",
        "1 / 2",
        "2 / 2",
    ] {
        assert!(text.contains(expected), "missing {expected:?}: {text}");
    }
    // Rectangles carry the notice background, bar and table borders.
    assert!(printer.pages.iter().flat_map(|page| &page.ops).any(|op| {
        matches!(
            op,
            Op::Rect { fill: Some(_), .. }
                | Op::Rect {
                    stroke: Some(_),
                    ..
                }
        )
    }));
}

#[test]
fn glyph_positions_follow_the_measured_advances_and_the_fonts_are_named() {
    let mut document = Document::new("제목", "ko-KR", "2026-12-28T00:00:00Z", Font::Freesentation);
    let sheet = document.sheet("본문");
    sheet.paragraph("보통 글씨");
    sheet.paragraph(Text::from(vec![
        goodgood_document::Span::new("보통 "),
        goodgood_document::Span::bold("굵게"),
    ]));
    let printer = pages(&document).expect("layout for print");
    let mut regular = 0;
    let mut bold = 0;
    for page in &printer.pages {
        for op in &page.ops {
            let Op::Text(text) = op else { continue };
            assert!(matches!(
                text.font,
                FontFace::Bundled {
                    family: Family::Freesentation,
                    ..
                }
            ));
            match text.font {
                FontFace::Bundled { bold: true, .. } => bold += 1,
                _ => regular += 1,
            }
            let mut x = text.x;
            for glyph in &text.glyphs {
                assert!((glyph.x - x).abs() < 0.001, "glyph at {x}");
                assert!(glyph.advance >= 0.0);
                x += glyph.advance;
            }
        }
    }
    assert!(regular > 0 && bold > 0, "both weights are drawn");
    let text = joined_text(&printer);
    assert!(text.contains("보통 글씨"));
    assert!(text.contains("굵게"));
}

#[test]
fn many_rows_wrap_onto_the_same_pages_as_pdf() {
    let mut document = Document::new("표", "ko-KR", "2026-12-28T00:00:00Z", Font::Pretendard);
    let sheet = document.sheet("점검 결과");
    let mut table = goodgood_document::Table {
        header: vec![
            goodgood_document::Cell::new("번호"),
            goodgood_document::Cell::new("항목"),
        ],
        rows: Vec::new(),
    };
    for row in 0..160 {
        table.rows.push(vec![
            goodgood_document::Cell::new(format!("W-{row:02}")),
            goodgood_document::Cell::new(format!(
                "긴 진단 내용과 조치 설명이 여러 줄로 줄바꿈되는 항목 {row}"
            )),
        ]);
    }
    sheet.table(table);
    let (pdf, notes) = encode_with_notes(Format::Pdf, &document).expect("encode pdf");
    let printer = pages(&document).expect("layout for print");
    assert_eq!(printer.page_count(), pdf_page_count(&pdf));
    assert_eq!(printer.missing_glyphs, notes.missing_glyphs);
    assert!(printer.page_count() > 3);
    // Table headers repeat on every page.
    assert!(
        printer
            .pages
            .iter()
            .all(|page| text_lines_of(page).join("").contains("번호"))
    );
}

fn text_lines_of(page: &goodgood_document::print::Page) -> Vec<String> {
    page.ops
        .iter()
        .filter_map(|op| match op {
            Op::Text(text) => Some(text.glyphs.iter().map(|glyph| glyph.ch).collect()),
            _ => None,
        })
        .collect()
}

#[test]
fn printer_pages_carry_record_pictures_as_rgb() {
    let png = support::picture(4, 2);
    let mut document = Document::new("그림", "ko-KR", "2026-12-28T00:00:00Z", Font::Pretendard);
    let sheet = document.sheet("항목");
    sheet.records(
        "항목",
        vec![
            goodgood_document::Record::new("W-01")
                .field("상태", "양호")
                .picture(png, Some(Text::plain("증적"))),
        ],
    );
    let pdf = encode(Format::Pdf, &document).expect("encode pdf");
    let printer = pages(&document).expect("layout for print");
    assert_eq!(printer.page_count(), pdf_page_count(&pdf));
    let images: Vec<_> = printer
        .pages
        .iter()
        .flat_map(|page| &page.ops)
        .filter_map(|op| match op {
            Op::Image {
                width, height, rgb, ..
            } => Some((*width, *height, rgb.as_slice())),
            _ => None,
        })
        .collect();
    assert_eq!(images.len(), 1);
    assert_eq!(images[0].0, 4);
    assert_eq!(images[0].1, 2);
    assert_eq!(images[0].2.len(), 4 * 2 * 3);
    assert_eq!(&images[0].2[..3], &[0, 128, 64]);
}

#[test]
fn a_character_no_font_has_is_an_empty_box() {
    let mut document = Document::new("빈 상자", "ko-KR", "2026-12-28T00:00:00Z", Font::Pretendard);
    let sheet = document.sheet("본문");
    sheet.paragraph("A\u{10FFFD}B\u{10FFFD}");
    let printer = pages(&document).expect("layout for print");
    assert_eq!(printer.missing_glyphs, 2);
    let boxes = printer
        .pages
        .iter()
        .flat_map(|page| &page.ops)
        .filter(|op| matches!(op, Op::Missing { .. }))
        .count();
    assert_eq!(boxes, 2);
    let text = joined_text(&printer);
    assert!(text.contains('A') && text.contains('B'));
}

fn color_is(actual: [f32; 3], expected: [u8; 3]) -> bool {
    actual
        .iter()
        .zip(expected)
        .all(|(actual, expected)| (actual - f32::from(expected) / 255.0).abs() < 0.001)
}

#[test]
fn printer_pages_carry_card_borders_colors_and_two_column_positions() {
    use goodgood_document::{Accent, Record};
    let mut document = Document::new("카드", "ko-KR", "2026-09-28T00:00:00Z", Font::Pretendard);
    let sheet = document.sheet("점검 결과");
    sheet.records(
        "항목",
        vec![
            Record::new("Item")
                .accent(Accent::Vulnerable)
                .field("status", "vulnerable")
                .field("long label", "value here"),
        ],
    );
    let printer = pages(&document).expect("layout for print");
    let ops: Vec<&Op> = printer.pages.iter().flat_map(|page| &page.ops).collect();
    assert!(ops.iter().any(|op| matches!(
        op,
        Op::Rect {
            stroke: Some(color),
            radius,
            ..
        } if *radius > 0.0 && color_is(*color, [0xc9, 0xce, 0xd6])
    )));
    assert!(ops.iter().any(|op| matches!(
        op,
        Op::Rect {
            fill: Some(color),
            ..
        } if color_is(*color, [0xb4, 0x23, 0x18])
    )));
    let text_at = |wanted: &str| -> (f32, f32) {
        ops.iter()
            .find_map(|op| match op {
                Op::Text(text) => {
                    let value: String = text.glyphs.iter().map(|glyph| glyph.ch).collect();
                    (value == wanted)
                        .then_some((text.x, text.glyphs.iter().map(|g| g.advance).sum()))
                }
                _ => None,
            })
            .unwrap_or_else(|| panic!("missing text {wanted}"))
    };
    let (status_x, status_width) = text_at("status");
    let (long_x, long_width) = text_at("long label");
    assert!((status_x - long_x).abs() < 0.01);
    let (value_x, _) = text_at("vulnerable");
    let (other_value_x, _) = text_at("value here");
    assert!((value_x - other_value_x).abs() < 0.01);
    let max_label = status_width.max(long_width);
    let expected = status_x + max_label + 12.0 * 0.75;
    assert!(
        (value_x - expected).abs() < 0.05,
        "value x {value_x} is not after label x {status_x} plus width {max_label}"
    );
}
