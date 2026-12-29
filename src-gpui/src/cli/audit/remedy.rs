//! `--cli audit apply|rollback|history`. Built only with the `remediation`
//! feature, which is on by default and in shipped builds; `--no-default-features`
//! turns it off.

use std::fs::File;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use goodgood_core::{
    audit::{
        self, Finding, Profile, Report, Status, Summary, catalog,
        remedy::{
            Authority, Error, Kind, Setting, Start, Target,
            apply::{self, ItemOutcome, Outcome},
            plan::{self, Effect, Parameters, Plan, Selection, Skip, Skipped},
            policy::{self, Policy, PolicyError},
            store::{Directory, Record, State, Store},
            system::Windows,
            targets::{self, AccountField},
        },
        report::{self, HistoryEntry, Options},
    },
    i18n, tr,
};
use serde_json::{Value, json};

use super::{TITLE_WIDTH, evidence, exists, format_of, invalid, local_time};
use crate::cli::{CliError, ErrorKind, clip, value, write_json, write_table, write_text};

/// More than any policy needs, so a wrong file is not read whole.
const POLICY_LIMIT: u64 = 1024 * 1024;

/// The operation named in errors about the folder of saved values.
const STORE_FOLDER: &str = "store folder";

/// Names a host, so it is hidden like the time servers of the check.
const SENSITIVE_TARGET: &str = "time.ntpServer";

#[derive(Debug, PartialEq, Eq)]
enum Command {
    Apply(Apply),
    Rollback {
        items: Option<Vec<String>>,
        json: bool,
    },
    History {
        json: bool,
        include_sensitive: bool,
    },
}

#[derive(Debug, Default, PartialEq, Eq)]
struct Apply {
    automatic: bool,
    items: Vec<String>,
    /// The file and the SHA-256 it must have.
    policy: Option<(PathBuf, String)>,
    /// The digest of the plan that was approved.
    expect_plan: Option<String>,
    include_sensitive: bool,
    dry_run: bool,
    out: Option<PathBuf>,
    /// The folder of evidence comparing the check before with the one after.
    evidence: Option<PathBuf>,
    asset_id: Option<String>,
    overwrite: bool,
    json: bool,
}

/// What the commands need of this computer, so that the order they ask for it
/// in can be tested without changing one.
trait Machine {
    fn audit(&mut self, profile: Option<Profile>) -> Report;
    fn policy(&mut self, bytes: &[u8], sha256: &str, now: i64) -> Result<Policy, PolicyError>;
    fn plan(&mut self, report: &Report, selection: &Selection) -> Plan;
    /// Elevation alone, which writes nothing.
    fn authorize(&mut self) -> Result<(), Error>;
    /// Elevation, then the protected store: nothing is changed without both.
    fn writer(&mut self) -> Result<Box<dyn Writer>, Error>;
    fn records(&mut self) -> Result<Vec<Record>, Error>;
    fn now(&self) -> i64;
}

trait Writer {
    fn apply(&self, plan: &Plan, now: i64) -> Vec<ItemOutcome>;
    fn rollback(&self, items: Option<&[String]>) -> Result<Vec<ItemOutcome>, Error>;
}

struct ThisComputer;

struct Elevated<P> {
    system: Windows,
    store: Directory,
    /// Keeps the store's folder from being swapped while it is in use; dropped
    /// after the store.
    _pin: P,
}

fn open_store(path: &Path) -> Result<Directory, Error> {
    Directory::open(path).map_err(|error| Error::new(STORE_FOLDER, error.code))
}

/// The protected folder of saved values: created on first use, and refused
/// rather than repaired when it is not what was created.
fn store_folder() -> Result<(PathBuf, impl Sized), Error> {
    goodgood_service::remedy_directory().map_err(|code| Error::new(STORE_FOLDER, code))
}

impl Machine for ThisComputer {
    fn audit(&mut self, profile: Option<Profile>) -> Report {
        audit::run(profile)
    }

    fn policy(&mut self, bytes: &[u8], sha256: &str, now: i64) -> Result<Policy, PolicyError> {
        policy::parse(bytes, sha256, now)
    }

    fn plan(&mut self, report: &Report, selection: &Selection) -> Plan {
        plan::plan(report, selection, &Windows::reader())
    }

    fn authorize(&mut self) -> Result<(), Error> {
        Authority::acquire().map(drop)
    }

    fn writer(&mut self) -> Result<Box<dyn Writer>, Error> {
        let authority = Authority::acquire()?;
        let (path, pin) = store_folder()?;
        Ok(Box::new(Elevated {
            system: Windows::writer(authority),
            store: open_store(&path)?,
            _pin: pin,
        }))
    }

    fn records(&mut self) -> Result<Vec<Record>, Error> {
        // Asked first, so that a refused folder is not taken for missing rights.
        Authority::acquire()?;
        let (path, _pin) = store_folder()?;
        open_store(&path)?.records()
    }

    fn now(&self) -> i64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |elapsed| elapsed.as_millis() as i64)
    }
}

impl<P> Writer for Elevated<P> {
    fn apply(&self, plan: &Plan, now: i64) -> Vec<ItemOutcome> {
        apply::apply(plan, &self.system, &self.store, now)
    }

    fn rollback(&self, items: Option<&[String]>) -> Result<Vec<ItemOutcome>, Error> {
        apply::rollback(items, &self.system, &self.store)
    }
}

/// Whether `word` is one of the subcommands here.
pub(super) fn handles(word: &str) -> bool {
    matches!(word, "apply" | "rollback" | "history")
}

pub(super) fn cmd(args: &[String], json: bool, out: &mut dyn Write) -> Result<(), CliError> {
    run(parse(args, json)?, &mut ThisComputer, out)
}

fn run(command: Command, machine: &mut dyn Machine, out: &mut dyn Write) -> Result<(), CliError> {
    match command {
        Command::Apply(request) => apply_items(&request, machine, out),
        Command::Rollback { items, json } => rollback(items.as_deref(), json, machine, out),
        Command::History {
            json,
            include_sensitive,
        } => history(json, include_sensitive, machine, out),
    }
}

// ---- arguments ---------------------------------------------------------------

fn parse(args: &[String], mut json: bool) -> Result<Command, CliError> {
    let word = args.first().map_or("", String::as_str);
    let applying = word == "apply";
    let mut request = Apply::default();
    let mut policy = None;
    let mut sha256 = None;
    let mut index = 1;
    while index < args.len() {
        match args[index].as_str() {
            "--json" => {
                json = true;
                index += 1;
            }
            "--items" if word != "history" => {
                let given = value(args, &mut index, "--items")?;
                add_items(&mut request.items, given)?;
            }
            "--automatic" if applying => {
                request.automatic = true;
                index += 1;
            }
            "--include-sensitive" if word != "rollback" => {
                request.include_sensitive = true;
                index += 1;
            }
            "--expect-plan" if applying => {
                let given = value(args, &mut index, "--expect-plan")?;
                request.expect_plan = Some(sha256_of("--expect-plan", given)?);
            }
            "--dry-run" if applying => {
                request.dry_run = true;
                index += 1;
            }
            "--overwrite" if applying => {
                request.overwrite = true;
                index += 1;
            }
            "--policy" if applying => {
                let given = value(args, &mut index, "--policy")?;
                if given.is_empty() || policy.replace(PathBuf::from(given)).is_some() {
                    return Err(invalid("--policy", given));
                }
            }
            "--sha256" if applying => {
                let given = value(args, &mut index, "--sha256")?;
                sha256 = Some(sha256_of("--sha256", given)?);
            }
            "--out" if applying => {
                let given = value(args, &mut index, "--out")?;
                if given.is_empty() {
                    return Err(invalid("--out", given));
                }
                let path = PathBuf::from(given);
                if goodgood_app::report::Format::from_extension(&path)
                    .is_some_and(goodgood_app::report::Format::is_document)
                {
                    return Err(invalid("--out", given));
                }
                request.out = Some(path);
            }
            "--evidence" if applying => {
                request.evidence = Some(evidence::path(args, &mut index, "--evidence")?);
            }
            "--asset-id" if applying => {
                request.asset_id = Some(evidence::asset_id(args, &mut index)?);
            }
            other => return Err(CliError::usage(tr!("cli.unknownOption", option = other))),
        }
    }
    match word {
        "history" => {
            return Ok(Command::History {
                json,
                include_sensitive: request.include_sensitive,
            });
        }
        "rollback" => {
            return Ok(Command::Rollback {
                items: (!request.items.is_empty()).then_some(request.items),
                json,
            });
        }
        _ => {}
    }
    request.json = json;
    request.policy = match (policy, sha256) {
        (Some(path), Some(sha256)) => Some((path, sha256)),
        (None, None) => None,
        _ => return Err(CliError::usage(tr!("cli.audit.policyNeedsHash"))),
    };
    let named = request.automatic || !request.items.is_empty();
    if request.policy.is_some() && named {
        return Err(CliError::usage(tr!("cli.audit.policyExclusive")));
    }
    if request.policy.is_none() && !named {
        return Err(CliError::usage(tr!("cli.audit.approvalRequired")));
    }
    let writes_files = request.out.is_some() || request.evidence.is_some();
    if request.dry_run && writes_files {
        return Err(CliError::usage(tr!("cli.audit.dryRunNoReport")));
    }
    if request.overwrite && request.out.is_none() {
        return Err(CliError::usage(tr!("cli.audit.overwriteNeedsOut")));
    }
    Ok(Command::Apply(request))
}

