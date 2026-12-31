//! The host side of the audit page's saved report folder: the reports of this
//! run, the native dialogs and the call into `goodgood_core::audit::evidence`.
//! The folder holds every report format, both text and documents, with the
//! same pictures. The reports and the photographed windows stay in memory;
//! nothing of them is logged.

use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use goodgood_core::{
    audit::{
        Report,
        evidence::{
            self, Attachment, Earlier, MAX_ATTACHMENTS, Mark, MarkStyle, Refusal, Request, all,
        },
        report::Options,
        screens::{self, Miss, Progress, Shot},
    },
    i18n, tr,
};
use serde::{Deserialize, Serialize};

/// What is kept of the checks since the page was turned on.
struct Kept {
    /// Moves on with `forget`, so a check that ends afterwards is not kept.
    generation: u64,
    first: Option<Arc<Report>>,
    last: Option<Arc<Report>>,
    /// The folder written last: the only one the page can ask to open.
    saved: Option<PathBuf>,
    /// The windows photographed for the last report, by number.
    shots: Vec<(u64, Arc<Shot>)>,
    /// Never given twice, so that a number of an earlier run finds nothing.
    next_shot: u64,
    capture: Option<Arc<Progress>>,
}

impl Kept {
    const fn new() -> Self {
        Self {
            generation: 0,
            first: None,
            last: None,
            saved: None,
            shots: Vec::new(),
            next_shot: 0,
            capture: None,
        }
    }

    /// By the time of the check, not of its end: two checks can overlap.
    fn keep(&mut self, generation: u64, report: Report) {
        if generation != self.generation {
            return;
        }
        let report = Arc::new(report);
        if self
            .first
            .as_ref()
            .is_none_or(|first| report.checked_at < first.checked_at)
        {
            self.first = Some(report.clone());
        }
        if self
            .last
            .as_ref()
            .is_none_or(|last| report.checked_at >= last.checked_at)
        {
            self.last = Some(report);
            // They show what an earlier check found.
            self.shots.clear();
        }
    }

    /// The pictures of the report checked at `checked_at`, in place of those
    /// before. None when it is no longer the last.
    fn keep_shots(
        &mut self,
        generation: u64,
        checked_at: i64,
        shots: Vec<Shot>,
    ) -> Option<Vec<Photograph>> {
        let last = self.last.as_ref().map(|report| report.checked_at);
        if generation != self.generation || last != Some(checked_at) {
            return None;
        }
        self.shots.clear();
        for shot in shots {
            self.shots.push((self.next_shot, Arc::new(shot)));
            self.next_shot += 1;
        }
        Some(
            self.shots
                .iter()
                .map(|(id, shot)| Photograph {
                    id: *id,
                    item: shot.item,
                    label: shot.label,
                    names: shot.names,
                    partial: shot.partial,
                })
                .collect(),
        )
    }

    fn forget(&mut self) {
        if let Some(capture) = &self.capture {
            capture.stop();
        }
        *self = Self {
            generation: self.generation + 1,
            next_shot: self.next_shot,
            ..Self::new()
        };
    }
}

static KEPT: Mutex<Kept> = Mutex::new(Kept::new());

fn kept() -> MutexGuard<'static, Kept> {
    KEPT.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Read before a check starts and handed to `keep` when it ends.
pub(super) fn generation() -> u64 {
    kept().generation
}

pub(super) fn keep(generation: u64, report: &Report) {
    kept().keep(generation, report.clone());
}

pub(super) fn forget() {
    kept().forget();
}

pub(super) fn saved_folder() -> Option<PathBuf> {
    kept().saved.clone()
}

/// The report kept for the check at `checked_at`, when it is still the last.
/// Report files and printing save only what the page showed.
pub(super) fn report_at(checked_at: i64) -> Option<Arc<Report>> {
    kept()
        .last
        .clone()
        .filter(|report| report.checked_at == checked_at)
}

// ---- the windows of Windows ---------------------------------------------------

