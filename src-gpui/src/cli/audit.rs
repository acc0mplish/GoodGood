//! `--cli audit`: the read-only KISA check and the report files made from it.
//! Nothing in this file remediates anything.

use std::io::{self, Write};
use std::path::{Path, PathBuf};

use goodgood_app::report::{self as document_report, Format, Output};
use goodgood_core::{
    audit::{
        self, Profile, Report, Status,
        evidence::{self as core_evidence, Attachment, MAX_ATTACHMENTS, Refusal},
        report::{self, HistoryEntry, Options},
        screens::{self, Miss, Progress},
    },
    i18n, tr,
};
use goodgood_document::Font;
use serde_json::json;

use super::{CliError, clip, value, write_json, write_table, write_text};

mod evidence;
#[cfg(feature = "remediation")]
mod remedy;

/// Titles are long; the report file keeps them whole.
const TITLE_WIDTH: usize = 60;

#[derive(Debug, PartialEq, Eq)]
enum Command {
    Show {
        profile: Option<Profile>,
        json: bool,
        only_vulnerable: bool,
    },
    Save(Save),
}

#[derive(Debug, PartialEq, Eq)]
struct Save {
    profile: Option<Profile>,
    json: bool,
    out: PathBuf,
    format: Format,
    asset_id: Option<String>,
    include_sensitive: bool,
    overwrite: bool,
    /// Item number and PNG file.
    attach: Vec<(String, PathBuf)>,
    /// Also photographs the Windows windows of the items.
    capture: bool,
}

pub(super) fn cmd_audit(args: &[String], json: bool, out: &mut dyn Write) -> Result<(), CliError> {
    #[cfg(feature = "remediation")]
    if args.first().is_some_and(|word| remedy::handles(word)) {
        return remedy::cmd(args, json, out);
    }
    if args.first().is_some_and(|word| word == "evidence") {
        return evidence::cmd(args, json, out);
    }
    match parse(args, json)? {
        Command::Show {
            profile,
            json,
            only_vulnerable,
        } => show(&audit::run(profile), json, only_vulnerable, out),
        Command::Save(request) => save(&request, out),
    }
}

/// Parsed in full before the check runs, which takes seconds.
fn parse(args: &[String], mut json: bool) -> Result<Command, CliError> {
    let saving = args.first().is_some_and(|first| first == "report");
    let mut index = usize::from(saving);
    let mut profile = None;
    let mut only_vulnerable = false;
    let mut out = None;
    let mut format = None;
    let mut asset_id = None;
    let mut include_sensitive = false;
    let mut overwrite = false;
    let mut attach = Vec::new();
    let mut capture = false;
    while index < args.len() {
        match args[index].as_str() {
            "--json" => {
                json = true;
                index += 1;
            }
            "--profile" => {
                profile = Some(profile_of(value(args, &mut index, "--profile")?)?);
            }
            "--only" if !saving => {
                let given = value(args, &mut index, "--only")?;
                if !given.eq_ignore_ascii_case("vulnerable") {
                    return Err(invalid("--only", given));
                }
                only_vulnerable = true;
            }
            "--out" if saving => {
                let given = value(args, &mut index, "--out")?;
                if given.is_empty() {
                    return Err(invalid("--out", given));
                }
                out = Some(PathBuf::from(given));
            }
            "--format" if saving => {
                let given = value(args, &mut index, "--format")?;
                format = Some(Format::from_name(given).ok_or_else(|| invalid("--format", given))?);
            }
            "--asset-id" if saving => {
                asset_id = Some(evidence::asset_id(args, &mut index)?);
            }
            "--include-sensitive" if saving => {
                include_sensitive = true;
                index += 1;
            }
            "--overwrite" if saving => {
                overwrite = true;
                index += 1;
            }
            "--attach" if saving => {
                let given = value(args, &mut index, "--attach")?;
                let (item, file) = given
                    .split_once('=')
                    .filter(|(_, file)| !file.is_empty())
                    .ok_or_else(|| invalid("--attach", given))?;
                let item = item.trim().to_ascii_uppercase();
                attach.push((item, PathBuf::from(file)));
            }
            "--capture" if saving => {
                capture = true;
                index += 1;
            }
            other => return Err(CliError::usage(tr!("cli.unknownOption", option = other))),
        }
    }
    if !saving {
        return Ok(Command::Show {
            profile,
            json,
            only_vulnerable,
        });
    }
    let Some(out) = out else {
        return Err(CliError::usage(tr!("cli.audit.outRequired")));
    };
    let format = format.unwrap_or_else(|| format_of(&out));
    Ok(Command::Save(Save {
        profile,
        json,
        out,
        format,
        asset_id,
        include_sensitive,
        overwrite,
        attach,
        capture,
    }))
}

