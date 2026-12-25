//! `--cli audit`: the read-only KISA check and the report files made from it.
//! Nothing in this file remediates anything.

use std::io::{self, Write};
use std::path::{Path, PathBuf};

use goodgood_core::{
    audit::{
        self, Profile, Report, Status,
        report::{self, Format, Options},
    },
    i18n, tr,
};
use serde_json::json;

use super::{CliError, clip, value, write_json, write_table, write_text};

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
}

pub(super) fn cmd_audit(args: &[String], json: bool, out: &mut dyn Write) -> Result<(), CliError> {
    #[cfg(feature = "remediation")]
    if args.first().is_some_and(|word| remedy::handles(word)) {
        return remedy::cmd(args, json, out);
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
    while index < args.len() {
        match args[index].as_str() {
            "--json" => {
                json = true;
                index += 1;
            }
            "--profile" => {
                let given = value(args, &mut index, "--profile")?;
                profile = Some(match given.to_ascii_lowercase().as_str() {
                    "server" => Profile::Server,
                    "pc" => Profile::Pc,
                    _ => return Err(invalid("--profile", given)),
                });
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
                format = Some(match given.to_ascii_lowercase().as_str() {
                    "html" => Format::Html,
                    "json" => Format::Json,
                    "csv" => Format::Csv,
                    _ => return Err(invalid("--format", given)),
                });
            }
            "--asset-id" if saving => {
                let given = value(args, &mut index, "--asset-id")?;
                if given.trim().is_empty() {
                    return Err(invalid("--asset-id", given));
                }
                asset_id = Some(given.trim().to_owned());
            }
            "--include-sensitive" if saving => {
                include_sensitive = true;
                index += 1;
            }
            "--overwrite" if saving => {
                overwrite = true;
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
    }))
}

fn invalid(option: &str, given: &str) -> CliError {
    CliError::usage(tr!("cli.invalidValue", option = option, value = given))
}

fn format_of(path: &Path) -> Format {
    match path.extension().and_then(|extension| extension.to_str()) {
        Some(extension) if extension.eq_ignore_ascii_case("json") => Format::Json,
        Some(extension) if extension.eq_ignore_ascii_case("csv") => Format::Csv,
        _ => Format::Html,
    }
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
    // Checked before the run so a refusal does not take seconds; `report::save`
    // still refuses if the file appears meanwhile.
    if !request.overwrite && request.out.exists() {
        return Err(exists(&request.out));
    }
    let report = audit::run(request.profile);
    let options = Options {
        include_sensitive: request.include_sensitive,
        asset_id: request.asset_id.clone(),
        checked_at: local_time(report.checked_at),
    };
    let contents = report::render(request.format, &report, &i18n::text, &options);
    report::save(&request.out, &contents, request.overwrite).map_err(|error| {
        if error.kind() == io::ErrorKind::AlreadyExists && !request.overwrite {
            exists(&request.out)
        } else {
            CliError::runtime(tr!(
                "cli.audit.writeFailed",
                path = request.out.display().to_string(),
                error = error.to_string()
            ))
        }
    })?;

    let path = request.out.display().to_string();
    if request.json {
        return write_json(
            out,
            &json!({
                "out": path,
                "format": match request.format {
                    Format::Html => "html",
                    Format::Json => "json",
                    Format::Csv => "csv",
                },
                "includeSensitive": request.include_sensitive,
                "summary": report.summary,
            }),
        );
    }
    write_text(out, &tr!("cli.audit.saved", path = path))?;
    if request.include_sensitive {
        write_text(out, &i18n::text("audit.report.sensitiveShown"))?;
    }
    Ok(())
}

fn exists(path: &Path) -> CliError {
    CliError::runtime(tr!("cli.audit.exists", path = path.display().to_string()))
}

fn local_time(unix_ms: i64) -> Option<String> {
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

    use goodgood_core::{
        audit::{Domain, Fact, FactValue, Finding, OsInfo, SCHEMA, STANDARD, Summary, catalog},
        i18n::Locale,
    };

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
        assert_eq!(format_of(Path::new("report")), Format::Html);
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
            &["report", "--out", "a", "--format", "pdf"],
            &["report", "--out", "a", "--asset-id", " "],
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
                };
                for format in [Format::Html, Format::Json, Format::Csv] {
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
}