fn sha256_of(option: &str, given: &str) -> Result<String, CliError> {
    if given.len() != 64 || !given.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(invalid(option, given));
    }
    Ok(given.to_ascii_lowercase())
}

/// Comma separated item numbers of the guide, in any letter case.
fn add_items(items: &mut Vec<String>, given: &str) -> Result<(), CliError> {
    for word in given.split(',') {
        let Some(item) = catalog::find(&word.trim().to_ascii_uppercase()) else {
            return Err(invalid("--items", given));
        };
        if !items.iter().any(|known| known == item.id) {
            items.push(item.id.to_owned());
        }
    }
    Ok(())
}

// ---- apply -------------------------------------------------------------------

/// Whether `path` is inside `folder`. Windows compares path components without
/// regard to letter case, as its file systems do.
fn inside(path: &Path, folder: &Path) -> bool {
    let absolute = |path: &Path| std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
    let (path, folder) = (absolute(path), absolute(folder));
    let mut parts = path.components();
    folder.components().all(|wanted| {
        parts
            .next()
            .is_some_and(|found| same_component(found, wanted))
    })
}

#[cfg(windows)]
fn same_component(found: std::path::Component<'_>, wanted: std::path::Component<'_>) -> bool {
    found.as_os_str().to_string_lossy().to_lowercase()
        == wanted.as_os_str().to_string_lossy().to_lowercase()
}

#[cfg(not(windows))]
fn same_component(found: std::path::Component<'_>, wanted: std::path::Component<'_>) -> bool {
    found == wanted
}

fn apply_items(
    request: &Apply,
    machine: &mut dyn Machine,
    out: &mut dyn Write,
) -> Result<(), CliError> {
    // Everything that can refuse the command is looked at before the check,
    // which takes seconds, and before anything is changed.
    let approved = match &request.policy {
        Some((path, sha256)) => Some(read_policy(path, sha256, machine)?),
        None => None,
    };
    if let Some(path) = &request.out {
        if !request.overwrite && path.exists() {
            return Err(exists(path));
        }
        let folder = path
            .parent()
            .filter(|folder| !folder.as_os_str().is_empty());
        if folder.is_some_and(|folder| !folder.is_dir()) {
            return Err(write_failed(path, &io::ErrorKind::NotFound.into()));
        }
    }

    if let Some(folder) = &request.evidence {
        evidence::check_folder(folder)?;
        // The hashes would leave that report out.
        if request
            .out
            .as_ref()
            .is_some_and(|path| inside(path, folder))
        {
            return Err(CliError::usage(tr!("cli.audit.outInEvidence")));
        }
    }

    let before = machine.audit(None);
    let selection = match approved {
        Some(policy) if policy.profile != before.profile => {
            return Err(CliError::runtime(tr!("cli.audit.profileMismatch")));
        }
        Some(policy) => policy.selection,
        None => Selection {
            automatic: request.automatic,
            items: request.items.clone(),
            parameters: Parameters::default(),
        },
    };
    let plan = machine.plan(&before, &selection);
    if !request.dry_run {
        machine.authorize().map_err(failure)?;
    }
    // Before anything is written, the folder of saved values included.
    if request
        .expect_plan
        .as_ref()
        .is_some_and(|expected| *expected != plan.digest())
    {
        return Err(CliError::of(
            ErrorKind::PlanChanged,
            tr!("cli.audit.planChanged"),
        ));
    }

    let include_sensitive = request.include_sensitive;
    if request.dry_run {
        let digest = plan.digest();
        if request.json {
            let plan = plan_json(&plan, include_sensitive);
            return write_json(
                out,
                &json!({ "dryRun": true, "planSha256": digest, "plan": plan }),
            );
        }
        write_plan(&plan, include_sensitive, out)?;
        write_text(out, &tr!("cli.audit.planDigest", digest = digest))?;
        return write_text(out, &i18n::text("cli.audit.dryRun"));
    }

    let writer = machine.writer().map_err(failure)?;
    // Shown before the first write, so what cannot be undone is on screen even
    // when the run is cut short.
    if !request.json {
        write_plan(&plan, include_sensitive, out)?;
    }
    let options = |report: &Report| Options {
        include_sensitive,
        asset_id: request.asset_id.clone(),
        checked_at: local_time(report.checked_at),
        ..Options::default()
    };
    let prepared = request
        .evidence
        .as_ref()
        .map(|folder| {
            evidence::prepare(folder, &before, &options(&before)).map(|prepared| (folder, prepared))
        })
        .transpose()?;
    let results = writer.apply(&plan, machine.now());
    // What happened is settled before anything else can fail.
    let planned: Vec<&str> = plan.steps.iter().map(|step| step.item).collect();
    let verdict = verdict(&planned, &results, &plan.skipped);

    let mut after = machine.audit(Some(before.profile));
    mark_sign_in(&mut after, &results);
    let history = entries(&before, &plan, &results, include_sensitive);
    // Saved before anything else is printed: a closed pipe must not lose it.
    let saved = match &request.out {
        Some(path) => save_report(path, request, &after, &history),
        None => Ok(()),
    };
    let written = request
        .out
        .as_ref()
        .filter(|_| saved.is_ok())
        .map(|path| path.display().to_string());
    let packed = prepared
        .map(|(folder, prepared)| {
            let options = options(&after);
            evidence::finish(folder, prepared, &before, &after, &history, &options)
                .map(|saved| (folder, saved))
        })
        .transpose();
    // One of the two failing does not hide the other.
    let (saved, packed) = match (saved, packed) {
        (saved, Ok(packed)) => (saved, packed),
        (Ok(()), Err(error)) => (Err(error), None),
        (Err(first), Err(second)) => (
            Err(CliError {
                message: format!("{}\n{}", first.message, second.message),
                ..first
            }),
            None,
        ),
    };

    let shown = if request.json {
        write_json(
            out,
            &json!({
                "dryRun": false,
                "plan": plan_json(&plan, include_sensitive),
                "results": results,
                "items": compared_json(&before, &after, &plan),
                "summary": { "before": before.summary, "after": after.summary },
                "out": written,
                "evidence": packed.as_ref().map(|(folder, saved)| evidence::saved_json(folder, saved)),
            }),
        )
    } else {
        write_results(&before, &after, &plan, &results, out).and_then(|()| {
            if let Some((folder, saved)) = &packed {
                evidence::write_saved(folder, saved, false, out)?;
            }
            if let Some(path) = &written {
                write_text(out, &tr!("cli.audit.saved", path = path))?;
            }
            if written.is_none() && packed.is_none() {
                return Ok(());
            }
            if include_sensitive {
                write_text(out, &i18n::text("audit.report.sensitiveShown"))?;
            }
            Ok(())
        })
    };

    // A setting that needs a person outweighs a report that was not saved, and
    // that outweighs output nobody received.
    match (verdict, saved) {
        (Err(error), Err(unsaved)) => Err(CliError {
            message: format!("{}\n{}", unsaved.message, error.message),
            ..error
        }),
        (Err(error), Ok(())) => Err(error),
        (Ok(()), saved) => saved.and(shown),
    }
}

