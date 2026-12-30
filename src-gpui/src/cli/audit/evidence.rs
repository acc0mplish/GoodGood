//! `--cli audit evidence`: checks this computer and writes the folder that is
//! handed in. Changes no setting.

use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::time::{SystemTime, UNIX_EPOCH};

#[cfg(feature = "remediation")]
use goodgood_core::audit::evidence::Prepared;
use goodgood_core::{
    audit::{
        self, Profile, Report,
        evidence::{
            self, Attachment, Earlier, MAX_ATTACHMENTS, Mark, MarkStyle, Refusal, Request, Saved,
        },
        report::{HistoryEntry, Options},
        screens::{self, Miss, Progress, Taken},
    },
    i18n, tr,
};
use serde_json::json;

use super::{invalid, local_time, profile_of};
use crate::cli::{CliError, value, write_json, write_text};

#[derive(Debug, Default, PartialEq, Eq)]
struct Command {
    out: PathBuf,
    before: Option<PathBuf>,
    /// Item number and PNG file.
    attach: Vec<(String, PathBuf)>,
    profile: Option<Profile>,
    asset_id: Option<String>,
    include_sensitive: bool,
    /// Also photographs the Windows windows of the items.
    capture: bool,
    /// Also saves a summary of the logs related to each item.
    logs: bool,
    mark: Marking,
    json: bool,
}

/// How the pictures GoodGood makes say which computer they are of.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Marking(Option<MarkStyle>);

impl Default for Marking {
    fn default() -> Self {
        Self(Some(MarkStyle::default()))
    }
}

pub(super) fn cmd(args: &[String], json: bool, out: &mut dyn Write) -> Result<(), CliError> {
    run(&parse(args, json)?, audit::run, screens::take, out)
}

fn parse(args: &[String], json: bool) -> Result<Command, CliError> {
    let mut command = Command {
        json,
        ..Command::default()
    };
    let mut index = 1;
    while index < args.len() {
        match args[index].as_str() {
            "--json" => {
                command.json = true;
                index += 1;
            }
            "--include-sensitive" => {
                command.include_sensitive = true;
                index += 1;
            }
            "--capture" => {
                command.capture = true;
                index += 1;
            }
            "--logs" => {
                command.logs = true;
                index += 1;
            }
            "--mark" => {
                let given = value(args, &mut index, "--mark")?;
                command.mark = Marking(match given {
                    "title" => Some(MarkStyle::TitleBar),
                    "watermark" => Some(MarkStyle::Watermark),
                    "none" => None,
                    _ => return Err(invalid("--mark", given)),
                });
            }
            "--profile" => {
                command.profile = Some(profile_of(value(args, &mut index, "--profile")?)?);
            }
            "--out" => command.out = path(args, &mut index, "--out")?,
            "--before" => command.before = Some(path(args, &mut index, "--before")?),
            "--asset-id" => command.asset_id = Some(asset_id(args, &mut index)?),
            "--attach" => {
                let given = value(args, &mut index, "--attach")?;
                let (item, file) = given
                    .split_once('=')
                    .filter(|(_, file)| !file.is_empty())
                    .ok_or_else(|| invalid("--attach", given))?;
                let item = item.trim().to_ascii_uppercase();
                command.attach.push((item, PathBuf::from(file)));
            }
            other => return Err(CliError::usage(tr!("cli.unknownOption", option = other))),
        }
    }
    if command.out.as_os_str().is_empty() {
        return Err(CliError::usage(tr!("cli.audit.evidenceOutRequired")));
    }
    Ok(command)
}

pub(super) fn path(args: &[String], index: &mut usize, option: &str) -> Result<PathBuf, CliError> {
    let given = value(args, index, option)?;
    if given.is_empty() {
        return Err(invalid(option, given));
    }
    Ok(PathBuf::from(given))
}

pub(super) fn asset_id(args: &[String], index: &mut usize) -> Result<String, CliError> {
    let given = value(args, index, "--asset-id")?;
    let trimmed = given.trim();
    if trimmed.is_empty() {
        return Err(invalid("--asset-id", given));
    }
    Ok(trimmed.to_owned())
}