fn profile_of(given: &str) -> Result<Profile, CliError> {
    match given.to_ascii_lowercase().as_str() {
        "server" => Ok(Profile::Server),
        "pc" => Ok(Profile::Pc),
        _ => Err(invalid("--profile", given)),
    }
}

fn invalid(option: &str, given: &str) -> CliError {
    CliError::usage(tr!("cli.invalidValue", option = option, value = given))
}

fn format_of(path: &Path) -> Format {
    Format::from_extension(path).unwrap_or(Format::Html)
}

/// Screen output never carries sensitive values: there is no option for it.
fn show(
    report: &Report,
    json: bool,
    only_vulnerable: bool,
    out: &mut dyn Write,
) -> Result<(), CliError> {
    let shown = |status| !only_vulnerable || status == Status::Vulnerable;
    if json {
        // The summary keeps counting the whole check.
        let mut report_json = report::json(report, &i18n::text, &Options::default());
        if let Some(findings) = report_json["findings"].as_array_mut() {
            let mut keep = report.findings.iter().map(|finding| shown(finding.status));
            findings.retain(|_| keep.next().unwrap_or(false));
        }
        return write_json(out, &report_json);
    }

    write_summary(report, out)?;
    let rows: Vec<Vec<String>> = report
        .findings
        .iter()
        .filter(|finding| shown(finding.status))
        .map(|finding| {
            vec![
                finding.id.to_owned(),
                report::severity_text(finding.id, &i18n::text),
                report::status_text(finding, &i18n::text),
                clip(
                    &i18n::text(&format!("audit.items.{}.title", finding.id)),
                    TITLE_WIDTH,
                ),
            ]
        })
        .collect();
    write_text(out, "")?;
    if rows.is_empty() {
        return write_text(out, &tr!("cli.noItems"));
    }
    let headers = ["id", "severity", "status", "title"]
        .map(|column| i18n::text(&format!("audit.report.column.{column}")));
    write_table(out, &headers, &rows)
}

fn write_summary(report: &Report, out: &mut dyn Write) -> Result<(), CliError> {
    let text = i18n::text;
    let profile = match report.profile {
        Profile::Server => "audit.report.profile.server",
        Profile::Pc => "audit.report.profile.pc",
    };
    let privilege = if report.elevated {
        "audit.report.privilege.administrator"
    } else {
        "audit.report.privilege.standard"
    };
    let summary = &report.summary;
    let counts = [
        ("audit.report.total", summary.total),
        ("audit.status.good", summary.good),
        ("audit.status.vulnerable", summary.vulnerable),
        ("audit.status.manual", summary.manual),
        ("audit.status.notApplicable", summary.not_applicable),
        ("audit.status.unreadable", summary.unreadable),
    ]
    .map(|(key, count)| format!("{}: {count}", text(key)))
    .join(", ");
    let compliance = summary
        .compliance()
        .map_or_else(|| "-".to_owned(), |percent| format!("{percent:.1}%"));

    write_text(
        out,
        &format!("{}: {}", text("audit.report.column.profile"), text(profile)),
    )?;
    write_text(
        out,
        &format!(
            "{}: {}",
            text("audit.report.column.privilege"),
            text(privilege)
        ),
    )?;
    write_text(out, &counts)?;
    write_text(
        out,
        &format!("{}: {compliance}", text("audit.report.compliance")),
    )?;
    if !report.elevated {
        write_text(out, &text("audit.report.standardNotice"))?;
    }
    write_text(out, &text("audit.report.disclaimer"))
}