/// Read once: the bytes that are hashed are the bytes that are parsed.
fn read_policy(path: &Path, sha256: &str, machine: &mut dyn Machine) -> Result<Policy, CliError> {
    let mut bytes = Vec::new();
    File::open(path)
        .and_then(|file| file.take(POLICY_LIMIT + 1).read_to_end(&mut bytes))
        .map_err(|error| {
            CliError::runtime(tr!(
                "cli.audit.policyUnreadable",
                path = path.display().to_string(),
                error = error.to_string()
            ))
        })?;
    let parsed = if bytes.len() as u64 > POLICY_LIMIT {
        Err(PolicyError::TooLarge)
    } else {
        let now = machine.now();
        machine.policy(&bytes, sha256, now)
    };
    parsed.map_err(|error| {
        let reason = i18n::text(&format!("audit.policyError.{}", policy_error_code(error)));
        CliError::runtime(tr!("cli.audit.policyRefused", reason = reason))
    })
}

/// A change that waits for a sign-in is not yet good. One that waits for a
/// restart is marked by the check itself, which can still tell later.
fn mark_sign_in(report: &mut Report, results: &[ItemOutcome]) {
    for result in results {
        if result.result != Outcome::Applied || result.effect != Some(Effect::NextSignIn) {
            continue;
        }
        let waiting =
            |finding: &&mut Finding| finding.id == result.item && finding.status == Status::Good;
        if let Some(finding) = report.findings.iter_mut().find(waiting) {
            finding.status = Status::Manual;
            finding.reason = Some("pendingSignIn");
        }
    }
    report.summary = Summary::of(&report.findings);
}

fn status_of(report: &Report, item: &str) -> Option<Status> {
    report
        .findings
        .iter()
        .find(|finding| finding.id == item)
        .map(|finding| finding.status)
}

/// A step the apply did not answer for was not reached.
fn result_of<'a>(results: &'a [ItemOutcome], item: &str) -> (Outcome, Option<&'a ItemOutcome>) {
    let found = results.iter().find(|result| result.item == item);
    (
        found.map_or(Outcome::NotReached, |found| found.result),
        found,
    )
}

/// What of an item the plan leaves alone while changing the rest of it.
fn left_out<'a>(plan: &'a Plan, item: &'a str) -> impl Iterator<Item = &'a Skipped> {
    plan.skipped
        .iter()
        .filter(move |skipped| skipped.item == item)
}

fn is_partial(plan: &Plan, item: &str) -> bool {
    plan.steps.iter().any(|step| step.item == item) && left_out(plan, item).next().is_some()
}

fn entries(
    before: &Report,
    plan: &Plan,
    results: &[ItemOutcome],
    include_sensitive: bool,
) -> Vec<HistoryEntry> {
    plan.steps
        .iter()
        .flat_map(|step| {
            let (result, _) = result_of(results, step.item);
            step.edits.iter().map(move |edit| HistoryEntry {
                item: step.item.to_owned(),
                target: edit.change.target.id.to_owned(),
                was: status_of(before, step.item).unwrap_or(Status::Unreadable),
                result: outcome_code(result),
                before: words(edit.change.target, &edit.before, include_sensitive),
                after: words(edit.change.target, &edit.change.setting, include_sensitive),
                // What was not made takes no effect.
                effect: (result == Outcome::Applied).then(|| effect_code(step.effect)),
                partial: is_partial(plan, step.item),
            })
        })
        .collect()
}

fn save_report(
    path: &Path,
    request: &Apply,
    report: &Report,
    history: &[HistoryEntry],
) -> Result<(), CliError> {
    let overwrite = request.overwrite;
    let options = Options {
        include_sensitive: request.include_sensitive,
        asset_id: request.asset_id.clone(),
        checked_at: local_time(report.checked_at),
        ..Options::default()
    };
    let format = format_of(path)
        .core()
        .unwrap_or(goodgood_core::audit::report::Format::Html);
    let contents = report::render_with_history(format, report, &i18n::text, &options, history);
    report::save_bytes(path, contents.as_bytes(), overwrite).map_err(|error| {
        if error.kind() == io::ErrorKind::AlreadyExists && !overwrite {
            exists(path)
        } else {
            write_failed(path, &error)
        }
    })
}

fn write_failed(path: &Path, error: &io::Error) -> CliError {
    CliError::runtime(tr!(
        "cli.audit.writeFailed",
        path = path.display().to_string(),
        error = error.to_string()
    ))
}

// ---- rollback and history ----------------------------------------------------

fn rollback(
    items: Option<&[String]>,
    json: bool,
    machine: &mut dyn Machine,
    out: &mut dyn Write,
) -> Result<(), CliError> {
    let writer = machine.writer().map_err(failure)?;
    let results = writer.rollback(items).map_err(failure)?;
    let verdict = if results.is_empty() {
        Err(CliError::of(
            ErrorKind::NothingToUndo,
            i18n::text("cli.audit.nothingToUndo"),
        ))
    } else {
        verdict(&[], &results, &[])
    };
    let shown = if json {
        write_json(out, &json!({ "results": results }))
    } else if results.is_empty() {
        Ok(())
    } else {
        write_undone(&results, out)
    };
    verdict.and(shown)
}

fn write_undone(results: &[ItemOutcome], out: &mut dyn Write) -> Result<(), CliError> {
    let rows: Vec<Vec<String>> = results
        .iter()
        .map(|result| {
            vec![
                result.item.clone(),
                outcome_words(result.result),
                result.effect.map_or_else(String::new, effect_words),
                result.error.map_or_else(String::new, error_words),
            ]
        })
        .collect();
    write_table(out, &headers(&["id", "outcome", "effect", "note"]), &rows)
}

fn history(
    json: bool,
    include_sensitive: bool,
    machine: &mut dyn Machine,
    out: &mut dyn Write,
) -> Result<(), CliError> {
    let mut records = machine.records().map_err(failure)?;
    for saved in records.iter_mut().flat_map(|record| &mut record.values) {
        if let Some(target) = targets::find(&saved.target) {
            saved.before = shown(target, &saved.before);
            saved.after = shown(target, &saved.after);
        }
    }
    if json {
        let mut listed = json!(records);
        for (index, record) in records.iter().enumerate() {
            for (at, saved) in record.values.iter().enumerate() {
                // A target this version does not know may be one to hide.
                let known = targets::find(&saved.target);
                let value = &mut listed[index]["values"][at];
                for (side, setting) in [("before", &saved.before), ("after", &saved.after)] {
                    if known.is_none_or(|target| hidden(target, setting, include_sensitive)) {
                        value[side] = Value::Null;
                        value["hidden"] = Value::Bool(true);
                    }
                }
            }
        }
        return write_json(out, &json!({ "records": listed }));
    }
    if records.is_empty() {
        return write_text(out, &tr!("cli.noItems"));
    }
    let rows: Vec<Vec<String>> = records
        .iter()
        .flat_map(|record| {
            record.values.iter().map(|saved| {
                // A target this version does not know is named, not shown.
                let written = |setting| {
                    targets::find(&saved.target).map_or_else(
                        || "-".to_owned(),
                        |target| clip(&words(target, setting, include_sensitive), TITLE_WIDTH),
                    )
                };
                vec![
                    record.sequence.to_string(),
                    record.item.clone(),
                    local_time(record.at).unwrap_or_default(),
                    i18n::text(&format!("cli.audit.state.{}", state_code(record.state))),
                    saved.target.clone(),
                    written(&saved.before),
                    written(&saved.after),
                ]
            })
        })
        .collect();
    let columns = [
        "sequence",
        "id",
        "time",
        "state",
        "target",
        "previousValue",
        "newValue",
    ];
    write_table(out, &headers(&columns), &rows)
}

// ---- outcome -----------------------------------------------------------------