fn run(
    command: &Command,
    check: impl FnOnce(Option<Profile>) -> Report,
    take: impl FnOnce(&[&str], bool, &Progress) -> Taken,
    out: &mut dyn Write,
) -> Result<(), CliError> {
    // Refused before the check, which takes seconds, where that needs no report.
    check_folder(&command.out)?;
    if command.attach.len() > MAX_ATTACHMENTS {
        return Err(refused("--attach", Refusal::TooMany));
    }
    let mut attachments = command
        .attach
        .iter()
        .map(|(item, file)| {
            Attachment::read(item, file)
                .map_err(|refusal| refused(&format!("{item}={}", file.display()), refusal))
        })
        .collect::<Result<Vec<_>, _>>()?;

    let report = check(command.profile);
    evidence::check(&report, &attachments).map_err(|refusal| {
        let foreign = |one: &&Attachment| !report.findings.iter().any(|f| f.id == one.item());
        let item = attachments
            .iter()
            .find(foreign)
            .filter(|_| refusal == Refusal::UnknownItem)
            .map_or_else(String::new, |one| format!(" {}", one.item()));
        refused(&format!("--attach{item}"), refusal)
    })?;
    let before = command
        .before
        .as_ref()
        .map(|file| {
            Earlier::read(file, &report, command.asset_id.as_deref())
                .map_err(|refusal| refused(&file.display().to_string(), refusal))
        })
        .transpose()?;
    let mut missed = Vec::new();
    let mut captured = 0;
    if command.capture {
        if !command.json {
            write_text(out, &i18n::text("cli.audit.screensTaking"))?;
        }
        let items: Vec<&str> = report.findings.iter().map(|finding| finding.id).collect();
        let taken = take(&items, command.include_sensitive, &Progress::new());
        missed = taken.missed;
        // Those somebody chose come first.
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
        evidence::check(&report, &attachments).map_err(|refusal| refused("--capture", refusal))?;
    }
    let options = Options {
        include_sensitive: command.include_sensitive,
        asset_id: command.asset_id.clone(),
        checked_at: local_time(report.checked_at),
        ..Options::default()
    };
    let mark = command.mark.0.and_then(Mark::here);
    let tables = if command.logs {
        let cancel = AtomicBool::new(false);
        evidence::all(&report, now_ms(), &cancel)
    } else {
        Vec::new()
    };
    let request = Request {
        report: &report,
        before: before.as_ref(),
        before_checked_at: before.as_ref().and_then(|one| local_time(one.checked_at)),
        attachments: &attachments,
        history: &[],
        options: &options,
        mark: mark.as_ref(),
        tables: &tables,
    };
    let saved = evidence::save_reports(&command.out, &request, &i18n::text, |pictures| {
        encode_reports(&report, &options, &[], pictures)
    })
    .map_err(|error| failed(&command.out, &error))?;
    if command.json {
        return write_json(
            out,
            &json!({
                "evidence": saved_json(&command.out, &saved),
                "includeSensitive": command.include_sensitive,
                "screens": command.capture.then(|| json!({
                    "taken": captured,
                    "missed": missed
                        .iter()
                        .map(|(item, miss)| json!({"item": item, "reason": miss.code()}))
                        .collect::<Vec<_>>(),
                })),
                "summary": report.summary,
            }),
        );
    }
    if command.capture {
        write_text(out, &tr!("cli.audit.screensTaken", count = captured))?;
        write_missed(&missed, out)?;
    }
    write_saved(&command.out, &saved, command.include_sensitive, out)
}

/// The six report files every saved folder holds, with the same pictures.
fn encode_reports(
    report: &Report,
    options: &Options,
    history: &[HistoryEntry],
    pictures: &[(String, Vec<u8>)],
) -> io::Result<Vec<evidence::ReportFile>> {
    let font = super::font_from_settings();
    let mut files = Vec::with_capacity(6);
    for format in [
        goodgood_app::report::Format::Html,
        goodgood_app::report::Format::Json,
        goodgood_app::report::Format::Csv,
        goodgood_app::report::Format::Pdf,
        goodgood_app::report::Format::Hwpx,
        goodgood_app::report::Format::Xlsx,
    ] {
        let output = goodgood_app::report::encode(
            format,
            report,
            &i18n::text,
            options,
            history,
            pictures,
            font,
        )
        .map_err(|error| io::Error::other(error.to_string()))?;
        files.push(evidence::ReportFile {
            name: format!("report.{}", format.extension()),
            contents: output.bytes,
        });
    }
    Ok(files)
}