#[derive(Debug, Serialize)]
pub struct Photograph {
    id: u64,
    item: &'static str,
    label: &'static str,
    /// Shows names of accounts or shares.
    names: bool,
    /// Shows a part of a longer list.
    partial: bool,
}

#[derive(Debug, Serialize)]
pub struct Missed {
    items: Vec<&'static str>,
    reason: String,
}

#[derive(Debug, Serialize)]
pub struct Captured {
    shots: Vec<Photograph>,
    /// Together by reason.
    missed: Vec<Missed>,
}

/// Opens the windows of the last report's items one after another. Takes
/// minutes. None when the report was replaced or dropped meanwhile.
pub(super) fn capture(checked_at: i64) -> Option<Captured> {
    let progress = Arc::new(Progress::new());
    let (generation, report) = {
        let mut kept = kept();
        let report = kept
            .last
            .clone()
            .filter(|report| report.checked_at == checked_at)?;
        if kept.capture.is_some() {
            return None;
        }
        kept.capture = Some(progress.clone());
        (kept.generation, report)
    };
    let items: Vec<&str> = report.findings.iter().map(|finding| finding.id).collect();
    // Also those with names: the page saves them only with the original values.
    let taken = screens::take(&items, true, &progress);
    log::info!(
        "audit windows photographed; taken={}; missed={}",
        taken.shots.len(),
        taken.missed.len()
    );
    let mut kept = kept();
    if kept
        .capture
        .as_ref()
        .is_some_and(|running| Arc::ptr_eq(running, &progress))
    {
        kept.capture = None;
    }
    let shots = kept.keep_shots(generation, checked_at, taken.shots)?;
    Some(Captured {
        shots,
        missed: by_reason(taken.missed),
    })
}