/// The exit code of what happened: see `docs/development/kisa-remediation-cli.md`.
fn verdict(planned: &[&str], results: &[ItemOutcome], skipped: &[Skipped]) -> Result<(), CliError> {
    if results
        .iter()
        .any(|result| result.result == Outcome::Inconsistent)
    {
        return Err(CliError::of(
            ErrorKind::NeedsAttention,
            tr!("cli.audit.needsAttention"),
        ));
    }
    let undone = results
        .iter()
        .any(|result| !matches!(result.result, Outcome::Applied | Outcome::RolledBack));
    let unanswered = planned
        .iter()
        .any(|item| result_of(results, item).1.is_none());
    // Approved and still to be done. Only what needed nothing counts as done:
    // the page reports success on 0.
    let left = skipped
        .iter()
        .any(|skip| !matches!(skip.reason, Skip::NotVulnerable | Skip::AlreadySet));
    if undone || unanswered || left {
        return Err(CliError::of(
            ErrorKind::Incomplete,
            tr!("cli.audit.incomplete"),
        ));
    }
    Ok(())
}

fn failure(error: Error) -> CliError {
    const ERROR_ACCESS_DENIED: u32 = 5;
    const ERROR_ELEVATION_REQUIRED: u32 = 740;
    const ERROR_SHARING_VIOLATION: u32 = 32;
    match error.code {
        // Rights were checked before the folder was: this is about the folder.
        code if error.operation == STORE_FOLDER => {
            // In use is not refused: nobody is to be told to delete it.
            let message = if code == ERROR_SHARING_VIOLATION {
                tr!("cli.audit.storeBusy", code = code)
            } else {
                tr!("cli.audit.storeRejected", code = code)
            };
            CliError::of(ErrorKind::StoreRejected, message)
        }
        ERROR_ACCESS_DENIED | ERROR_ELEVATION_REQUIRED => CliError::of(
            ErrorKind::NeedsAdministrator,
            tr!("cli.audit.needsAdministrator"),
        ),
        code => CliError::runtime(tr!(
            "cli.audit.failed",
            operation = error.operation,
            code = code
        )),
    }
}

// ---- wording -----------------------------------------------------------------

fn skip_code(skip: Skip) -> &'static str {
    match skip {
        Skip::NotVulnerable => "notVulnerable",
        Skip::GuidanceOnly => "guidanceOnly",
        Skip::PolicyManaged => "policyManaged",
        Skip::PasswordsWouldExpire => "passwordsWouldExpire",
        Skip::NeedsRestart => "needsRestart",
        Skip::NeedsItem => "needsItem",
        Skip::UnknownItem => "unknownItem",
        Skip::DomainMember => "domainMember",
        Skip::DomainController => "domainController",
        Skip::DomainUnknown => "domainUnknown",
        Skip::Cluster => "cluster",
        Skip::NeedsParameter => "needsParameter",
        Skip::ServiceNotAllowed => "serviceNotAllowed",
        Skip::Unreadable => "unreadable",
        Skip::AlreadySet => "alreadySet",
    }
}

fn outcome_code(outcome: Outcome) -> &'static str {
    match outcome {
        Outcome::Applied => "applied",
        Outcome::NotSaved => "notSaved",
        Outcome::ChangedMeanwhile => "changedMeanwhile",
        Outcome::Reverted => "reverted",
        Outcome::Inconsistent => "inconsistent",
        Outcome::NotReached => "notReached",
        Outcome::RolledBack => "rolledBack",
        Outcome::PartlyRolledBack => "partlyRolledBack",
        Outcome::ChangedByOthers => "changedByOthers",
        Outcome::Refused => "refused",
        Outcome::StillNeeded => "stillNeeded",
    }
}

fn effect_code(effect: Effect) -> &'static str {
    match effect {
        Effect::Now => "now",
        Effect::NextSignIn => "nextSignIn",
        Effect::Restart => "restart",
    }
}

fn policy_error_code(error: PolicyError) -> &'static str {
    match error {
        PolicyError::TooLarge => "tooLarge",
        PolicyError::Malformed => "malformed",
        PolicyError::UnsupportedVersion => "unsupportedVersion",
        PolicyError::Expired => "expired",
        PolicyError::UnknownItem => "unknownItem",
        PolicyError::HashMismatch => "hashMismatch",
    }
}

fn state_code(state: State) -> &'static str {
    match state {
        State::Started => "started",
        State::Applied => "applied",
        State::Reverted => "reverted",
        State::RolledBack => "rolledBack",
    }
}

fn outcome_words(outcome: Outcome) -> String {
    i18n::text(&format!("audit.outcome.{}", outcome_code(outcome)))
}

fn skip_words(skip: Skip) -> String {
    i18n::text(&format!("audit.skip.{}", skip_code(skip)))
}

fn effect_words(effect: Effect) -> String {
    i18n::text(&format!("audit.effect.{}", effect_code(effect)))
}

fn error_words(error: Error) -> String {
    format!("{} ({})", error.operation, error.code)
}

fn headers(columns: &[&str]) -> Vec<String> {
    columns
        .iter()
        .map(|column| i18n::text(&format!("audit.report.column.{column}")))
        .collect()
}

/// What a secret holds is never shown, whatever was handed in.
fn shown(target: &Target, setting: &Setting) -> Setting {
    match target.kind {
        Kind::Secret { .. } if *setting != Setting::Missing => Setting::Secret,
        _ => setting.clone(),
    }
}

/// Whether a value is left out of what is printed or saved. An absent one names
/// nothing.
fn hidden(target: &Target, setting: &Setting, include_sensitive: bool) -> bool {
    !include_sensitive && target.id == SENSITIVE_TARGET && *setting != Setting::Missing
}

/// A setting as a person reads it. The units are in the setting's label.
fn words(target: &Target, setting: &Setting, include_sensitive: bool) -> String {
    let text = i18n::text;
    if hidden(target, setting, include_sensitive) {
        return text("audit.report.hidden");
    }
    let secret = matches!(target.kind, Kind::Secret { .. });
    match shown(target, setting) {
        Setting::Missing if secret => text("cli.audit.absent"),
        Setting::Missing => text("audit.unset"),
        Setting::Secret => text("cli.audit.present"),
        // Control characters would let a registry value steer the console.
        Setting::Text(value) if value.is_empty() => text("audit.report.empty"),
        Setting::Text(value) => value.replace(char::is_control, " "),
        Setting::Service(service) => {
            let start = match service.start {
                Start::Auto => "auto",
                Start::AutoDelayed => "autoDelayed",
                Start::Manual => "manual",
                Start::Disabled => "disabled",
            };
            let state = if service.running {
                "running"
            } else {
                "stopped"
            };
            format!(
                "{}, {}",
                text(&format!("services.startType.{start}")),
                text(&format!("services.state.{state}"))
            )
        }
        Setting::Number(number) => number_words(target.kind, number),
    }
}

fn number_words(kind: Kind, number: u32) -> String {
    let text = i18n::text;
    // Windows keeps the account times in seconds; the labels say days or minutes.
    let in_units = |unit: u32| match number {
        u32::MAX => text("cli.audit.unlimited"),
        _ if number.is_multiple_of(unit) => (number / unit).to_string(),
        _ => format!("{number} s"),
    };
    match kind {
        Kind::Guest | Kind::Template(_) if number <= 1 => text(if number == 1 {
            "audit.report.yes"
        } else {
            "audit.report.no"
        }),
        Kind::Audit(_) if number <= 3 => text(
            [
                "cli.audit.auditing.none",
                "cli.audit.auditing.success",
                "cli.audit.auditing.failure",
                "cli.audit.auditing.both",
            ][number as usize],
        ),
        Kind::Account(AccountField::MaxAge | AccountField::MinAge) => in_units(86_400),
        Kind::Account(AccountField::LockoutDuration | AccountField::LockoutWindow) => in_units(60),
        Kind::LogSize(_) => (number / 1024).to_string(),
        _ => number.to_string(),
    }
}

fn setting_label(target: &Target) -> String {
    i18n::text(&report::target_key(target.id))
}

