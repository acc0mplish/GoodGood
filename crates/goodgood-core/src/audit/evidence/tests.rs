use std::env;
use std::fs;
use std::io::{self, Cursor};
use std::path::PathBuf;

use serde_json::Value;

use super::{
    Attachment, BEFORE, Earlier, HistoryEntry, Mark, MarkStyle, Options, Refusal, ReportFile,
    Request, Table, Writing, base64, change, check, check_folder, clean_png, compared, flatten,
    history_line, image, page, pictures, prepare, save, save_reports, sha256, sheet, tables,
};
use crate::audit::{
    Domain, Fact, FactValue, Finding, OsInfo, Profile, Report, SCHEMA, STANDARD, Status, Summary,
    report,
};
use crate::event_log::{Failure, reader::Outcome, related};

const SECRET: &str = "secret-user";

fn key(key: &str) -> String {
    key.to_owned()
}

fn report(checked_at: i64, status: Status, length: i64) -> Report {
    let findings = vec![
        Finding::new("W-04", status)
            .fact(Fact::new("lockoutThreshold", FactValue::Number(length)))
            .fact(Fact::sensitive(
                "accounts",
                FactValue::List(vec![SECRET.into(), "<b>".into()]),
            )),
        Finding::new("W-10", Status::Manual).because("noPolicy"),
    ];
    Report {
        schema: SCHEMA,
        standard: STANDARD,
        profile: Profile::Server,
        os: OsInfo {
            name: "Windows Server".into(),
            build: 20348,
            revision: 1,
            server_core: false,
        },
        domain: Domain::Standalone,
        elevated: true,
        checked_at,
        duration_ms: 1,
        summary: Summary::of(&findings),
        findings,
    }
}

fn request<'a>(
    report: &'a Report,
    before: Option<&'a Earlier>,
    attachments: &'a [Attachment],
    options: &'a Options,
) -> Request<'a> {
    Request {
        report,
        before,
        before_checked_at: None,
        attachments,
        history: &[],
        options,
        mark: None,
        tables: &[],
    }
}

/// A folder of this test alone, removed at its end.
struct Folder(PathBuf);