fn by_reason(missed: Vec<(&'static str, Miss)>) -> Vec<Missed> {
    let mut reasons: Vec<(Miss, Vec<&'static str>)> = Vec::new();
    for (item, miss) in missed {
        match reasons.iter_mut().find(|(reason, _)| *reason == miss) {
            Some((_, items)) => items.push(item),
            None => reasons.push((miss, vec![item])),
        }
    }
    reasons
        .into_iter()
        .map(|(miss, items)| Missed {
            items,
            reason: miss.text(&i18n::text),
        })
        .collect()
}

pub(super) fn stop_capture() {
    if let Some(capture) = &kept().capture {
        capture.stop();
    }
}

/// Windows done and to do, while they are photographed.
pub(crate) fn capture_progress() -> Option<(usize, usize)> {
    kept().capture.as_ref().map(|capture| capture.at())
}

/// One picture, for the page to show as it will be saved.
pub(crate) fn view(id: u64, mark: Option<MarkStyle>, asset_id: &str) -> Option<Vec<u8>> {
    let shot = {
        let kept = kept();
        let (_, shot) = kept.shots.iter().find(|(other, _)| *other == id)?;
        shot.clone()
    };
    let Some(mark) = mark.and_then(Mark::here) else {
        return Some(shot.png().to_vec());
    };
    let taken_at = crate::cli::local_time(shot.taken_at);
    let asset = Some(asset_id.trim()).filter(|id| !id.is_empty());
    Attachment::of(Shot::clone(&shot), taken_at)
        .marked(&mark, asset, &i18n::text)
        .map(|one| one.png().to_vec())
}

// ---- screenshots -------------------------------------------------------------

/// A file that is not taken: its name, for the page only, and why.
#[derive(Debug, Serialize)]
pub struct Unusable {
    name: String,
    reason: String,
}

#[derive(Debug, Serialize)]
pub struct Picked {
    item: String,
    paths: Vec<String>,
    refused: Vec<Unusable>,
}

/// None when the dialog is cancelled.
pub(super) fn pick(app: &crate::native_runtime::Host, item: String) -> Option<Picked> {
    let mut dialog = rfd::FileDialog::new()
        .set_title(tr!("auditPage.evidence.pickTitle"))
        .add_filter(tr!("auditPage.evidence.pngFilter"), &["png"]);
    if let Some(owner) = app.dialog_owner() {
        dialog = dialog.set_parent(&owner);
    }
    let files = dialog.pick_files()?;
    Some(inspect(item, files))
}

/// Each file is read at once, so that a refusal shows while it can be mended.
/// It is read again when the folder is written.
fn inspect(item: String, files: Vec<PathBuf>) -> Picked {
    let mut picked = Picked {
        item,
        paths: Vec::new(),
        refused: Vec::new(),
    };
    let too_many = files.len() > MAX_ATTACHMENTS;
    for file in files {
        let taken = if too_many {
            Err(Refusal::TooMany)
        } else {
            Attachment::read(&picked.item, &file).map(|_| ())
        };
        match taken {
            Ok(()) => picked.paths.push(file.to_string_lossy().into_owned()),
            Err(refusal) => picked.refused.push(Unusable {
                name: file
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .into_owned(),
                reason: refusal.text(&i18n::text),
            }),
        }
    }
    picked
}

// ---- the folder --------------------------------------------------------------

/// What the earlier side of the comparison is taken from.
#[derive(Debug, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum Before {
    None,
    /// The first check since the page was turned on.
    First,
    /// A JSON report saved before.
    File {
        path: String,
    },
}

/// A chosen file, or a photographed window by its number.
#[derive(Debug, Deserialize)]
#[serde(untagged)]
pub enum Attach {
    File { item: String, path: String },
    Shot { shot: u64 },
}

#[derive(Debug, Serialize)]
#[serde(tag = "state", rename_all = "camelCase")]
pub enum Outcome {
    Cancelled,
    Saved {
        path: String,
        files: usize,
        sha256: String,
        sensitive: bool,
        formats: Vec<FormatSaved>,
    },
    /// Nothing was written. `item` is that of a refused screenshot, `before`
    /// marks a refused earlier report.
    Refused {
        reason: String,
        item: Option<String>,
        before: bool,
    },
    Failed {
        error: String,
    },
}

pub(super) struct Input {
    pub asset_id: Option<String>,
    pub before: Before,
    pub attachments: Vec<Attach>,
    pub sensitive: bool,
    pub logs: bool,
    pub mark: Option<MarkStyle>,
    /// Of the report the page shows.
    pub checked_at: i64,
    /// Exception reasons written on the page, by item.
    pub exceptions: std::collections::BTreeMap<String, String>,
    /// The folder chosen in the summary step, and the subfolder name to use.
    pub parent: Option<String>,
    pub folder: Option<String>,
}

/// The folder chosen for the summary step: where it goes and the default name.
#[derive(Debug, Serialize)]
pub struct FolderChoice {
    parent: String,
    name: String,
}

/// Everything read and judged, before a folder is asked for.
struct Prepared {
    report: Arc<Report>,
    before: Option<Earlier>,
    attachments: Vec<Attachment>,
    options: Options,
    logs: bool,
    mark: Option<Mark>,
}

fn refused(reason: String) -> Outcome {
    Outcome::Refused {
        reason,
        item: None,
        before: false,
    }
}

fn stale() -> Outcome {
    refused(tr!("auditPage.evidence.stale"))
}

fn prepare(
    first: Option<Arc<Report>>,
    last: Option<Arc<Report>>,
    shots: &[(u64, Arc<Shot>)],
    input: Input,
) -> Result<Prepared, Outcome> {
    // Only what the page shows is saved.
    let report = last
        .filter(|report| report.checked_at == input.checked_at)
        .ok_or_else(stale)?;
    let asset_id = input
        .asset_id
        .map(|id| id.trim().to_owned())
        .filter(|id| !id.is_empty());
    if input.attachments.len() > MAX_ATTACHMENTS {
        return Err(refused(Refusal::TooMany.text(&i18n::text)));
    }
    let mut attachments = Vec::with_capacity(input.attachments.len());
    for one in input.attachments {
        match one {
            Attach::File { item, path } => match Attachment::read(&item, Path::new(&path)) {
                Ok(attachment) => attachments.push(attachment),
                Err(refusal) => {
                    return Err(Outcome::Refused {
                        reason: refusal.text(&i18n::text),
                        item: Some(item),
                        before: false,
                    });
                }
            },
            Attach::Shot { shot } => {
                let (_, shot) = shots.iter().find(|(id, _)| *id == shot).ok_or_else(stale)?;
                // The page does not send these; names never leave by mistake.
                if shot.names && !input.sensitive {
                    continue;
                }
                let taken_at = crate::cli::local_time(shot.taken_at);
                attachments.push(Attachment::of(Shot::clone(shot), taken_at));
            }
        }
    }
    evidence::check(&report, &attachments).map_err(|refusal| refused(refusal.text(&i18n::text)))?;
    let before = match input.before {
        Before::None => None,
        Before::First => {
            let first = first
                .filter(|first| first.checked_at < report.checked_at)
                .ok_or_else(stale)?;
            Some(Earlier::of(&first))
        }
        Before::File { path } => Some(
            Earlier::read(Path::new(&path), &report, asset_id.as_deref()).map_err(|refusal| {
                Outcome::Refused {
                    reason: refusal.text(&i18n::text),
                    item: None,
                    before: true,
                }
            })?,
        ),
    };
    let options = Options {
        include_sensitive: input.sensitive,
        asset_id,
        checked_at: crate::cli::local_time(report.checked_at),
        exceptions: input.exceptions,
    };
    Ok(Prepared {
        report,
        before,
        attachments,
        options,
        logs: input.logs,
        mark: input.mark.and_then(Mark::here),
    })
}

/// The screenshots chosen on the page as a report file or a printout shows
/// them: files read now, photographed windows of the checked report. Names in
/// a photograph need the original values, like the evidence folder.
pub(super) fn report_attachments(
    report: &Report,
    checked_at: i64,
    list: &[Attach],
    sensitive: bool,
) -> Result<Vec<Attachment>, String> {
    let kept = kept();
    pick_report_attachments(
        kept.last.as_ref().map(|last| last.checked_at),
        &kept.shots,
        report,
        checked_at,
        list,
        sensitive,
    )
}

/// Takes the chosen screens for a report file or a printout of the check at
/// `checked_at` from the photographed windows of the last check.
fn pick_report_attachments(
    last_checked: Option<i64>,
    shots: &[(u64, Arc<Shot>)],
    report: &Report,
    checked_at: i64,
    list: &[Attach],
    sensitive: bool,
) -> Result<Vec<Attachment>, String> {
    if list.len() > MAX_ATTACHMENTS {
        return Err(Refusal::TooMany.text(&i18n::text));
    }
    let stale = list.iter().any(|one| matches!(one, Attach::Shot { .. }))
        && last_checked != Some(checked_at);
    if stale {
        return Err(tr!("auditPage.evidence.stale"));
    }
    let mut attachments = Vec::with_capacity(list.len());
    for one in list {
        match one {
            Attach::File { item, path } => {
                let attachment = Attachment::read(item, Path::new(path))
                    .map_err(|refusal| refusal.text(&i18n::text))?;
                attachments.push(attachment);
            }
            Attach::Shot { shot } => {
                let (_, shot) = shots
                    .iter()
                    .find(|(id, _)| id == shot)
                    .ok_or_else(|| tr!("auditPage.evidence.stale"))?;
                if shot.names && !sensitive {
                    continue;
                }
                let taken_at = crate::cli::local_time(shot.taken_at);
                attachments.push(Attachment::of(Shot::clone(shot), taken_at));
            }
        }
    }
    evidence::check(report, &attachments).map_err(|refusal| refusal.text(&i18n::text))?;
    Ok(attachments)
}

/// A new folder each time; the name says when and nothing about the computer.
fn folder_name(at: time::OffsetDateTime) -> String {
    format!(
        "GoodGood-KISA-{:04}{:02}{:02}-{:02}{:02}{:02}",
        at.year(),
        u8::from(at.month()),
        at.day(),
        at.hour(),
        at.minute(),
        at.second()
    )
}

fn local_now() -> time::OffsetDateTime {
    let now = time::OffsetDateTime::now_utc();
    now.to_offset(time::UtcOffset::local_offset_at(now).unwrap_or(time::UtcOffset::UTC))
}

/// The subfolder name the page may change: one name, not a path.
fn valid_folder_name(name: &str) -> bool {
    !name.trim().is_empty()
        && name.trim() == name
        && name != "."
        && name != ".."
        && !name.ends_with('.')
        && !name.chars().any(|c| {
            c.is_control() || matches!(c, '/' | '\\' | ':' | '<' | '>' | '"' | '|' | '?' | '*')
        })
}

/// Asks for the folder the summary step shows before anything is written.
pub(super) fn pick_folder(app: &crate::native_runtime::Host) -> Option<FolderChoice> {
    let mut dialog = rfd::FileDialog::new().set_title(tr!("auditPage.report.folderTitle"));
    if let Some(owner) = app.dialog_owner() {
        dialog = dialog.set_parent(&owner);
    }
    let parent = dialog.pick_folder()?;
    Some(FolderChoice {
        parent: parent.display().to_string(),
        name: folder_name(local_now()),
    })
}

fn write(
    folder: &Path,
    prepared: &Prepared,
    tables: &[evidence::Table],
    font: goodgood_document::Font,
) -> std::io::Result<Written> {
    let before = prepared.before.as_ref();
    let request = Request {
        report: &prepared.report,
        before,
        before_checked_at: before.and_then(|before| crate::cli::local_time(before.checked_at)),
        attachments: &prepared.attachments,
        // The record of remedies is for administrators to read.
        history: &[],
        options: &prepared.options,
        mark: prepared.mark.as_ref(),
        tables,
    };
    let mut formats = Vec::with_capacity(6);
    let saved = evidence::save_reports(folder, &request, &i18n::text, |pictures| {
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
                &prepared.report,
                &i18n::text,
                &prepared.options,
                &[],
                pictures,
                font,
            )
            .map_err(|error| std::io::Error::other(error.to_string()))?;
            formats.push(FormatSaved {
                format: format.extension(),
                size: output.bytes.len(),
                missing_glyphs: output.missing_glyphs,
            });
            files.push(evidence::ReportFile {
                name: format!("report.{}", format.extension()),
                contents: output.bytes,
            });
        }
        Ok(files)
    })?;
    Ok(Written { saved, formats })
}