fn plan_json(plan: &Plan, include_sensitive: bool) -> Value {
    let steps: Vec<Value> = plan
        .steps
        .iter()
        .map(|step| {
            let edits: Vec<Value> = step
                .edits
                .iter()
                .map(|edit| {
                    let target = edit.change.target;
                    let read = |setting| {
                        if hidden(target, setting, include_sensitive) {
                            Value::Null
                        } else {
                            json!(shown(target, setting))
                        }
                    };
                    let mut entry = json!({
                        "target": target.id,
                        "setting": setting_label(target),
                        "current": read(&edit.before),
                        "new": read(&edit.change.setting),
                        "reversible": target.reversible(),
                    });
                    if [&edit.before, &edit.change.setting]
                        .iter()
                        .any(|setting| hidden(target, setting, include_sensitive))
                    {
                        entry["hidden"] = Value::Bool(true);
                    }
                    entry
                })
                .collect();
            json!({
                "item": step.item,
                "effect": step.effect,
                "after": step.after,
                "partial": is_partial(plan, step.item),
                "edits": edits,
            })
        })
        .collect();
    json!({ "steps": steps, "skipped": plan.skipped })
}

fn write_plan(plan: &Plan, include_sensitive: bool, out: &mut dyn Write) -> Result<(), CliError> {
    let text = i18n::text;
    write_text(out, &text("cli.audit.planHeading"))?;
    if plan.steps.is_empty() {
        write_text(out, &text("cli.audit.nothingToChange"))?;
    } else {
        let mut rows = Vec::new();
        let mut irreversible = Vec::new();
        for step in &plan.steps {
            for edit in &step.edits {
                let target = edit.change.target;
                if !target.reversible() {
                    irreversible.push(format!("{} {}", step.item, target.id));
                }
                rows.push(vec![
                    step.item.to_owned(),
                    target.id.to_owned(),
                    setting_label(target),
                    clip(&words(target, &edit.before, include_sensitive), TITLE_WIDTH),
                    clip(
                        &words(target, &edit.change.setting, include_sensitive),
                        TITLE_WIDTH,
                    ),
                    effect_words(step.effect),
                    text(if target.reversible() {
                        "audit.report.yes"
                    } else {
                        "audit.report.no"
                    }),
                ]);
            }
        }
        let columns = [
            "id",
            "target",
            "setting",
            "previousValue",
            "newValue",
            "effect",
            "reversible",
        ];
        write_table(out, &headers(&columns), &rows)?;
        if !irreversible.is_empty() {
            let settings = irreversible.join(", ");
            write_text(out, &tr!("cli.audit.irreversible", settings = settings))?;
        }
    }
    if plan.skipped.is_empty() {
        return Ok(());
    }
    write_text(out, "")?;
    write_text(out, &text("cli.audit.skippedHeading"))?;
    let rows: Vec<Vec<String>> = plan
        .skipped
        .iter()
        .map(|skipped| {
            let mut notes = Vec::new();
            // The rest of the item is changed.
            if is_partial(plan, &skipped.item) {
                notes.push(text("cli.audit.partly"));
            }
            notes.extend(skipped.error.map(error_words));
            vec![
                skipped.item.clone(),
                skip_words(skipped.reason),
                notes.join(", "),
            ]
        })
        .collect();
    write_table(out, &headers(&["id", "reason", "note"]), &rows)
}

fn compared_json(before: &Report, after: &Report, plan: &Plan) -> Value {
    plan.steps
        .iter()
        .map(|step| {
            let pending = after.findings.iter().any(|finding| {
                finding.id == step.item
                    && matches!(finding.reason, Some("pendingRestart" | "pendingSignIn"))
            });
            json!({
                "item": step.item,
                "before": status_of(before, step.item),
                "after": status_of(after, step.item),
                "pending": pending,
                "partial": is_partial(plan, step.item),
            })
        })
        .collect::<Vec<_>>()
        .into()
}

