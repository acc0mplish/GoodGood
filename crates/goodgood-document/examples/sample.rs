//! Writes one sample report as XLSX, HWPX and PDF, to check them in Excel,
//! Hangul and a PDF viewer.
//!
//! Usage: cargo run -p goodgood-document --example sample -- <directory>

use std::path::PathBuf;

use goodgood_document::{Align, Cell, Document, Field, Font, Format, Record, Table, Text, encode};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let directory = PathBuf::from(std::env::args().nth(1).ok_or("a directory is needed")?);
    std::fs::create_dir_all(&directory)?;
    let document = sample();
    for format in [Format::Xlsx, Format::Hwpx, Format::Pdf] {
        let bytes = encode(format, &document)?;
        let path = directory.join(format!("sample.{}", format.extension()));
        std::fs::write(&path, &bytes)?;
        println!("{} {} 바이트", path.display(), bytes.len());
    }
    Ok(())
}

fn sample() -> Document {
    let mut document = Document::new(
        "보안 점검 리포트 (시료)",
        "ko-KR",
        "2026-12-28T09:30:07Z",
        Font::System,
    );
    let sheet = document.sheet("요약");
    sheet.heading(2, "점검 개요");
    sheet.fields(vec![
        Field::new(
            "기준",
            "KISA 주요 정보통신 기반 시설 기술적 취약점 분석·평가 방법",
        ),
        Field::new("점검 시각", "2026-12-28 09:30 (UTC)"),
    ]);
    sheet.notice("이 리포트에는 원문이 포함되어 있지 않다. 민감한 값은 가려져 있다.");
    sheet.paragraph("이 문단은 한 줄을 바꾸어 두 줄로 그린다.\n두 번째 줄이다.");
    sheet.list(vec![Text::from("첫째 항목"), Text::from("둘째 항목")]);
    sheet.table(Table {
        header: vec![
            Cell::new("ID"),
            Cell::aligned("건수", Align::Center),
            Cell::new("판정"),
        ],
        rows: vec![
            vec![
                Cell::new("W-01"),
                Cell::aligned("12", Align::End),
                Cell::new("양호"),
            ],
            vec![
                Cell::new("W-02"),
                Cell::aligned("3", Align::End),
                Cell::new("취약"),
            ],
        ],
    });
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