/// The items without a picture, together by reason.
pub(super) fn write_missed(missed: &[(&str, Miss)], out: &mut dyn Write) -> Result<(), CliError> {
    if missed.is_empty() {
        return Ok(());
    }
    write_text(out, &i18n::text("cli.audit.screensMissed"))?;
    for (index, (_, miss)) in missed.iter().enumerate() {
        if missed[..index].iter().any(|(_, earlier)| earlier == miss) {
            continue;
        }
        let items: Vec<&str> = missed
            .iter()
            .filter(|(_, other)| other == miss)
            .map(|(item, _)| *item)
            .collect();
        let line = format!("  {}: {}", items.join(", "), miss.text(&i18n::text));
        write_text(out, &line)?;
    }
    Ok(())
}

pub(super) fn refused(what: &str, refusal: Refusal) -> CliError {
    CliError::runtime(tr!(
        "cli.audit.evidenceRefused",
        file = what,
        reason = refusal.text(&i18n::text)
    ))
}

pub(super) fn check_folder(folder: &Path) -> Result<(), CliError> {
    evidence::check_folder(folder)
        .and_then(|()| evidence::check_font(&i18n::text))
        .map_err(|error| failed(folder, &error))
}

fn failed(folder: &Path, error: &io::Error) -> CliError {
    let path = folder.display().to_string();
    CliError::runtime(match error.kind() {
        io::ErrorKind::AlreadyExists => tr!("cli.audit.evidenceExists", path = path),
        io::ErrorKind::Unsupported => i18n::text("cli.audit.evidenceNoFont"),
        _ => tr!(
            "cli.audit.evidenceFailed",
            path = path,
            error = error.to_string()
        ),
    })
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_millis() as i64)
}

/// Keeps the check from before a change on disk before anything is changed.
#[cfg(feature = "remediation")]
pub(super) fn prepare(
    folder: &Path,
    before: &Report,
    options: &Options,
) -> Result<Prepared, CliError> {
    evidence::prepare(folder, before, &i18n::text, options).map_err(|error| failed(folder, &error))
}

#[cfg(feature = "remediation")]
pub(super) fn finish(
    folder: &Path,
    prepared: Prepared,
    before: &Report,
    after: &Report,
    history: &[HistoryEntry],
    options: &Options,
) -> Result<Saved, CliError> {
    let earlier = Earlier::of(before);
    let mark = Mark::here(MarkStyle::default());
    let request = Request {
        report: after,
        before: Some(&earlier),
        before_checked_at: local_time(before.checked_at),
        attachments: &[],
        history,
        options,
        mark: mark.as_ref(),
        tables: &[],
    };
    prepared
        .save_reports(&request, &i18n::text, |pictures| {
            encode_reports(after, options, history, pictures)
        })
        .map_err(|error| {
            let kept = folder.join(evidence::BEFORE).display().to_string();
            let mut error = failed(folder, &error);
            error.message.push('\n');
            error
                .message
                .push_str(&tr!("cli.audit.evidenceBeforeKept", path = kept));
            error
        })
}

pub(super) fn saved_json(folder: &Path, saved: &Saved) -> serde_json::Value {
    json!({
        "folder": folder.display().to_string(),
        "files": saved.files,
        "sha256": saved.sha256,
    })
}