fn save(request: &Save, out: &mut dyn Write) -> Result<(), CliError> {
    // Checked before the run so a refusal does not take seconds; `save_bytes`
    // still refuses if the file appears meanwhile.
    if !request.overwrite && request.out.exists() {
        return Err(exists(&request.out));
    }
    if request.attach.len() > MAX_ATTACHMENTS {
        return Err(evidence::refused("--attach", Refusal::TooMany));
    }
    let mut attachments = request
        .attach
        .iter()
        .map(|(item, file)| {
            Attachment::read(item, file).map_err(|refusal| {
                evidence::refused(&format!("{item}={}", file.display()), refusal)
            })
        })
        .collect::<Result<Vec<_>, _>>()?;
    let report = audit::run(request.profile);
    check_attachments(&report, &attachments, "--attach")?;
    let mut missed = Vec::new();
    let mut captured = 0usize;
    if request.capture {
        if !request.json {
            write_text(out, &i18n::text("cli.audit.screensTaking"))?;
        }
        let items: Vec<&str> = report.findings.iter().map(|finding| finding.id).collect();
        let taken = screens::take(&items, request.include_sensitive, &Progress::new());
        missed = taken.missed;
        let room = MAX_ATTACHMENTS - attachments.len();
        captured = taken.shots.len().min(room);
        missed.extend(
            taken.shots[captured..]
                .iter()
                .map(|shot| (shot.item, Miss::Limit)),
        );
        missed.dedup();
        attachments.extend(taken.shots.into_iter().take(room).map(|shot| {
            let at = local_time(shot.taken_at);
            Attachment::of(shot, at)
        }));
        check_attachments(&report, &attachments, "--capture")?;
    }
    let options = Options {
        include_sensitive: request.include_sensitive,
        asset_id: request.asset_id.clone(),
        checked_at: local_time(report.checked_at),
        ..Options::default()
    };
    let history: &[HistoryEntry] = &[];
    let pictures = if uses_pictures(request.format) {
        let mut pictures = core_evidence::pictures(&report, &i18n::text, &options, history);
        pictures.extend(
            attachments
                .iter()
                .map(|one| (one.item().to_owned(), one.png().to_vec())),
        );
        pictures
    } else {
        Vec::new()
    };
    let output = write_report(
        &request.out,
        request.format,
        &report,
        &options,
        history,
        &pictures,
        font_from_settings(),
        request.overwrite,
    )?;

    let path = request.out.display().to_string();
    if request.json {
        return write_json(
            out,
            &json!({
                "out": path,
                "format": request.format.extension(),
                "includeSensitive": request.include_sensitive,
                "summary": report.summary,
                "missingGlyphs": output.missing_glyphs,
                "pictures": pictures.len(),
                "screens": request.capture.then(|| json!({
                    "taken": captured,
                    "missed": missed
                        .iter()
                        .map(|(item, miss)| json!({"item": item, "reason": miss.code()}))
                        .collect::<Vec<_>>(),
                })),
            }),
        );
    }
    if request.capture {
        write_text(out, &tr!("cli.audit.screensTaken", count = captured))?;
        evidence::write_missed(&missed, out)?;
    }
    write_text(out, &tr!("cli.audit.saved", path = path))?;
    if request.include_sensitive {
        write_text(out, &i18n::text("audit.report.sensitiveShown"))?;
    }
    warn_missing_glyphs(output.missing_glyphs, out)
}

fn uses_pictures(format: Format) -> bool {
    matches!(
        format,
        Format::Html | Format::Pdf | Format::Hwpx | Format::Xlsx
    )
}

