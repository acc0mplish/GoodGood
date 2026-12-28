//! Documents shared by the encoder tests.
#![allow(dead_code)]

use goodgood_document::{Align, Cell, Document, Field, Font, Record, Table, Text};

/// A small report with every kind of block and text that needs escaping.
pub fn sample(font: Font) -> Document {
    let mut document = Document::new(
        "보안 점검 리포트 <2026>",
        "ko-KR",
        "2026-12-28T09:30:07Z",
        font,
    );
    let sheet = document.sheet("요약");
    sheet.heading(2, "점검 개요");
    sheet.fields(vec![
        Field::new(
            "기준",
            "KISA 주요 정보통신 기반 시설 기술적 취약점 분석·평가 방법",
        ),
        Field::new("자산 ID", "A&B \"1\""),
    ]);
    sheet.notice("이 리포트에는 민감한 정보가 들어 있다.");
    sheet.paragraph("문단 첫 줄\n둘째 줄");
    sheet.list(vec![Text::from("첫째 항목"), Text::from("둘째 항목")]);
    let mut table = Table {
        header: vec![
            Cell::new("ID"),
            Cell::aligned("수", Align::Center),
            Cell::new("결과"),
        ],
        rows: Vec::new(),
    };
    table.rows.push(vec![
        Cell::new("W-01"),
        Cell::aligned("12", Align::End),
        Cell::new("양호"),
    ]);
    table.rows.push(vec![
        Cell::new("W-02"),
        Cell::aligned("3", Align::End),
        Cell::new("취약"),
    ]);
    sheet.table(table);
    sheet.page_break();
    sheet.heading(3, "점검 결과");
    sheet.records(
        "점검 항목",
        vec![
            Record::new("W-01 계정 정책")
                .field("상태", "양호")
                .field("판정 기준", "암호 길이 8자 이상"),
            Record::new("W-02 암호 정책")
                .field("상태", "취약")
                .field("판정 기준", "복잡성 설정")
                .field("조치 방법", "설정에서 복잡성을 켠다"),
        ],
    );
    document
}

/// A small RGB PNG for picture tests.
pub fn picture(width: u32, height: u32) -> Vec<u8> {
    let mut out = Vec::new();
    let mut encoder = png::Encoder::new(&mut out, width, height);
    encoder.set_color(png::ColorType::Rgb);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header().expect("png header");
    let pixels: Vec<u8> = (0..width * height)
        .flat_map(|index| [(index % 251) as u8, 128, 64])
        .collect();
    writer.write_image_data(&pixels).expect("png data");
    writer.finish().expect("png finish");
    out
}

/// A sheet that starts with its table, so the table can freeze and filter.
pub fn table_first(font: Font) -> Document {
    let mut document = Document::new("표", "en-US", "2026-12-28T00:00:00Z", font);
    let sheet = document.sheet("점검 결과");
    let mut table = Table {
        header: vec![Cell::new("ID"), Cell::new("Title")],
        rows: Vec::new(),
    };
    table.rows.push(vec![Cell::new("W-01"), Cell::new("First")]);
    table
        .rows
        .push(vec![Cell::new("W-02"), Cell::new("Second")]);
    sheet.table(table);
    document
}