pub(super) fn write_saved(
    folder: &Path,
    saved: &Saved,
    include_sensitive: bool,
    out: &mut dyn Write,
) -> Result<(), CliError> {
    let path = folder.display().to_string();
    write_text(
        out,
        &tr!("cli.audit.evidenceSaved", path = path, count = saved.files),
    )?;
    write_text(
        out,
        &tr!("cli.audit.evidenceDigest", digest = &saved.sha256),
    )?;
    if include_sensitive {
        write_text(out, &i18n::text("audit.report.sensitiveShown"))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::PathBuf;

    use goodgood_core::audit::evidence::MarkStyle;
    use goodgood_core::audit::screens::{Miss, Progress, Taken};
    use goodgood_core::audit::{
        Domain, Finding, OsInfo, Profile, Report, SCHEMA, STANDARD, Status, Summary,
    };

    use super::{Command, parse, run};
    use crate::cli::ErrorKind;

    fn args(list: &[&str]) -> Vec<String> {
        std::iter::once("evidence")
            .chain(list.iter().copied())
            .map(str::to_owned)
            .collect()
    }

    fn report(checked_at: i64, status: Status) -> Report {
        let findings = vec![Finding::new("PC-02", status)];
        Report {
            schema: SCHEMA,
            standard: STANDARD,
            profile: Profile::Pc,
            os: OsInfo {
                name: "Windows".into(),
                build: 26200,
                revision: 1,
                server_core: false,
            },
            domain: Domain::Standalone,
            elevated: false,
            checked_at,
            duration_ms: 1,
            summary: Summary::of(&findings),
            findings,
        }
    }

    #[test]
    fn pictures_are_marked_unless_told_otherwise() {
        let mark = |given: &[&str]| {
            let given = [&["--out", "x"], given].concat();
            super::parse(&args(&given), false).map(|command| command.mark.0)
        };
        assert_eq!(mark(&[]).unwrap(), Some(MarkStyle::TitleBar));
        let watermark = mark(&["--mark", "watermark"]).unwrap();
        assert_eq!(watermark, Some(MarkStyle::Watermark));
        assert_eq!(mark(&["--mark", "none"]).unwrap(), None);
        assert_eq!(mark(&["--mark", "x"]).unwrap_err().kind, ErrorKind::Usage);
    }

    #[test]
    fn the_log_summary_is_left_out_unless_asked_for() {
        let given = args(&["--out", "e"]);
        assert!(!parse(&given, false).unwrap().logs);
        let given = args(&["--out", "e", "--logs"]);
        assert!(parse(&given, false).unwrap().logs);
    }

    #[test]
    fn options_are_read_in_full_before_anything_runs() {
        let given = args(&[
            "--out",
            "e",
            "--before",
            "b.json",
            "--attach",
            "pc-02=a=b.png",
            "--attach",
            "PC-03=c.png",
            "--asset-id",
            " A-1 ",
            "--profile",
            "PC",
        ]);
        let command = parse(&given, false).unwrap();
        assert_eq!(command.out, PathBuf::from("e"));
        assert_eq!(command.before, Some(PathBuf::from("b.json")));
        assert_eq!(
            command.attach,
            [
                ("PC-02".to_owned(), PathBuf::from("a=b.png")),
                ("PC-03".to_owned(), PathBuf::from("c.png")),
            ]
        );
        assert_eq!(command.asset_id.as_deref(), Some("A-1"));
        assert_eq!(command.profile, Some(Profile::Pc));
        for wrong in [
            &[][..],
            &["--out"],
            &["--out", ""],
            &["--out", "e", "--attach", "PC-02"],
            &["--out", "e", "--attach", "PC-02="],
            &["--out", "e", "--asset-id", " "],
            &["--out", "e", "--overwrite"],
        ] {
            let error = parse(&args(wrong), false).unwrap_err();
            assert_eq!(error.kind, ErrorKind::Usage, "{wrong:?}");
        }
    }

    #[test]
    fn a_saved_folder_serves_as_the_earlier_check() {
        let root =
            std::env::temp_dir().join(format!("goodgood-cli-evidence-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        let first = root.join("first");
        let mut command = Command {
            out: first.clone(),
            json: true,
            ..Command::default()
        };
        let none = |_: &[&str], _: bool, _: &Progress| -> Taken { panic!("not asked for") };
        run(
            &command,
            |_| report(1, Status::Vulnerable),
            none,
            &mut Vec::new(),
        )
        .unwrap();
        for name in [
            "report.html",
            "report.csv",
            "report.json",
            "report.pdf",
            "report.hwpx",
            "report.xlsx",
        ] {
            assert!(first.join(name).is_file(), "{name}");
        }

        command.out = root.join("second");
        command.before = Some(first.join("report.json"));
        command.capture = true;
        let mut out = Vec::new();
        let missing = |items: &[&str], names: bool, _: &Progress| {
            assert_eq!((items, names), (&["PC-02"][..], false));
            Taken {
                shots: Vec::new(),
                missed: vec![("PC-02", Miss::NeedsAdmin)],
            }
        };
        run(&command, |_| report(2, Status::Good), missing, &mut out).unwrap();
        let out: serde_json::Value = serde_json::from_slice(&out).unwrap();
        assert_eq!(out["screens"]["missed"][0]["reason"], "needsAdmin");
        assert_eq!(out["evidence"]["sha256"].as_str().map(str::len), Some(64));
        assert!(
            root.join("second")
                .join("images")
                .join("PC-02.png")
                .exists()
        );

        // Refused before the check: the folder is in use, or a file is wrong.
        let never = |_: Option<Profile>| -> Report { panic!("checked") };
        assert!(run(&command, never, none, &mut Vec::new()).is_err());
        command.out = root.join("third");
        command.attach = vec![("PC-02".into(), first.join("report.json"))];
        assert!(run(&command, never, none, &mut Vec::new()).is_err());
        assert!(!command.out.exists());
        fs::remove_dir_all(&root).unwrap();
    }
}