/// One report format as written, for the result banner.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FormatSaved {
    format: &'static str,
    size: usize,
    missing_glyphs: usize,
}

/// The saved folder's counts and each report format's size and glyph gaps.
struct Written {
    saved: evidence::Saved,
    formats: Vec<FormatSaved>,
}

/// The file of `format` in the saved folder, when it is one the page can open.
fn report_file_name(format: &str) -> Option<&'static str> {
    match format {
        "html" => Some("report.html"),
        "pdf" => Some("report.pdf"),
        "hwpx" => Some("report.hwpx"),
        _ => None,
    }
}

/// The saved report file of `format`, ready to open.
pub(super) fn saved_report(format: &str) -> Option<PathBuf> {
    let folder = saved_folder()?;
    let file = folder.join(report_file_name(format)?);
    file.is_file().then_some(file)
}

/// Validates everything, asks for a folder and writes a new one inside it.
pub(super) fn save(app: &crate::native_runtime::Host, mut input: Input) -> Outcome {
    let (generation, first, last, shots) = {
        let kept = kept();
        (
            kept.generation,
            kept.first.clone(),
            kept.last.clone(),
            kept.shots.clone(),
        )
    };
    let parent = input.parent.take();
    let chosen_name = input.folder.take();
    let prepared = match prepare(first, last, &shots, input) {
        Ok(prepared) => prepared,
        Err(outcome) => return outcome,
    };
    let folder = match (parent, chosen_name) {
        (Some(parent), Some(name)) => {
            if !valid_folder_name(&name) {
                return refused(tr!("auditPage.evidence.folderInvalid"));
            }
            PathBuf::from(parent).join(name)
        }
        _ => {
            let mut dialog = rfd::FileDialog::new().set_title(tr!("auditPage.report.folderTitle"));
            if let Some(owner) = app.dialog_owner() {
                dialog = dialog.set_parent(&owner);
            }
            let Some(parent) = dialog.pick_folder() else {
                return Outcome::Cancelled;
            };
            // The page was turned off while the dialog was open.
            if self::generation() != generation {
                return Outcome::Cancelled;
            }
            parent.join(folder_name(local_now()))
        }
    };
    let now = local_now();
    let tables = if prepared.logs {
        let cancel = AtomicBool::new(false);
        let to = (now.unix_timestamp_nanos() / 1_000_000) as i64;
        all(&prepared.report, to, &cancel)
    } else {
        Vec::new()
    };
    let font = super::report::font_from_preferences(app);
    match write(&folder, &prepared, &tables, font) {
        Ok(written) => {
            let missing_glyphs: usize = written
                .formats
                .iter()
                .map(|format| format.missing_glyphs)
                .sum();
            log::info!(
                "audit evidence saved; files={}; missing_glyphs={}",
                written.saved.files,
                missing_glyphs
            );
            let mut kept = kept();
            if kept.generation == generation {
                kept.saved = Some(folder.clone());
            }
            Outcome::Saved {
                path: folder.display().to_string(),
                files: written.saved.files,
                sha256: written.saved.sha256,
                sensitive: prepared.options.include_sensitive,
                formats: written.formats,
            }
        }
        Err(error) => {
            // The code only: the path could name a person.
            log::warn!(
                "audit evidence not written; kind={:?}; os={:?}",
                error.kind(),
                error.raw_os_error()
            );
            Outcome::Failed {
                error: error.to_string(),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    // Named imports, as the other host tests.
    use std::sync::Arc;

    use goodgood_core::audit::{
        Domain, Finding, OsInfo, Profile, Report, SCHEMA, STANDARD, Status, Summary,
        screens::{Miss, Shot},
    };

    use super::{
        Attach, Before, Input, Kept, Options, Outcome, Prepared, by_reason, folder_name,
        pick_report_attachments, prepare, report_file_name, valid_folder_name, write,
    };

    fn report(checked_at: i64) -> Report {
        let findings = vec![Finding::new("PC-02", Status::Good)];
        Report {
            schema: SCHEMA,
            standard: STANDARD,
            profile: Profile::Pc,
            os: OsInfo {
                name: String::new(),
                build: 0,
                revision: 0,
                server_core: false,
            },
            domain: Domain::Standalone,
            elevated: false,
            checked_at,
            duration_ms: 0,
            summary: Summary::of(&findings),
            findings,
        }
    }

    fn times(kept: &Kept) -> (Option<i64>, Option<i64>) {
        (
            kept.first.as_ref().map(|report| report.checked_at),
            kept.last.as_ref().map(|report| report.checked_at),
        )
    }

    #[test]
    fn the_earliest_and_the_latest_check_are_kept_whatever_order_they_end_in() {
        let mut kept = Kept::new();
        kept.keep(0, report(20));
        assert_eq!(times(&kept), (Some(20), Some(20)));
        kept.keep(0, report(30));
        kept.keep(0, report(10));
        assert_eq!(times(&kept), (Some(10), Some(30)));
    }

    #[test]
    fn a_check_that_ends_after_forgetting_is_not_kept() {
        let mut kept = Kept::new();
        kept.keep(0, report(10));
        kept.saved = Some("folder".into());
        let running = kept.generation;
        kept.forget();
        assert_eq!(times(&kept), (None, None));
        assert!(kept.saved.is_none());
        kept.keep(running, report(20));
        assert_eq!(times(&kept), (None, None));
        kept.keep(kept.generation, report(30));
        assert_eq!(times(&kept), (Some(30), Some(30)));
    }

    fn input(checked_at: i64, before: Before) -> Input {
        Input {
            asset_id: Some("  ".into()),
            before,
            attachments: Vec::new(),
            sensitive: false,
            logs: true,
            mark: None,
            checked_at,
            exceptions: Default::default(),
            parent: None,
            folder: None,
        }
    }

    #[test]
    fn only_the_report_on_the_page_is_saved_and_the_first_must_be_earlier() {
        let first = Some(Arc::new(report(10)));
        let last = Some(Arc::new(report(20)));
        let stale = |result: Result<_, Outcome>| matches!(result, Err(Outcome::Refused { .. }));
        assert!(stale(
            prepare(None, None, &[], input(20, Before::None)).map(|_| ())
        ));
        assert!(stale(
            prepare(first.clone(), last.clone(), &[], input(10, Before::None)).map(|_| ())
        ));
        assert!(stale(
            prepare(last.clone(), last.clone(), &[], input(20, Before::First)).map(|_| ())
        ));
        let prepared = prepare(first, last, &[], input(20, Before::First))
            .ok()
            .unwrap();
        assert_eq!(prepared.before.map(|before| before.checked_at), Some(10));
        // Blank is no asset ID.
        assert_eq!(prepared.options.asset_id, None);
        assert!(!prepared.options.include_sensitive);
    }

    #[test]
    fn photographs_belong_to_one_report_and_names_need_the_original_values() {
        let shot = |names| Shot::sample("PC-02", names);
        let mut kept = Kept::new();
        kept.keep(0, report(10));
        assert!(kept.keep_shots(0, 9, vec![shot(false)]).is_none());
        assert!(kept.keep_shots(1, 10, vec![shot(false)]).is_none());
        let rows = kept
            .keep_shots(0, 10, vec![shot(false), shot(true)])
            .unwrap();
        assert_eq!(rows.iter().map(|row| row.id).collect::<Vec<_>>(), [0, 1]);
        let save = |kept: &Kept, shots: &[u64], sensitive| {
            let mut input = input(10, Before::None);
            input.sensitive = sensitive;
            input.attachments = shots.iter().map(|id| Attach::Shot { shot: *id }).collect();
            prepare(None, kept.last.clone(), &kept.shots, input)
                .ok()
                .map(|prepared| prepared.attachments.len())
        };
        assert_eq!(save(&kept, &[0, 1], false), Some(1));
        assert_eq!(save(&kept, &[0, 1], true), Some(2));
        // The next check drops them, and their numbers do not come back.
        kept.keep(0, report(20));
        assert!(kept.shots.is_empty());
        let rows = kept.keep_shots(0, 20, vec![shot(false)]).unwrap();
        assert_eq!(rows[0].id, 2);
        kept.forget();
        assert!(kept.shots.is_empty());
        assert_eq!(kept.next_shot, 3);
    }

    #[test]
    fn report_attachments_take_the_photographs_of_the_shown_check_and_hide_names() {
        let report = report(20);
        let shots = vec![
            (0u64, Arc::new(Shot::sample("PC-02", false))),
            (1u64, Arc::new(Shot::sample("PC-02", true))),
        ];
        let listed = |ids: &[u64]| -> Vec<Attach> {
            ids.iter()
                .map(|shot| Attach::Shot { shot: *shot })
                .collect()
        };
        let hidden =
            pick_report_attachments(Some(20), &shots, &report, 20, &listed(&[0, 1]), false)
                .expect("attachments");
        assert_eq!(hidden.len(), 1);
        let shown = pick_report_attachments(Some(20), &shots, &report, 20, &listed(&[0, 1]), true)
            .expect("attachments");
        assert_eq!(shown.len(), 2);
        // A photograph of another check, or a number the page no longer has.
        assert!(
            pick_report_attachments(Some(10), &shots, &report, 20, &listed(&[0]), true).is_err()
        );
        assert!(
            pick_report_attachments(Some(20), &shots, &report, 20, &listed(&[9]), true).is_err()
        );
    }

    #[test]
    fn the_items_without_a_picture_are_told_by_reason() {
        let missed = by_reason(vec![
            ("W-01", Miss::NeedsAdmin),
            ("W-29", Miss::NoRow),
            ("W-02", Miss::NeedsAdmin),
        ]);
        let items: Vec<_> = missed.into_iter().map(|one| one.items).collect();
        assert_eq!(items, [vec!["W-01", "W-02"], vec!["W-29"]]);
    }

    #[test]
    fn the_folder_is_named_by_the_local_time() {
        let at = time::OffsetDateTime::from_unix_timestamp(0).unwrap();
        assert_eq!(folder_name(at), "GoodGood-KISA-19700101-000000");
    }

    #[test]
    fn the_saved_folder_holds_every_report_format_with_the_pictures() {
        let root =
            std::env::temp_dir().join(format!("goodgood-evidence-host-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let folder = root.join("GoodGood-KISA-19700101-000000");
        let prepared = Prepared {
            report: Arc::new(report(10)),
            before: None,
            attachments: Vec::new(),
            options: Options::default(),
            logs: false,
            mark: None,
        };
        let written = write(&folder, &prepared, &[], goodgood_document::Font::System).unwrap();
        let html = std::fs::read_to_string(folder.join("report.html")).unwrap();
        assert!(html.contains("data:image/png;base64,"));
        assert!(
            std::fs::read(folder.join("report.pdf"))
                .unwrap()
                .starts_with(b"%PDF")
        );
        for name in ["report.hwpx", "report.xlsx"] {
            assert!(
                std::fs::read(folder.join(name)).unwrap().starts_with(b"PK"),
                "{name}"
            );
        }
        let sums = std::fs::read_to_string(folder.join("SHA256SUMS.txt")).unwrap();
        for name in [
            "report.html",
            "report.csv",
            "report.json",
            "report.pdf",
            "report.hwpx",
            "report.xlsx",
        ] {
            assert!(sums.contains(&format!(" *{name}")), "{name}");
        }
        let formats: Vec<_> = written
            .formats
            .iter()
            .map(|format| {
                let name = format!("report.{}", format.format);
                let size = std::fs::metadata(folder.join(&name)).unwrap().len() as usize;
                (format.format, format.size, size, format.missing_glyphs)
            })
            .collect();
        assert_eq!(
            formats.iter().map(|(name, ..)| *name).collect::<Vec<_>>(),
            ["html", "json", "csv", "pdf", "hwpx", "xlsx"]
        );
        for (name, reported, on_disk, _) in &formats {
            assert_eq!(reported, on_disk, "{name}");
            assert!(*reported > 0, "{name}");
        }
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn only_html_pdf_and_hwpx_are_opened_from_the_saved_folder() {
        assert_eq!(report_file_name("html"), Some("report.html"));
        assert_eq!(report_file_name("pdf"), Some("report.pdf"));
        assert_eq!(report_file_name("hwpx"), Some("report.hwpx"));
        assert_eq!(report_file_name("csv"), None);
        assert_eq!(report_file_name("../html"), None);
    }

    #[test]
    fn the_edited_subfolder_is_one_plain_name() {
        assert!(valid_folder_name("GoodGood-KISA-19700101-000000"));
        assert!(valid_folder_name("검사 결과"));
        for bad in [
            "", "   ", ".", "..", " name", "name ", "name.", "a/b", "a\\b", "a:b", "a*b", "a?b",
            "a\nb",
        ] {
            assert!(!valid_folder_name(bad), "{bad:?}");
        }
    }
}