fn write_results(
    before: &Report,
    after: &Report,
    plan: &Plan,
    results: &[ItemOutcome],
    out: &mut dyn Write,
) -> Result<(), CliError> {
    let text = i18n::text;
    let judged = |report: &Report, item: &str| {
        report
            .findings
            .iter()
            .find(|finding| finding.id == item)
            .map_or_else(String::new, |finding| report::status_text(finding, &text))
    };
    if !plan.steps.is_empty() {
        let rows: Vec<Vec<String>> = plan
            .steps
            .iter()
            .map(|step| {
                let (result, found) = result_of(results, step.item);
                let mut notes: Vec<String> = found
                    .and_then(|found| found.error)
                    .map(error_words)
                    .into_iter()
                    .collect();
                notes.extend(left_out(plan, step.item).map(|skipped| {
                    let reason = skip_words(skipped.reason);
                    format!("{}: {reason}", text("cli.audit.partly"))
                }));
                vec![
                    step.item.to_owned(),
                    outcome_words(result),
                    judged(before, step.item),
                    judged(after, step.item),
                    effect_words(step.effect),
                    notes.join("; "),
                ]
            })
            .collect();
        let columns = [
            "id",
            "outcome",
            "statusBefore",
            "statusAfter",
            "effect",
            "note",
        ];
        write_text(out, "")?;
        write_table(out, &headers(&columns), &rows)?;
    }
    for (key, was, is) in [
        ("audit.status.good", before.summary.good, after.summary.good),
        (
            "audit.status.vulnerable",
            before.summary.vulnerable,
            after.summary.vulnerable,
        ),
    ] {
        write_text(out, &format!("{}: {was} -> {is}", text(key)))?;
    }
    let waits = after
        .findings
        .iter()
        .any(|finding| matches!(finding.reason, Some("pendingRestart" | "pendingSignIn")));
    if waits {
        write_text(out, &text("cli.audit.pending"))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::fs;
    use std::rc::Rc;

    use goodgood_core::{
        audit::{
            Domain, Finding, OsInfo, Profile, Report, SCHEMA, STANDARD, Status, Summary,
            remedy::{
                Change, Error, Kind, Setting, Target,
                apply::{ItemOutcome, Outcome},
                plan::{Edit, Effect, Plan, Selection, Skip, Skipped, Step},
                policy::{Policy, PolicyError},
                store::{Record, Saved, State},
                targets::{self, TARGETS},
            },
            report,
        },
        i18n::{self, Locale},
    };

    use super::{
        Command, Machine, Writer, effect_code, outcome_code, parse, policy_error_code, run,
        skip_code, state_code, verdict,
    };
    use crate::cli::{CliError, ErrorKind};

    const PASSWORD: &str = "hunter2-never-shown";
    const HASH: &str = "0000000000000000000000000000000000000000000000000000000000000000";

    static SECRET: Target = Target {
        id: "test.secret",
        kind: Kind::Secret {
            path: "test",
            name: "secret",
        },
    };
    static FLAG: Target = Target {
        id: "test.flag",
        kind: Kind::Dword {
            path: "test",
            name: "flag",
        },
    };

    const SKIPS: [Skip; 15] = [
        Skip::NotVulnerable,
        Skip::GuidanceOnly,
        Skip::PolicyManaged,
        Skip::PasswordsWouldExpire,
        Skip::NeedsItem,
        Skip::NeedsRestart,
        Skip::UnknownItem,
        Skip::DomainMember,
        Skip::DomainController,
        Skip::DomainUnknown,
        Skip::Cluster,
        Skip::NeedsParameter,
        Skip::ServiceNotAllowed,
        Skip::Unreadable,
        Skip::AlreadySet,
    ];
    const OUTCOMES: [Outcome; 11] = [
        Outcome::Applied,
        Outcome::NotSaved,
        Outcome::ChangedMeanwhile,
        Outcome::Reverted,
        Outcome::Inconsistent,
        Outcome::NotReached,
        Outcome::RolledBack,
        Outcome::PartlyRolledBack,
        Outcome::ChangedByOthers,
        Outcome::Refused,
        Outcome::StillNeeded,
    ];

    type Calls = Rc<RefCell<Vec<&'static str>>>;

    struct Fake {
        calls: Calls,
        /// Returned by one audit after another; the last one stays.
        reports: Vec<Report>,
        plan: Plan,
        policy: Result<Policy, PolicyError>,
        /// Whether the caller has the rights.
        rights: Result<(), Error>,
        /// What applying or undoing answers, or why there is no writer.
        writer: Result<Vec<ItemOutcome>, Error>,
        records: Result<Vec<Record>, Error>,
    }

    impl Machine for Fake {
        fn audit(&mut self, _profile: Option<Profile>) -> Report {
            self.calls.borrow_mut().push("audit");
            if self.reports.len() > 1 {
                self.reports.remove(0)
            } else {
                self.reports[0].clone()
            }
        }

        fn policy(&mut self, _: &[u8], _: &str, _: i64) -> Result<Policy, PolicyError> {
            self.calls.borrow_mut().push("policy");
            self.policy.clone()
        }

        fn plan(&mut self, _: &Report, _: &Selection) -> Plan {
            self.calls.borrow_mut().push("plan");
            self.plan.clone()
        }

        fn authorize(&mut self) -> Result<(), Error> {
            self.calls.borrow_mut().push("authorize");
            self.rights
        }

        fn writer(&mut self) -> Result<Box<dyn Writer>, Error> {
            self.calls.borrow_mut().push("writer");
            let results = self.writer.clone()?;
            Ok(Box::new(FakeWriter(self.calls.clone(), results)))
        }

        fn records(&mut self) -> Result<Vec<Record>, Error> {
            self.records.clone()
        }

        fn now(&self) -> i64 {
            1
        }
    }

    struct FakeWriter(Calls, Vec<ItemOutcome>);

    impl Writer for FakeWriter {
        fn apply(&self, _: &Plan, _: i64) -> Vec<ItemOutcome> {
            self.0.borrow_mut().push("apply");
            self.1.clone()
        }

        fn rollback(&self, _: Option<&[String]>) -> Result<Vec<ItemOutcome>, Error> {
            self.0.borrow_mut().push("rollback");
            Ok(self.1.clone())
        }
    }

    fn report_with(status: Status) -> Report {
        let findings = vec![Finding::new("W-52", status)];
        Report {
            schema: SCHEMA,
            standard: STANDARD,
            profile: Profile::Server,
            os: OsInfo {
                name: "Windows Server".to_owned(),
                build: 26100,
                revision: 1,
                server_core: false,
            },
            domain: Domain::Standalone,
            elevated: true,
            checked_at: 0,
            duration_ms: 1,
            summary: Summary::of(&findings),
            findings,
        }
    }

    /// W-52 as a reader that wrongly hands back the password would plan it.
    fn autologon_plan() -> Plan {
        let edit = |target: &'static Target, before, setting| Edit {
            change: Change { target, setting },
            before,
        };
        Plan {
            steps: vec![Step {
                item: "W-52",
                edits: vec![
                    edit(&FLAG, Setting::Number(1), Setting::Number(0)),
                    edit(
                        &SECRET,
                        Setting::Text(PASSWORD.to_owned()),
                        Setting::Missing,
                    ),
                ],
                effect: Effect::Restart,
                after: None,
            }],
            skipped: Vec::new(),
        }
    }

    fn outcome(result: Outcome) -> ItemOutcome {
        ItemOutcome {
            item: "W-52".to_owned(),
            result,
            effect: Some(Effect::Restart),
            error: None,
        }
    }

    fn fake() -> Fake {
        Fake {
            calls: Calls::default(),
            reports: vec![report_with(Status::Vulnerable), report_with(Status::Good)],
            plan: autologon_plan(),
            policy: Err(PolicyError::HashMismatch),
            rights: Ok(()),
            writer: Ok(vec![outcome(Outcome::Applied)]),
            records: Ok(Vec::new()),
        }
    }

    fn args(list: &[&str]) -> Vec<String> {
        list.iter().map(|arg| (*arg).to_owned()).collect()
    }

    fn command(list: &[&str]) -> Command {
        parse(&args(list), false).expect("a command")
    }

    fn ran(list: &[&str], machine: &mut Fake) -> (Result<(), CliError>, String) {
        crate::catalog::register();
        let mut out = Vec::new();
        let result = run(command(list), machine, &mut out);
        (result, String::from_utf8(out).expect("UTF-8 output"))
    }

    fn kind(result: Result<(), CliError>) -> Option<ErrorKind> {
        result.err().map(|error| error.kind)
    }

    #[test]
    fn nothing_is_changed_without_a_clear_approval() {
        for wrong in [
            &["apply"][..],
            &["apply", "--dry-run"],
            &["apply", "--items", ""],
            &["apply", "--items", "W-10,W-99"],
            &["apply", "--policy", "p.json"],
            &["apply", "--sha256", HASH],
            &["apply", "--automatic", "--sha256", HASH],
            &["apply", "--policy", "p.json", "--sha256", "abc"],
            &[
                "apply",
                "--policy",
                "p.json",
                "--sha256",
                HASH,
                "--automatic",
            ],
            &[
                "apply", "--policy", "p.json", "--sha256", HASH, "--items", "W-10",
            ],
            &["apply", "--automatic", "--dry-run", "--out", "a.html"],
            &["apply", "--automatic", "--dry-run", "--evidence", "e"],
            &["apply", "--automatic", "--overwrite"],
            &["apply", "--automatic", "--expect-plan", "abc"],
            &["apply", "--automatic", "--out", "a.pdf"],
            &["apply", "--automatic", "--out", "a.hwpx"],
            &["apply", "--automatic", "--out", "a.XLSX"],
            &["rollback", "--include-sensitive"],
            &["history", "--expect-plan", HASH],
            &["rollback", "--automatic"],
            &["rollback", "--items"],
            &["history", "--items", "W-10"],
        ] {
            let error = parse(&args(wrong), false).expect_err("usage error");
            assert_eq!(error.kind, ErrorKind::Usage, "{wrong:?}");
        }
        let Command::Apply(request) = command(&["apply", "--items", "w-10, pc-03,W-10"]) else {
            panic!("expected apply");
        };
        assert_eq!(request.items, ["W-10", "PC-03"]);
        assert!(!request.automatic);
        assert_eq!(
            command(&["rollback", "--json"]),
            Command::Rollback {
                items: None,
                json: true
            }
        );
    }

    #[test]
    fn a_dry_run_asks_for_no_rights_and_never_shows_a_secret() {
        for json in [false, true] {
            let mut machine = fake();
            let mut list = vec!["apply", "--items", "W-52", "--dry-run"];
            list.extend(json.then_some("--json"));
            let (result, out) = ran(&list, &mut machine);
            assert!(result.is_ok());
            assert_eq!(*machine.calls.borrow(), ["audit", "plan"]);
            assert!(
                out.contains("test.secret") && !out.contains(PASSWORD),
                "{out}"
            );
        }
    }

    #[test]
    fn without_elevation_nothing_is_applied_or_undone() {
        let refused = Error::new("elevation", 740);
        // A digest that does not match must not hide the missing rights.
        let apply = ["apply", "--items", "W-52", "--expect-plan", HASH];
        for list in [&apply[..], &["rollback"]] {
            let mut machine = fake();
            machine.rights = Err(refused);
            machine.writer = Err(refused);
            let (result, _) = ran(list, &mut machine);
            assert_eq!(
                kind(result),
                Some(ErrorKind::NeedsAdministrator),
                "{list:?}"
            );
            let calls = machine.calls.borrow();
            assert!(!calls.contains(&"apply") && !calls.contains(&"rollback"));
        }
        let mut machine = fake();
        machine.records = Err(Error::new("openStore", 5));
        let (result, _) = ran(&["history"], &mut machine);
        assert_eq!(kind(result), Some(ErrorKind::NeedsAdministrator));
    }

    /// A folder someone else made, whose permissions were widened, or that
    /// another run holds.
    #[test]
    fn a_rejected_store_folder_says_so_and_changes_nothing() {
        const UNSAFE_PATH: u32 = 0x2000_0001;
        const SHARING_VIOLATION: u32 = 32;
        let mut messages = Vec::new();
        for code in [UNSAFE_PATH, 5, SHARING_VIOLATION] {
            for list in [&["apply", "--items", "W-52"][..], &["rollback"]] {
                let mut machine = fake();
                machine.writer = Err(Error::new("store folder", code));
                let (result, _) = ran(list, &mut machine);
                let error = result.expect_err("refused");
                assert_eq!(error.kind, ErrorKind::StoreRejected);
                assert!(error.message.contains(&code.to_string()));
                messages.push(error.message.replace(&code.to_string(), ""));
                let calls = machine.calls.borrow();
                assert!(!calls.contains(&"apply") && !calls.contains(&"rollback"));
            }
        }
        // A folder in use is not one to be deleted.
        assert_eq!(messages[0], messages[2]);
        assert_ne!(messages[0], messages[4]);
    }

    #[test]
    fn a_plan_other_than_the_approved_one_writes_nothing() {
        let mut machine = fake();
        let approved = machine.plan.digest();
        let (result, out) = ran(
            &["apply", "--items", "W-52", "--expect-plan", HASH],
            &mut machine,
        );
        assert_eq!(kind(result), Some(ErrorKind::PlanChanged));
        assert!(out.is_empty(), "{out}");
        // Not even the folder of saved values is made.
        assert_eq!(*machine.calls.borrow(), ["audit", "plan", "authorize"]);

        let mut machine = fake();
        let (result, _) = ran(
            &[
                "apply",
                "--items",
                "W-52",
                "--expect-plan",
                &approved.to_uppercase(),
            ],
            &mut machine,
        );
        assert!(result.is_ok(), "{:?}", result.err());
        assert!(machine.calls.borrow().contains(&"apply"));

        // The dry run gives the value to hand back.
        for json in [false, true] {
            let mut list = vec!["apply", "--items", "W-52", "--dry-run"];
            list.extend(json.then_some("--json"));
            let (result, out) = ran(&list, &mut fake());
            assert!(result.is_ok());
            assert!(out.contains(&approved), "{out}");
        }
    }

    #[test]
    fn having_nothing_to_undo_has_its_own_code() {
        for json in [false, true] {
            let mut machine = fake();
            machine.writer = Ok(Vec::new());
            let mut list = vec!["rollback"];
            list.extend(json.then_some("--json"));
            let (result, out) = ran(&list, &mut machine);
            assert_eq!(kind(result), Some(ErrorKind::NothingToUndo));
            if json {
                let value: serde_json::Value = serde_json::from_str(&out).expect("JSON");
                assert_eq!(value["results"], serde_json::json!([]));
            }
        }
    }

    /// A pipe that closes once something has been changed or undone.
    struct Closing(Calls);

    impl std::io::Write for Closing {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            let calls = self.0.borrow();
            if calls.contains(&"apply") || calls.contains(&"rollback") {
                return Err(std::io::ErrorKind::BrokenPipe.into());
            }
            Ok(bytes.len())
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn a_closed_pipe_does_not_hide_what_happened() {
        crate::catalog::register();
        for (left, expected) in [
            (Outcome::Inconsistent, ErrorKind::NeedsAttention),
            (Outcome::Reverted, ErrorKind::Incomplete),
            // Only then is the output what failed.
            (Outcome::Applied, ErrorKind::Runtime),
        ] {
            for list in [
                &["apply", "--items", "W-52"][..],
                &["apply", "--items", "W-52", "--json"],
                &["rollback"],
                &["rollback", "--json"],
            ] {
                // Undoing answers with what was undone, not with what was applied.
                let left = match (left, list[0]) {
                    (Outcome::Applied, "rollback") => Outcome::RolledBack,
                    _ => left,
                };
                let mut machine = fake();
                machine.writer = Ok(vec![outcome(left)]);
                let mut out = Closing(machine.calls.clone());
                let result = run(command(list), &mut machine, &mut out);
                assert_eq!(kind(result), Some(expected), "{left:?} {list:?}");
            }
        }
    }

    #[test]
    fn a_time_server_is_shown_only_when_asked_for() {
        const OLD: &str = "ntp.old.corp.example";
        const NEW: &str = "ntp.new.corp.example";
        let target = targets::find("time.ntpServer").expect("the target");
        let machine = || {
            let mut machine = fake();
            machine.plan.steps[0].edits = vec![Edit {
                change: Change {
                    target,
                    setting: Setting::Text(NEW.to_owned()),
                },
                before: Setting::Text(OLD.to_owned()),
            }];
            machine.records = Ok(vec![Record {
                schema: 1,
                sequence: 1,
                item: "W-41".to_owned(),
                at: 0,
                state: State::Applied,
                values: vec![Saved {
                    target: target.id.to_owned(),
                    before: Setting::Text(OLD.to_owned()),
                    after: Setting::Text(NEW.to_owned()),
                }],
            }]);
            machine
        };
        let folder =
            std::env::temp_dir().join(format!("goodgood-remedy-hidden-{}", std::process::id()));
        fs::create_dir_all(&folder).unwrap();
        for asked in [false, true] {
            let mut written = Vec::new();
            for list in [
                &["apply", "--items", "W-52", "--dry-run"][..],
                &["apply", "--items", "W-52", "--dry-run", "--json"],
                &["apply", "--items", "W-52"],
                &["apply", "--items", "W-52", "--json"],
                &["history"],
                &["history", "--json"],
            ] {
                let mut list = list.to_vec();
                list.extend(asked.then_some("--include-sensitive"));
                let (_, out) = ran(&list, &mut machine());
                written.push((list.join(" "), out));
            }
            for name in ["after.json", "after.csv", "after.html"] {
                let path = folder.join(format!("{asked}-{name}"));
                let path_text = path.to_str().unwrap().to_owned();
                let mut list = vec!["apply", "--items", "W-52", "--out", &path_text];
                list.extend(asked.then_some("--include-sensitive"));
                let _ = ran(&list, &mut machine());
                written.push((name.to_owned(), fs::read_to_string(&path).unwrap()));
            }
            for (what, out) in written {
                for server in [OLD, NEW] {
                    assert_eq!(out.contains(server), asked, "{what}: {out}");
                }
            }
        }
        fs::remove_dir_all(&folder).unwrap();
    }

    /// W-18 and W-42 can have one setting changed and another left alone.
    #[test]
    fn an_item_only_partly_changed_is_marked() {
        for json in [false, true] {
            let mut machine = fake();
            machine.plan.skipped.push(Skipped {
                item: "W-52".to_owned(),
                reason: Skip::PolicyManaged,
                error: None,
            });
            let mut list = vec!["apply", "--items", "W-52"];
            list.extend(json.then_some("--json"));
            let (result, out) = ran(&list, &mut machine);
            assert_eq!(kind(result), Some(ErrorKind::Incomplete));
            if json {
                let value: serde_json::Value = serde_json::from_str(&out).expect("JSON");
                assert_eq!(value["plan"]["steps"][0]["partial"], true);
                assert_eq!(value["items"][0]["partial"], true);
            } else {
                let partly = i18n::text("cli.audit.partly");
                // Once where the plan leaves it, once beside the result.
                assert_eq!(out.matches(&partly).count(), 2, "{out}");
            }
        }
    }

    #[test]
    fn what_waits_for_a_sign_in_is_not_reported_good() {
        let folder =
            std::env::temp_dir().join(format!("goodgood-remedy-cli-{}", std::process::id()));
        fs::create_dir_all(&folder).unwrap();
        let path = folder.join("after.json");
        let path_text = path.to_str().unwrap().to_owned();
        let mut machine = fake();
        let mut applied = outcome(Outcome::Applied);
        applied.effect = Some(Effect::NextSignIn);
        machine.writer = Ok(vec![applied]);
        let (result, out) = ran(
            &["apply", "--items", "W-52", "--out", &path_text],
            &mut machine,
        );
        assert!(result.is_ok(), "{:?}", result.err());
        let saved: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(saved["summary"]["good"], 0);
        assert_eq!(saved["findings"][0]["reason"], "pendingSignIn");
        assert_eq!(saved["history"][0]["statusBefore"], "vulnerable");
        assert_eq!(saved["history"].as_array().map(Vec::len), Some(2));
        assert!(!saved.to_string().contains(PASSWORD) && !out.contains(PASSWORD));
        // A report that exists is refused before anything runs.
        let mut machine = fake();
        let (result, _) = ran(
            &["apply", "--items", "W-52", "--out", &path_text],
            &mut machine,
        );
        assert_eq!(kind(result), Some(ErrorKind::Runtime));
        assert!(machine.calls.borrow().is_empty());
        fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn evidence_compares_the_check_before_with_the_one_after() {
        let root =
            std::env::temp_dir().join(format!("goodgood-remedy-evidence-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        let folder = root.join("evidence");
        let text = folder.to_str().unwrap().to_owned();
        let list = ["apply", "--items", "W-52", "--evidence", &text, "--json"];
        let mut machine = fake();
        machine.reports = vec![report_with(Status::Vulnerable), report_with(Status::Good)];
        let (result, out) = ran(&list, &mut machine);
        assert!(result.is_ok(), "{:?}", result.err());
        let out: serde_json::Value = serde_json::from_str(&out).expect("JSON");
        assert!(
            out["evidence"]["files"]
                .as_u64()
                .is_some_and(|files| files > 5)
        );
        let sheet = fs::read_to_string(folder.join("evidence.csv")).unwrap();
        assert!(sheet.contains(&i18n::text("audit.evidence.change.fixed")));
        assert!(!sheet.contains(PASSWORD));

        assert!(folder.join("before.json").exists());

        // A folder in use, one whose parent is missing and a report that would
        // go into it are refused before anything runs.
        let missing = root.join("missing").join("evidence");
        let missing = missing.to_str().unwrap();
        let empty = root.join("empty");
        fs::create_dir(&empty).unwrap();
        let inside = empty.join("after.html");
        let (empty, inside) = (empty.to_str().unwrap(), inside.to_str().unwrap());
        for (list, expected) in [
            (&list[..], ErrorKind::Runtime),
            (
                &["apply", "--items", "W-52", "--evidence", missing],
                ErrorKind::Runtime,
            ),
            (
                &[
                    "apply",
                    "--items",
                    "W-52",
                    "--evidence",
                    empty,
                    "--out",
                    inside,
                ],
                ErrorKind::Usage,
            ),
        ] {
            let mut machine = fake();
            let (result, _) = ran(list, &mut machine);
            assert_eq!(kind(result), Some(expected), "{list:?}");
            assert!(machine.calls.borrow().is_empty());
        }
        fs::remove_dir_all(&root).unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn a_report_path_inside_the_evidence_folder_is_compared_without_case() {
        use super::inside;
        use std::path::Path;
        for (out, folder, expected) in [
            (r"C:\report\e\after.html", r"C:\report\E", true),
            (r"C:\report\E\after.html", r"c:\report\e", true),
            (r"C:\report\E", r"c:\report\e", true),
            (r"C:\report\elsewhere\after.html", r"C:\report\E", false),
            (r"C:\report\EE\after.html", r"C:\report\E", false),
        ] {
            assert_eq!(
                inside(Path::new(out), Path::new(folder)),
                expected,
                "{out} in {folder}"
            );
        }
    }

    #[test]
    fn a_refused_policy_changes_nothing() {
        let path = std::env::temp_dir().join(format!(
            "goodgood-remedy-policy-{}.json",
            std::process::id()
        ));
        let path_text = path.to_str().unwrap().to_owned();
        let list = ["apply", "--policy", &path_text, "--sha256", HASH];

        let mut machine = fake();
        let (result, _) = ran(&list, &mut machine);
        assert_eq!(kind(result), Some(ErrorKind::Runtime));
        assert!(machine.calls.borrow().is_empty());

        fs::write(&path, "{}").unwrap();
        let mut machine = fake();
        let (result, _) = ran(&list, &mut machine);
        assert_eq!(kind(result), Some(ErrorKind::Runtime));
        assert_eq!(*machine.calls.borrow(), ["policy"]);

        // Approved for PCs, run on a server.
        let mut machine = fake();
        machine.policy = Ok(Policy {
            profile: Profile::Pc,
            selection: Selection::default(),
            expires: i64::MAX,
        });
        let (result, _) = ran(&list, &mut machine);
        assert_eq!(kind(result), Some(ErrorKind::Runtime));
        assert_eq!(*machine.calls.borrow(), ["policy", "audit"]);
        fs::remove_file(&path).unwrap();
    }

    #[test]
    fn the_exit_code_tells_what_was_left_undone() {
        let judged = |results: &[ItemOutcome], skipped: &[Skipped]| {
            kind(verdict(&["W-52"], results, skipped))
        };
        let skip = |reason| Skipped {
            item: "W-10".to_owned(),
            reason,
            error: None,
        };
        let applied = [outcome(Outcome::Applied)];
        // Only an item that needed nothing is done without being changed.
        for reason in SKIPS {
            let done = matches!(reason, Skip::NotVulnerable | Skip::AlreadySet);
            assert_eq!(
                judged(&applied, &[skip(reason)]),
                (!done).then_some(ErrorKind::Incomplete),
                "{reason:?}"
            );
        }
        for left in OUTCOMES {
            let expected = match left {
                Outcome::Applied | Outcome::RolledBack => None,
                Outcome::Inconsistent => Some(ErrorKind::NeedsAttention),
                _ => Some(ErrorKind::Incomplete),
            };
            assert_eq!(judged(&[outcome(left)], &[]), expected, "{left:?}");
        }
        // A planned step the apply did not answer for.
        assert_eq!(judged(&[], &[]), Some(ErrorKind::Incomplete));
        assert_eq!(
            judged(
                &[outcome(Outcome::Reverted), outcome(Outcome::Inconsistent)],
                &[]
            ),
            Some(ErrorKind::NeedsAttention)
        );
    }

    #[test]
    fn every_word_a_remedy_shows_is_in_every_catalog() {
        crate::catalog::register();
        let effects = [Effect::Now, Effect::NextSignIn, Effect::Restart];
        let errors = [
            PolicyError::TooLarge,
            PolicyError::Malformed,
            PolicyError::UnsupportedVersion,
            PolicyError::Expired,
            PolicyError::UnknownItem,
            PolicyError::HashMismatch,
        ];
        let states = [
            State::Started,
            State::Applied,
            State::Reverted,
            State::RolledBack,
        ];
        let mut keys: Vec<String> = Vec::new();
        keys.extend(SKIPS.map(|skip| format!("audit.skip.{}", skip_code(skip))));
        keys.extend(OUTCOMES.map(|outcome| format!("audit.outcome.{}", outcome_code(outcome))));
        keys.extend(effects.map(|effect| format!("audit.effect.{}", effect_code(effect))));
        keys.extend(errors.map(|error| format!("audit.policyError.{}", policy_error_code(error))));
        keys.extend(states.map(|state| format!("cli.audit.state.{}", state_code(state))));
        keys.extend(TARGETS.iter().map(|target| report::target_key(target.id)));
        keys.extend(
            [
                "changes",
                "effect",
                "id",
                "newValue",
                "note",
                "outcome",
                "previousValue",
                "reason",
                "reversible",
                "sequence",
                "setting",
                "state",
                "statusAfter",
                "statusBefore",
                "target",
                "time",
            ]
            .map(|column| format!("audit.report.column.{column}")),
        );
        keys.extend(
            [
                "audit.report.history",
                "audit.report.partlyRemedied",
                "audit.reason.pendingRestart",
                "audit.reason.pendingSignIn",
                "cli.audit.absent",
                "cli.audit.approvalRequired",
                "cli.audit.auditing.both",
                "cli.audit.auditing.failure",
                "cli.audit.auditing.none",
                "cli.audit.auditing.success",
                "cli.audit.dryRun",
                "cli.audit.dryRunNoReport",
                "cli.audit.failed",
                "cli.audit.incomplete",
                "cli.audit.irreversible",
                "cli.audit.needsAdministrator",
                "cli.audit.needsAttention",
                "cli.audit.nothingToChange",
                "cli.audit.nothingToUndo",
                "cli.audit.overwriteNeedsOut",
                "cli.audit.partly",
                "cli.audit.pending",
                "cli.audit.planChanged",
                "cli.audit.planDigest",
                "cli.audit.planHeading",
                "cli.audit.policyExclusive",
                "cli.audit.policyNeedsHash",
                "cli.audit.policyRefused",
                "cli.audit.policyUnreadable",
                "cli.audit.present",
                "cli.audit.profileMismatch",
                "cli.audit.remedyUsage",
                "cli.audit.skippedHeading",
                "cli.audit.storeBusy",
                "cli.audit.storeRejected",
                "cli.audit.unlimited",
            ]
            .map(str::to_owned),
        );
        for locale in [
            Locale::KoKr,
            Locale::EnUs,
            Locale::EsEs,
            Locale::DeDe,
            Locale::JaJp,
            Locale::FrFr,
            Locale::RuRu,
        ] {
            let missing: Vec<&String> = keys
                .iter()
                .filter(|key| i18n::text_in(locale, key) == **key)
                .collect();
            assert!(missing.is_empty(), "{locale:?}: {missing:?}");
        }
    }
}