impl Folder {
    fn new(name: &str) -> Self {
        let path = env::temp_dir().join(format!("goodgood-evidence-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).unwrap();
        Self(path)
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn screenshot(note: &str) -> Vec<u8> {
    let mut out = Vec::new();
    let mut encoder = png::Encoder::new(&mut out, 2, 1);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    encoder
        .add_text_chunk("Author".into(), note.to_owned())
        .unwrap();
    let mut writer = encoder.write_header().unwrap();
    writer
        .write_image_data(&[1, 2, 3, 255, 4, 5, 6, 255])
        .unwrap();
    writer.finish().unwrap();
    out
}

fn contains(bytes: &[u8], text: &str) -> bool {
    bytes
        .windows(text.len())
        .any(|window| window == text.as_bytes())
}

#[test]
fn the_folder_holds_every_file_with_its_hash() {
    let folder = Folder::new("whole");
    let source = folder.0.join("shot.png");
    fs::write(&source, screenshot(SECRET)).unwrap();
    let attachments = [
        Attachment::read("W-04", &source).unwrap(),
        Attachment::read("W-04", &source).unwrap(),
    ];
    let earlier = Earlier::of(&report(1, Status::Vulnerable, 0));
    let now = report(2, Status::Good, 5);
    let options = Options::default();
    let target = folder.0.join("evidence");
    let saved = save(
        &target,
        &request(&now, Some(&earlier), &attachments, &options),
        &key,
    )
    .unwrap();

    let sums = fs::read_to_string(target.join("SHA256SUMS.txt")).unwrap();
    assert_eq!(saved.sha256, sha256(sums.as_bytes()).unwrap());
    let mut names = Vec::new();
    for line in sums.lines() {
        let (hash, name) = line.split_once(" *").unwrap();
        let bytes = fs::read(target.join(name)).unwrap();
        assert_eq!(sha256(&bytes).unwrap(), hash, "{name}");
        assert!(!contains(&bytes, SECRET), "{name}");
        names.push(name);
    }
    assert_eq!(
        names,
        [
            "images/W-04.png",
            "images/W-10.png",
            "attachments/W-04-01.png",
            "attachments/W-04-02.png",
            "report.html",
            "report.csv",
            "report.json",
            "evidence.csv",
            "evidence.html",
        ]
    );
    assert_eq!(saved.files, names.len() + 1);
    let page = fs::read_to_string(target.join("evidence.html")).unwrap();
    assert!(page.contains("audit.evidence.change.fixed"));
    assert_eq!(page.matches("data:image/png;base64,").count(), 2);
    let report_html = fs::read_to_string(target.join("report.html")).unwrap();
    assert_eq!(report_html.matches("data:image/png;base64,").count(), 4);

    // The saved report serves as the earlier check of the next evidence.
    let later = report(3, Status::Good, 5);
    let read = Earlier::read(&target.join("report.json"), &later, None).unwrap();
    assert_eq!(read.checked_at, 2);
    assert_eq!(read.finding("W-04").unwrap().status, Status::Good);

    // A folder in use is left alone.
    let again = save(&target, &request(&now, None, &[], &options), &key).unwrap_err();
    assert_eq!(again.kind(), io::ErrorKind::AlreadyExists);
    assert!(target.join("evidence.html").exists());
}

#[test]
fn caller_reports_take_the_pictures_the_folder_holds() {
    let folder = Folder::new("reports");
    let source = folder.0.join("shot.png");
    fs::write(&source, screenshot(SECRET)).unwrap();
    let attachments = [Attachment::read("W-04", &source).unwrap()];
    let now = report(2, Status::Good, 5);
    let options = Options::default();
    let target = folder.0.join("evidence");
    let mut seen = Vec::new();
    let saved = save_reports(
        &target,
        &request(&now, None, &attachments, &options),
        &key,
        |pictures| {
            seen = pictures.to_vec();
            Ok(vec![
                ReportFile {
                    name: "report.html".into(),
                    contents: b"html".to_vec(),
                },
                ReportFile {
                    name: "report.pdf".into(),
                    contents: b"pdf".to_vec(),
                },
            ])
        },
    )
    .unwrap();
    assert_eq!(
        seen.iter()
            .map(|(item, _)| item.as_str())
            .collect::<Vec<_>>(),
        ["W-04", "W-04", "W-10"]
    );
    assert_eq!(seen[0].1, fs::read(target.join("images/W-04.png")).unwrap());
    assert_eq!(
        seen[1].1,
        fs::read(target.join("attachments/W-04-01.png")).unwrap()
    );
    assert_eq!(seen[2].1, fs::read(target.join("images/W-10.png")).unwrap());
    assert_eq!(fs::read(target.join("report.pdf")).unwrap(), b"pdf");
    let sums = fs::read_to_string(target.join("SHA256SUMS.txt")).unwrap();
    assert!(sums.contains(" *report.pdf"));
    assert_eq!(saved.files, sums.lines().count() + 1);
}

#[test]
fn a_failure_leaves_nothing_behind() {
    let folder = Folder::new("undo");
    let target = folder.0.join("evidence");
    let mut writing = Writing::default();
    writing.folder(&target).unwrap();
    writing.folder(&target.join("images")).unwrap();
    writing.file(&target, "images/W-04.png", b"x").unwrap();
    assert!(writing.file(&target, "missing/W-04.png", b"x").is_err());
    writing.undo(0);
    assert!(!target.exists());
    // Nothing is made below a folder that is not there.
    let error = check_folder(&target.join("deeper")).unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::NotFound);
}

#[test]
fn a_pinned_folder_refuses_replacement_and_reparse_points() {
    let folder = Folder::new("pinned");
    let target = folder.0.join("evidence");
    let mut writing = Writing::default();
    writing.folder(&target).unwrap();
    // While the evidence folder is pinned, nothing can rename it away.
    let moved = folder.0.join("moved");
    assert!(fs::rename(&target, &moved).is_err());
    writing.file(&target, "a.txt", b"x").unwrap();
    writing.undo(0);
    assert!(!target.exists());

    let real = folder.0.join("real");
    fs::create_dir(&real).unwrap();
    let link = folder.0.join("link");
    if std::os::windows::fs::symlink_dir(&real, &link).is_ok() {
        assert!(super::open_plain_folder(&link).is_err());
        let mut writing = Writing::default();
        assert!(writing.folder(&link).is_err());
    }
}

#[test]
fn the_check_before_a_change_outlasts_a_failure() {
    let folder = Folder::new("prepared");
    let target = folder.0.join("evidence");
    let old = report(1, Status::Vulnerable, 0);
    let now = report(2, Status::Good, 5);
    let options = Options::default();
    let earlier = Earlier::of(&old);

    // Something in the way of the pictures.
    let prepared = prepare(&target, &old, &key, &options).unwrap();
    fs::write(target.join("images"), "").unwrap();
    let failed = prepared.save(&request(&now, Some(&earlier), &[], &options), &key);
    assert!(failed.is_err());
    let kept = Earlier::read(&target.join(BEFORE), &now, None).unwrap();
    assert_eq!(kept.finding("W-04").unwrap().status, Status::Vulnerable);

    fs::remove_dir_all(&target).unwrap();
    let prepared = prepare(&target, &old, &key, &options).unwrap();
    prepared
        .save(&request(&now, Some(&earlier), &[], &options), &key)
        .unwrap();
    let sums = fs::read_to_string(target.join("SHA256SUMS.txt")).unwrap();
    assert!(sums.contains(" *before.json") && sums.contains(" *evidence.html"));
}

#[test]
fn an_earlier_file_says_where_it_is_from() {
    let now = report(2, Status::Good, 5);
    let named = |asset: Option<&str>| Options {
        asset_id: asset.map(str::to_owned),
        ..Options::default()
    };
    for (theirs, ours, warned) in [
        (Some("A-1"), Some("A-1"), false),
        (None, Some("A-1"), true),
        (Some("A-1"), None, true),
        (None, None, true),
    ] {
        let json = report::json(&report(1, Status::Vulnerable, 0), &key, &named(theirs));
        let earlier = Earlier::parse(json.to_string().as_bytes(), &now, ours).unwrap();
        let options = named(ours);
        let page = page(&request(&now, Some(&earlier), &[], &options), &[], &key);
        assert!(page.contains("audit.evidence.beforeReport"));
        assert_eq!(page.contains("audit.evidence.assetUnchecked"), warned);
    }
    // A check of this run needs no such notice.
    let earlier = Earlier::of(&report(1, Status::Vulnerable, 0));
    let options = named(None);
    let page = page(&request(&now, Some(&earlier), &[], &options), &[], &key);
    assert!(!page.contains("audit.evidence.assetUnchecked"));
}

#[test]
fn what_is_hidden_now_is_hidden_before_whatever_the_file_says() {
    let now = report(2, Status::Good, 5);
    let show = Options {
        include_sensitive: true,
        ..Options::default()
    };
    let mut json = report::json(&report(1, Status::Vulnerable, 0), &key, &show);
    json["findings"][0]["facts"][1]["sensitive"] = false.into();
    let earlier = Earlier::parse(json.to_string().as_bytes(), &now, None).unwrap();
    let options = Options::default();
    let page = page(&request(&now, Some(&earlier), &[], &options), &[], &key);
    assert!(!page.contains(SECRET));
}

#[test]
fn erased_pixels_leave_nothing() {
    // An erased pixel that kept its color, a solid and a half one.
    let flat = flatten::<4>(&[9, 8, 7, 0, 9, 8, 7, 255, 0, 0, 0, 128]);
    assert_eq!(flat, [255, 255, 255, 9, 8, 7, 127, 127, 127]);
    assert_eq!(flatten::<2>(&[9, 0, 9, 255]), [255, 9]);
    let clean = clean_png(&screenshot("note")).unwrap();
    let reader = png::Decoder::new(Cursor::new(clean)).read_info().unwrap();
    assert_eq!(reader.info().color_type, png::ColorType::Rgb);
}

#[test]
fn a_change_that_did_not_last_does_not_read_as_done() {
    let entry = |result, effect| HistoryEntry {
        item: "W-04".into(),
        target: "test".into(),
        was: Status::Vulnerable,
        result,
        before: "0".into(),
        after: "8".into(),
        effect,
        partial: false,
    };
    assert!(history_line(&entry("applied", Some("restart")), &key).contains("0 → 8"));
    let undone = history_line(&entry("reverted", Some("restart")), &key);
    assert!(!undone.contains('→') && !undone.contains("audit.effect"));
}

#[test]
fn hidden_values_stay_hidden_in_an_earlier_report_too() {
    let now = report(2, Status::Good, 5);
    let hide = Options::default();
    let show = Options {
        include_sensitive: true,
        ..Options::default()
    };
    let json = report::json(&report(1, Status::Vulnerable, 0), &key, &show).to_string();
    let open = Earlier::parse(json.as_bytes(), &now, None).unwrap();
    let json = report::json(&report(1, Status::Vulnerable, 0), &key, &hide).to_string();
    let masked = Earlier::parse(json.as_bytes(), &now, None).unwrap();

    for (earlier, options, shown) in [(&open, &hide, 0), (&open, &show, 2), (&masked, &show, 1)] {
        let request = request(&now, Some(earlier), &[], options);
        let (headers, rows) = compared(&now.findings[0], &request, &key);
        assert_eq!(headers.len(), 3);
        assert!(rows.iter().all(|row| row.len() == 3));
        let row = rows.last().unwrap();
        let found = row.iter().filter(|cell| cell.contains(SECRET)).count();
        assert_eq!(found, shown, "{row:?}");
        assert!(!page(&request, &[], &key).contains("<b>"));
    }
}

#[test]
fn a_report_that_does_not_fit_is_refused() {
    let now = report(5, Status::Good, 5);
    let options = Options {
        asset_id: Some("A-1".into()),
        ..Options::default()
    };
    let json = |change: &dyn Fn(&mut Value)| {
        let mut value = report::json(&report(1, Status::Vulnerable, 0), &key, &options);
        change(&mut value);
        value.to_string()
    };
    let parse = |text: &str, asset| Earlier::parse(text.as_bytes(), &now, asset).map(drop);
    assert_eq!(parse(&json(&|_| {}), None), Ok(()));
    assert_eq!(parse(&json(&|_| {}), Some("A-1")), Ok(()));
    assert_eq!(parse(&json(&|_| {}), Some("A-2")), Err(Refusal::OtherAsset));
    for (field, value, refusal) in [
        ("schema", Value::from(99), Refusal::NotAReport),
        ("standard", "other".into(), Refusal::NotAReport),
        ("profile", "pc".into(), Refusal::OtherProfile),
        ("checkedAt", 6.into(), Refusal::NotEarlier),
        ("findings", Value::Null, Refusal::NotAReport),
        (
            "findings",
            serde_json::json!([
                {"id": "W-04", "status": "good", "facts": []},
                {"id": "W-04", "status": "vulnerable", "facts": []},
            ]),
            Refusal::NotAReport,
        ),
        (
            "findings",
            serde_json::json!([
                {"id": "W-04", "status": "good", "facts": [{"key": "a text", "value": 1}]},
            ]),
            Refusal::NotAReport,
        ),
    ] {
        let text = json(&|report| report[field] = value.clone());
        assert_eq!(parse(&text, None), Err(refusal), "{field}");
    }
    assert_eq!(parse("{", None), Err(Refusal::NotAReport));
}

#[test]
fn only_png_files_of_known_items_are_attached() {
    let folder = Folder::new("attach");
    let path = folder.0.join("shot.png");
    fs::write(&path, screenshot("note")).unwrap();
    assert_eq!(
        Attachment::read("W-99", &path).unwrap_err(),
        Refusal::UnknownItem
    );
    let missing = folder.0.join("missing.png");
    assert_eq!(
        Attachment::read("W-04", &missing).unwrap_err(),
        Refusal::Unreadable
    );
    let other_profile = [Attachment::read("PC-01", &path).unwrap()];
    assert_eq!(
        check(&report(1, Status::Good, 5), &other_profile),
        Err(Refusal::UnknownItem)
    );
    fs::write(&path, b"<svg onload=alert(1)>").unwrap();
    assert_eq!(
        Attachment::read("W-04", &path).unwrap_err(),
        Refusal::NotPng
    );
}

#[test]
fn facts_pair_up_by_name_and_none_is_lost() {
    let mut old = report(1, Status::Vulnerable, 0);
    old.findings[0]
        .facts
        .push(Fact::new("gone", FactValue::Flag(true)));
    let now = report(2, Status::Good, 5);
    let earlier = Earlier::of(&old);
    let options = Options::default();
    let (_, rows) = compared(
        &now.findings[0],
        &request(&now, Some(&earlier), &[], &options),
        &key,
    );
    assert!(rows.contains(&vec![
        "audit.fact.lockoutThreshold".into(),
        "0".into(),
        "5".into()
    ]));
    assert!(rows.contains(&vec![
        "audit.fact.gone".into(),
        "audit.report.yes".into(),
        String::new()
    ]));
}

#[test]
fn a_change_says_what_was_read() {
    assert_eq!(change(Status::Vulnerable, Status::Good), "fixed");
    assert_eq!(change(Status::Unreadable, Status::Good), "nowGood");
    assert_eq!(change(Status::Good, Status::Vulnerable), "worse");
    assert_eq!(change(Status::Manual, Status::Vulnerable), "open");
    assert_eq!(change(Status::Vulnerable, Status::Unreadable), "check");
}

#[test]
fn base64_pads_the_last_group() {
    for (plain, encoded) in [("", ""), ("f", "Zg=="), ("fo", "Zm8="), ("foo", "Zm9v")] {
        assert_eq!(base64(plain.as_bytes()), encoded);
    }
}

#[test]
fn a_picture_grows_with_its_text() {
    let now = report(2, Status::Good, 5);
    let options = Options::default();
    let request = request(&now, None, &[], &options);
    let height = |sheet: &image::Sheet| {
        let bytes = image::draw(sheet).unwrap();
        let reader = png::Decoder::new(Cursor::new(bytes)).read_info().unwrap();
        assert_eq!(reader.info().width, 1200);
        reader.info().height
    };
    let mut sheet = sheet(&now.findings[0], &request, &key);
    let short = height(&sheet);
    sheet.table[0][1] = "a\\".repeat(400);
    assert!(height(&sheet) > short);
}

#[test]
fn the_report_pictures_are_one_png_per_item_and_unmarked() {
    let now = report(2, Status::Good, 5);
    let options = Options::default();
    let drawn = pictures(&now, &key, &options, &[]);
    assert_eq!(drawn.len(), now.findings.len());
    for (item, png) in &drawn {
        assert!(now.findings.iter().any(|finding| finding.id == item));
        assert!(png.starts_with(b"\x89PNG\r\n\x1a\n"), "{item}");
    }
    // Without a mark they are the same bytes as the evidence folder's pictures.
    let folder = Folder::new("report-pictures");
    let target = folder.0.join("evidence");
    save(&target, &request(&now, None, &[], &options), &key).unwrap();
    for (item, png) in &drawn {
        let saved = fs::read(target.join("images").join(format!("{item}.png"))).unwrap();
        assert_eq!(&saved, png, "{item}");
    }
}

#[test]
fn a_mark_is_on_what_goodgood_made_and_not_on_a_chosen_file() {
    let folder = Folder::new("marked");
    let source = folder.0.join("shot.png");
    fs::write(&source, screenshot("")).unwrap();
    let chosen = Attachment::read("W-04", &source).unwrap();
    let taken = Attachment {
        window: Some(super::Window {
            label: "services",
            taken_at: "12:00".into(),
            partial: false,
        }),
        ..chosen.clone()
    };
    let attachments = [chosen, taken];
    let now = report(2, Status::Good, 5);
    let options = Options::default();
    let mark = Mark {
        style: MarkStyle::TitleBar,
        host: "SRV-EXAMPLE".into(),
    };
    let written = |name: &str, mark| {
        let target = folder.0.join(name);
        let request = Request {
            mark,
            ..request(&now, None, &attachments, &options)
        };
        save(&target, &request, &key).unwrap();
        let read = |name: &str| fs::read(target.join(name)).unwrap();
        (
            read("images/W-04.png"),
            read("attachments/W-04-01.png"),
            read("attachments/W-04-02.png"),
            String::from_utf8(read("evidence.html")).unwrap(),
        )
    };
    let plain = written("plain", None);
    let marked = written("with", Some(&mark));
    assert_ne!(plain.0, marked.0);
    assert_eq!(plain.1, marked.1);
    assert_ne!(plain.2, marked.2);
    assert!(!plain.3.contains("SRV-EXAMPLE"));
    // The page holds the same pictures as the files.
    assert!(marked.3.contains("SRV-EXAMPLE"));
    assert!(marked.3.contains(&super::base64(&marked.2)));
}

fn table(
    item: &'static str,
    contents: Result<String, Failure>,
    events: usize,
    more: bool,
) -> Table {
    Table {
        item,
        contents,
        events,
        more,
    }
}

#[test]
fn no_tables_leave_the_folder_and_sheet_as_before() {
    let folder = Folder::new("no-tables");
    let now = report(2, Status::Good, 5);
    let options = Options::default();
    let target = folder.0.join("evidence");
    save(&target, &request(&now, None, &[], &options), &key).unwrap();
    assert!(!target.join("logs").exists());
    let sums = fs::read_to_string(target.join("SHA256SUMS.txt")).unwrap();
    assert!(!sums.contains("logs/"));
    let sheet = fs::read_to_string(target.join("evidence.csv")).unwrap();
    let header = sheet.lines().next().unwrap();
    assert_eq!(header.matches(',').count() + 1, 12);
    assert!(!sheet.contains("audit.evidence.logs"));
}

#[test]
fn a_table_is_saved_listed_and_hashed() {
    let folder = Folder::new("table");
    let mut now = report(2, Status::Good, 5);
    now.findings.push(Finding::new("W-42", Status::Good));
    let options = Options::default();
    let tables = [table("W-42", Ok("summary".into()), 3, true)];
    let target = folder.0.join("evidence");
    let request = Request {
        tables: &tables,
        ..request(&now, None, &[], &options)
    };
    save(&target, &request, &key).unwrap();
    assert_eq!(
        fs::read_to_string(target.join("logs/W-42.csv")).unwrap(),
        "summary"
    );
    let sums = fs::read_to_string(target.join("SHA256SUMS.txt")).unwrap();
    let hash = sha256(b"summary").unwrap();
    assert!(sums.contains(&format!("{hash} *logs/W-42.csv")));
    let sheet = fs::read_to_string(target.join("evidence.csv")).unwrap();
    assert!(sheet.contains("logs/W-42.csv"));
    let page = fs::read_to_string(target.join("evidence.html")).unwrap();
    assert!(page.contains("audit.evidence.logs.title"));
    assert!(page.contains("href=\"logs/W-42.csv\""));
    assert!(page.contains("audit.evidence.logs.partial"));
}

#[test]
fn a_denied_table_has_no_file_and_says_why() {
    let folder = Folder::new("denied");
    let now = report(2, Status::Good, 5);
    let options = Options::default();
    let tables = [table("W-04", Err(Failure::Denied), 0, false)];
    let target = folder.0.join("evidence");
    let request = Request {
        tables: &tables,
        ..request(&now, None, &[], &options)
    };
    save(&target, &request, &key).unwrap();
    assert!(!target.join("logs").exists());
    let sheet = fs::read_to_string(target.join("evidence.csv")).unwrap();
    assert!(sheet.contains("audit.evidence.logs.denied"));
    let page = fs::read_to_string(target.join("evidence.html")).unwrap();
    assert!(page.contains("audit.evidence.logs.denied"));
}

#[test]
fn a_failed_save_removes_the_logs_folder_too() {
    let folder = Folder::new("logs-undo");
    let target = folder.0.join("evidence");
    let old = report(1, Status::Vulnerable, 0);
    let now = report(2, Status::Good, 5);
    let options = Options::default();
    let prepared = prepare(&target, &old, &key, &options).unwrap();
    fs::write(target.join("report.html"), "in the way").unwrap();
    let tables = [table("W-04", Ok("summary".into()), 1, false)];
    let request = Request {
        tables: &tables,
        ..request(&now, None, &[], &options)
    };
    assert!(prepared.save(&request, &key).is_err());
    assert!(!target.join("logs").exists());
    assert!(target.join(BEFORE).exists());
}

#[test]
fn reading_w_42_from_this_computer_does_not_panic() {
    let cancel = std::sync::atomic::AtomicBool::new(false);
    assert!(Table::read("W-99", 0, 1, &cancel).is_none());
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis() as i64)
        .unwrap_or(0);
    let found =
        Table::read("W-42", now - 7 * 86_400_000, now, &cancel).expect("W-42 relates to logs");
    match found.contents {
        Ok(csv) => assert!(csv.starts_with('\u{feff}') && csv.contains("\"level\"")),
        Err(Failure::Denied) => {}
        Err(failure) => panic!("unexpected failure: {failure:?}"),
    }
}

fn outcome(stopped: Option<u32>, cancelled: bool) -> Outcome {
    Outcome {
        stopped,
        cancelled,
        ..Outcome::default()
    }
}

fn read_table(item: &'static str, outcome: Outcome) -> Table {
    let related = related::audit(item).expect("item has related logs");
    tables::read_with(item, &related, 0, 1, |_, _| Ok((outcome, Vec::new())))
}

#[test]
fn a_read_that_stopped_or_was_cancelled_is_a_failure() {
    let stopped = read_table("W-04", outcome(Some(5), false));
    assert_eq!(stopped.contents, Err(Failure::Other(5)));
    let cancelled = read_table("W-04", outcome(None, true));
    assert!(matches!(cancelled.contents, Err(Failure::Other(_))));
}

#[test]
fn stopped_and_cancelled_tables_leave_no_log_file() {
    let folder = Folder::new("stopped");
    let now = report(2, Status::Good, 5);
    let options = Options::default();
    for (name, result) in [
        ("stopped", outcome(Some(5), false)),
        ("cancelled", outcome(None, true)),
    ] {
        let tables = [read_table("W-04", result)];
        let target = folder.0.join(name);
        let request = Request {
            tables: &tables,
            ..request(&now, None, &[], &options)
        };
        save(&target, &request, &key).unwrap();
        assert!(!target.join("logs").exists(), "{name}");
        let sheet = fs::read_to_string(target.join("evidence.csv")).unwrap();
        assert!(sheet.contains("audit.evidence.logs.failed"), "{name}");
    }
}

#[test]
fn table_all_leaves_out_items_that_do_not_apply() {
    let mut now = report(2, Status::Good, 5);
    now.findings = vec![
        Finding::new("W-42", Status::NotApplicable),
        Finding::new("W-04", Status::Good),
    ];
    let cancel = std::sync::atomic::AtomicBool::new(false);
    let tables = tables::all(&now, 1_700_000_000_000, &cancel);
    let items: Vec<&str> = tables.iter().map(|table| table.item).collect();
    assert_eq!(items, ["W-04"]);
}