fn check_attachments(
    report: &Report,
    attachments: &[Attachment],
    option: &str,
) -> Result<(), CliError> {
    core_evidence::check(report, attachments).map_err(|refusal| {
        let foreign = |one: &&Attachment| !report.findings.iter().any(|f| f.id == one.item());
        let item = attachments
            .iter()
            .find(foreign)
            .filter(|_| refusal == Refusal::UnknownItem)
            .map_or_else(String::new, |one| format!(" {}", one.item()));
        evidence::refused(&format!("{option}{item}"), refusal)
    })
}

/// Warns when characters had no glyph and were drawn as empty boxes.
fn warn_missing_glyphs(missing_glyphs: usize, out: &mut dyn Write) -> Result<(), CliError> {
    if missing_glyphs > 0 {
        write_text(out, &tr!("cli.audit.glyphsMissing", count = missing_glyphs))?;
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn write_report(
    path: &Path,
    format: Format,
    report: &Report,
    options: &Options,
    history: &[HistoryEntry],
    pictures: &[(String, Vec<u8>)],
    font: Font,
    overwrite: bool,
) -> Result<Output, CliError> {
    let write_failure = |error: &str| {
        CliError::runtime(tr!(
            "cli.audit.writeFailed",
            path = path.display().to_string(),
            error = error
        ))
    };
    let output = document_report::encode(
        format,
        report,
        &i18n::text,
        options,
        history,
        pictures,
        font,
    )
    .map_err(|error| write_failure(&error.to_string()))?;
    report::save_bytes(path, &output.bytes, overwrite).map_err(|error| {
        if error.kind() == io::ErrorKind::AlreadyExists && !overwrite {
            exists(path)
        } else {
            write_failure(&error.to_string())
        }
    })?;
    Ok(output)
}

fn preferences_path() -> Option<PathBuf> {
    let identifier = if cfg!(debug_assertions) {
        goodgood_app::config::development_identifier(env!("CARGO_MANIFEST_DIR"))
    } else {
        goodgood_app::config::identifier().into()
    };
    let base = std::env::var_os("APPDATA")?;
    Some(
        PathBuf::from(base)
            .join(identifier)
            .join("preferences.json"),
    )
}

fn font_from_settings() -> Font {
    preferences_path().map_or(Font::System, |path| font_from_file(&path))
}

fn font_from_file(path: &Path) -> Font {
    goodgood_app::preferences::load(path).map_or(Font::System, |preferences| {
        font_from_preferences(&preferences)
    })
}

pub(crate) fn font_from_preferences(preferences: &goodgood_app::preferences::Preferences) -> Font {
    preferences
        .get("fontFamily")
        .and_then(|value| value.as_str())
        .and_then(goodgood_document::font::Family::from_id)
        .map_or(Font::System, |family| match family {
            goodgood_document::font::Family::Pretendard => Font::Pretendard,
            goodgood_document::font::Family::Freesentation => Font::Freesentation,
        })
}

fn exists(path: &Path) -> CliError {
    CliError::runtime(tr!("cli.audit.exists", path = path.display().to_string()))
}

pub(crate) fn local_time(unix_ms: i64) -> Option<String> {
    let at = time::OffsetDateTime::from_unix_timestamp(unix_ms.div_euclid(1000)).ok()?;
    let offset = time::UtcOffset::local_offset_at(at).unwrap_or(time::UtcOffset::UTC);
    Some(format!(
        "{} ({})",
        crate::regional::date_time(at.to_offset(offset)),
        crate::regional::offset_label(offset)
    ))
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::collections::BTreeSet;
    use std::fs;

    use goodgood_core::{
        audit::{Domain, Fact, FactValue, Finding, OsInfo, SCHEMA, STANDARD, Summary, catalog},
        i18n::Locale,
    };
    use goodgood_document::Block;
    use sha2::{Digest, Sha256};

    use super::*;
    use crate::cli::ErrorKind;

    const SECRET: &str = "SECRET-ACCOUNT";
    const LOCALES: [Locale; 7] = [
        Locale::KoKr,
        Locale::EnUs,
        Locale::EsEs,
        Locale::DeDe,
        Locale::JaJp,
        Locale::FrFr,
        Locale::RuRu,
    ];

    fn args(list: &[&str]) -> Vec<String> {
        list.iter().map(|arg| (*arg).to_owned()).collect()
    }

    fn sample(profile: Profile, domain: Domain, elevated: bool) -> Report {
        let findings = vec![
            Finding::new("W-01", Status::Vulnerable)
                .because("passwordStrengthUnknown")
                .fact(Fact::sensitive(
                    "administratorName",
                    FactValue::Text(SECRET.to_owned()),
                ))
                .fact(Fact::new("administratorRenamed", FactValue::Flag(false)))
                .fact(Fact::new("logsNotOverwritten", FactValue::List(Vec::new())))
                .fact(Fact::new("lastUpdateDate", FactValue::Missing)),
            Finding::new("W-02", Status::Good)
                .fact(Fact::new("guestEnabled", FactValue::Flag(true))),
            Finding::new("W-03", Status::Manual).partial(),
            Finding::new("W-04", Status::NotApplicable),
            Finding::new("W-47", Status::Unreadable),
        ];
        Report {
            schema: SCHEMA,
            standard: STANDARD,
            profile,
            os: OsInfo {
                name: "Windows Server".to_owned(),
                build: 26100,
                revision: 1,
                server_core: false,
            },
            domain,
            elevated,
            checked_at: 0,
            duration_ms: 1,
            summary: Summary::of(&findings),
            findings,
        }
    }

    fn shown(report: &Report, json: bool, only_vulnerable: bool) -> String {
        let mut out = Vec::new();
        show(report, json, only_vulnerable, &mut out).expect("writing to memory");
        String::from_utf8(out).expect("UTF-8 output")
    }

    #[test]
    fn show_takes_a_profile_and_a_filter() {
        assert_eq!(
            parse(&[], false).unwrap(),
            Command::Show {
                profile: None,
                json: false,
                only_vulnerable: false
            }
        );
        assert_eq!(
            parse(
                &args(&["--profile", "PC", "--only", "vulnerable", "--json"]),
                false
            )
            .unwrap(),
            Command::Show {
                profile: Some(Profile::Pc),
                json: true,
                only_vulnerable: true
            }
        );
    }

    #[test]
    fn report_masks_and_keeps_existing_files_unless_told_otherwise() {
        let Command::Save(plain) = parse(&args(&["report", "--out", "a.CSV"]), false).unwrap()
        else {
            panic!("expected a report request");
        };
        assert_eq!(plain.format, Format::Csv);
        assert!(!plain.include_sensitive && !plain.overwrite);
        assert_eq!(plain.asset_id, None);
        assert!(plain.attach.is_empty() && !plain.capture);

        let Command::Save(full) = parse(
            &args(&[
                "report",
                "--out",
                "a.json",
                "--format",
                "html",
                "--asset-id",
                " SRV-7 ",
                "--include-sensitive",
                "--overwrite",
                "--profile",
                "server",
                "--attach",
                "w-01=a=b.png",
                "--attach",
                "W-02=c.png",
                "--capture",
            ]),
            true,
        )
        .unwrap() else {
            panic!("expected a report request");
        };
        assert_eq!(full.format, Format::Html);
        assert_eq!(full.asset_id.as_deref(), Some("SRV-7"));
        assert!(full.include_sensitive && full.overwrite && full.json);
        assert_eq!(full.profile, Some(Profile::Server));
        assert_eq!(
            full.attach,
            [
                ("W-01".to_owned(), PathBuf::from("a=b.png")),
                ("W-02".to_owned(), PathBuf::from("c.png")),
            ]
        );
        assert!(full.capture);
        for (format, uses) in [
            (Format::Html, true),
            (Format::Json, false),
            (Format::Csv, false),
            (Format::Pdf, true),
            (Format::Hwpx, true),
            (Format::Xlsx, true),
        ] {
            assert_eq!(uses_pictures(format), uses, "{format:?}");
        }
        assert_eq!(format_of(Path::new("report")), Format::Html);
        for (name, expected) in [
            ("pdf", Format::Pdf),
            ("HWPX", Format::Hwpx),
            ("xlsx", Format::Xlsx),
            ("json", Format::Json),
            ("csv", Format::Csv),
        ] {
            let Command::Save(request) = parse(
                &args(&["report", "--out", "a.out", "--format", name]),
                false,
            )
            .unwrap() else {
                panic!("expected a report request");
            };
            assert_eq!(request.format, expected, "{name}");
        }
        for (file, expected) in [
            ("a.pdf", Format::Pdf),
            ("a.hwpx", Format::Hwpx),
            ("a.XLSX", Format::Xlsx),
            ("a.JSON", Format::Json),
            ("a.csv", Format::Csv),
            ("a", Format::Html),
        ] {
            assert_eq!(format_of(Path::new(file)), expected, "{file}");
            let Command::Save(request) = parse(&args(&["report", "--out", file]), false).unwrap()
            else {
                panic!("expected a report request");
            };
            assert_eq!(request.format, expected, "{file}");
        }
    }

    #[test]
    fn wrong_arguments_are_usage_errors() {
        for wrong in [
            &["--profile"][..],
            &["--profile", "mac"],
            &["--only", "good"],
            // Screen output has no way to show originals.
            &["--include-sensitive"],
            &["--out", "a.html"],
            &["fix"],
            &["report"],
            &["report", "--out"],
            &["report", "--out", ""],
            &["report", "--out", "a", "--format", "docx"],
            &["report", "--out", "a", "--asset-id", " "],
            &["report", "--out", "a", "--attach", "W-01"],
            &["report", "--out", "a", "--attach", "W-01="],
            &["report", "--out", "a", "--only", "vulnerable"],
        ] {
            let error = parse(&args(wrong), false).expect_err("usage error");
            assert_eq!(error.kind, ErrorKind::Usage, "{wrong:?}");
        }
    }

    #[test]
    fn screen_output_hides_sensitive_values() {
        let report = sample(Profile::Server, Domain::Member, false);
        for json in [false, true] {
            assert!(!shown(&report, json, false).contains(SECRET));
        }
    }

    #[test]
    fn filtering_keeps_the_summary_of_the_whole_check() {
        let report = sample(Profile::Server, Domain::Standalone, true);
        let value: serde_json::Value =
            serde_json::from_str(&shown(&report, true, true)).expect("JSON");
        assert_eq!(value["findings"].as_array().map(Vec::len), Some(1));
        assert_eq!(value["findings"][0]["id"], "W-01");
        assert_eq!(value["summary"]["total"], 5);
        let table = shown(&report, false, true);
        assert!(table.contains("W-01") && !table.contains("W-02"));
    }

    #[test]
    fn every_key_the_check_shows_is_in_every_catalog() {
        crate::catalog::register();
        let used = RefCell::new(BTreeSet::new());
        let record = |key: &str| {
            used.borrow_mut().insert(key.to_owned());
            String::new()
        };
        for (profile, domain, elevated) in [
            (Profile::Server, Domain::Standalone, false),
            (Profile::Server, Domain::Member, true),
            (Profile::Pc, Domain::Controller, false),
            (Profile::Pc, Domain::Unknown, true),
        ] {
            let report = sample(profile, domain, elevated);
            for include_sensitive in [false, true] {
                let options = Options {
                    include_sensitive,
                    asset_id: Some("asset".to_owned()),
                    checked_at: None,
                    ..Options::default()
                };
                for format in [
                    goodgood_core::audit::report::Format::Html,
                    goodgood_core::audit::report::Format::Json,
                    goodgood_core::audit::report::Format::Csv,
                ] {
                    report::render(format, &report, &record, &options);
                }
            }
        }
        let mut keys = used.into_inner();
        for profile in [Profile::Server, Profile::Pc] {
            for item in catalog::items(profile) {
                for field in ["title", "criterion", "remedy", "impact"] {
                    keys.insert(format!("audit.items.{}.{field}", item.id));
                }
            }
        }
        for (group, names) in [
            (
                "status",
                &[
                    "good",
                    "vulnerable",
                    "manual",
                    "notApplicable",
                    "unreadable",
                ][..],
            ),
            ("severity", &["high", "medium", "low"]),
            ("area", &["account", "service", "patch", "log", "security"]),
            ("grade", &["auto", "approve", "impact", "guide"]),
        ] {
            keys.extend(names.iter().map(|name| format!("audit.{group}.{name}")));
        }
        keys.extend(
            [
                "audit.unset",
                "audit.reason.checkFailed",
                "audit.report.standardNotice",
                "cli.audit.exists",
                "cli.audit.glyphsMissing",
                "cli.audit.outRequired",
                "cli.audit.saved",
                "cli.audit.writeFailed",
            ]
            .map(str::to_owned),
        );
        for locale in LOCALES {
            let missing: Vec<&String> = keys
                .iter()
                .filter(|key| i18n::text_in(locale, key) == **key)
                .collect();
            assert!(missing.is_empty(), "{locale:?}: {missing:?}");
        }
    }

    fn document_text(document: &goodgood_document::Document) -> String {
        let mut out = String::new();
        for sheet in &document.sheets {
            for block in &sheet.blocks {
                match block {
                    Block::Heading(_, text) => out.push_str(&text.flat()),
                    Block::Fields(fields) => {
                        for field in fields {
                            out.push_str(&field.label);
                            out.push_str(&field.value.flat());
                        }
                    }
                    Block::Paragraph(paragraph) => out.push_str(&paragraph.text.flat()),
                    Block::List(items) => {
                        for item in items {
                            out.push_str(&item.flat());
                        }
                    }
                    Block::Table(table) => {
                        for cell in &table.header {
                            out.push_str(&cell.text.flat());
                        }
                        for row in &table.rows {
                            for cell in row {
                                out.push_str(&cell.text.flat());
                            }
                        }
                    }
                    Block::Records(records) => {
                        out.push_str(&records.title);
                        for record in &records.items {
                            out.push_str(&record.title.flat());
                            for item in &record.items {
                                match item {
                                    goodgood_document::RecordItem::Field(field) => {
                                        out.push_str(&field.label);
                                        out.push_str(&field.value.flat());
                                    }
                                    goodgood_document::RecordItem::List { label, items } => {
                                        out.push_str(label);
                                        for item in items {
                                            out.push_str(&item.flat());
                                        }
                                    }
                                    goodgood_document::RecordItem::Blank(label) => {
                                        out.push_str(label);
                                    }
                                    goodgood_document::RecordItem::Picture { caption, .. } => {
                                        if let Some(caption) = caption {
                                            out.push_str(&caption.flat());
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
    fn missing_glyphs_are_warned_only_when_some_are_missing() {
        let mut none = Vec::new();
        warn_missing_glyphs(0, &mut none).expect("writing to memory");
        assert!(none.is_empty());

        let mut some = Vec::new();
        warn_missing_glyphs(2, &mut some).expect("writing to memory");
        let text = String::from_utf8(some).expect("UTF-8 output");
        assert_eq!(
            text,
            format!(
                "{}\n",
                goodgood_core::tr!("cli.audit.glyphsMissing", count = 2)
            )
        );
    }

    #[test]
    fn fonts_follow_preferences_and_fall_back_to_system() {
        let directory =
            std::env::temp_dir().join(format!("goodgood-cli-font-{}", std::process::id()));
        let _ = fs::remove_dir_all(&directory);
        fs::create_dir_all(&directory).unwrap();
        let path = directory.join("preferences.json");
        assert_eq!(font_from_file(&path), Font::System);
        for (value, expected) in [
            ("system", Font::System),
            ("pretendard", Font::Pretendard),
            ("freesentation", Font::Freesentation),
            ("unknown", Font::System),
        ] {
            goodgood_app::preferences::replace(
                &path,
                &goodgood_app::preferences::Preferences::from([(
                    "fontFamily".to_owned(),
                    json!(value),
                )]),
            )
            .unwrap();
            assert_eq!(font_from_file(&path), expected, "{value}");
        }
        fs::write(&path, b"{broken").unwrap();
        assert_eq!(font_from_file(&path), Font::System);
        fs::remove_dir_all(&directory).unwrap();
    }

    #[test]
    fn document_reports_are_masked_and_deterministic() {
        // Another test may register the catalogs mid-run; settle them first.
        crate::catalog::register();
        let directory =
            std::env::temp_dir().join(format!("goodgood-cli-report-doc-{}", std::process::id()));
        let _ = fs::remove_dir_all(&directory);
        fs::create_dir_all(&directory).unwrap();
        let report = sample(Profile::Server, Domain::Standalone, false);
        let options = Options {
            include_sensitive: false,
            asset_id: Some("SRV-1".into()),
            checked_at: None,
            ..Options::default()
        };
        let hidden_document =
            goodgood_app::report::document(&report, &i18n::text, &options, &[], &[], Font::System);
        let hidden_text = document_text(&hidden_document);
        assert!(!hidden_text.contains(SECRET), "{hidden_text}");
        let shown_options = Options {
            include_sensitive: true,
            ..options.clone()
        };
        let shown_document = goodgood_app::report::document(
            &report,
            &i18n::text,
            &shown_options,
            &[],
            &[],
            Font::System,
        );
        assert!(document_text(&shown_document).contains(SECRET));

        for (format, extension) in [
            (Format::Hwpx, "hwpx"),
            (Format::Xlsx, "xlsx"),
            (Format::Pdf, "pdf"),
        ] {
            let first = directory.join(format!("first.{extension}"));
            let second = directory.join(format!("second.{extension}"));
            let output = write_report(
                &first,
                format,
                &report,
                &options,
                &[],
                &[],
                Font::System,
                false,
            )
            .unwrap();
            write_report(
                &second,
                format,
                &report,
                &options,
                &[],
                &[],
                Font::System,
                false,
            )
            .unwrap();
            let first_bytes = fs::read(&first).unwrap();
            let second_bytes = fs::read(&second).unwrap();
            assert_eq!(first_bytes, output.bytes, "{extension}");
            assert_eq!(first_bytes, second_bytes, "{extension}");
            assert_eq!(
                Sha256::digest(&first_bytes),
                Sha256::digest(&second_bytes),
                "{extension}"
            );
            let expected = goodgood_app::report::encode(
                format,
                &report,
                &i18n::text,
                &options,
                &[],
                &[],
                Font::System,
            )
            .unwrap();
            assert_eq!(first_bytes, expected.bytes, "{extension}");
        }

        let path = directory.join("report.hwpx");
        write_report(
            &path,
            Format::Hwpx,
            &report,
            &options,
            &[],
            &[],
            Font::System,
            false,
        )
        .unwrap();
        let error = write_report(
            &path,
            Format::Hwpx,
            &report,
            &options,
            &[],
            &[],
            Font::System,
            false,
        )
        .unwrap_err();
        assert_eq!(error.kind, ErrorKind::Runtime);
        write_report(
            &path,
            Format::Hwpx,
            &report,
            &options,
            &[],
            &[],
            Font::System,
            true,
        )
        .unwrap();
        fs::remove_dir_all(&directory).unwrap();
    }
}
