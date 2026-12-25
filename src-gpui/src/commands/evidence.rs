//! The host side of the audit page's evidence folder: the reports of this run,
//! the two native dialogs and the call into `goodgood_core::audit::evidence`.
//! The reports stay in memory; nothing of them is logged.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use goodgood_core::{
    audit::{
        Report,
        evidence::{self, Attachment, Earlier, MAX_ATTACHMENTS, Refusal, Request},
        report::Options,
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
}

impl Kept {
    const fn new() -> Self {
        Self {
            generation: 0,
            first: None,
            last: None,
            saved: None,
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
        }
    }

    fn forget(&mut self) {
        *self = Self {
            generation: self.generation + 1,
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
pub(super) fn pick(item: String) -> Option<Picked> {
    let files = rfd::FileDialog::new()
        .set_title(tr!("auditPage.evidence.pickTitle"))
        .add_filter(tr!("auditPage.evidence.pngFilter"), &["png"])
        .pick_files()?;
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

#[derive(Debug, Deserialize)]
pub struct Attach {
    item: String,
    path: String,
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
    /// Of the report the page shows.
    pub checked_at: i64,
}

/// Everything read and judged, before a folder is asked for.
struct Prepared {
    report: Arc<Report>,
    before: Option<Earlier>,
    attachments: Vec<Attachment>,
    options: Options,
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
        match Attachment::read(&one.item, Path::new(&one.path)) {
            Ok(attachment) => attachments.push(attachment),
            Err(refusal) => {
                return Err(Outcome::Refused {
                    reason: refusal.text(&i18n::text),
                    item: Some(one.item),
                    before: false,
                });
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
    };
    Ok(Prepared {
        report,
        before,
        attachments,
        options,
    })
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

fn write(folder: &Path, prepared: &Prepared) -> std::io::Result<evidence::Saved> {
    let before = prepared.before.as_ref();
    let request = Request {
        report: &prepared.report,
        before,
        before_checked_at: before.and_then(|before| crate::cli::local_time(before.checked_at)),
        attachments: &prepared.attachments,
        // The record of remedies is for administrators to read.
        history: &[],
        options: &prepared.options,
    };
    evidence::save(folder, &request, &i18n::text)
}

/// Validates everything, asks for a folder and writes a new one inside it.
pub(super) fn save(input: Input) -> Outcome {
    let (generation, first, last) = {
        let kept = kept();
        (kept.generation, kept.first.clone(), kept.last.clone())
    };
    let prepared = match prepare(first, last, input) {
        Ok(prepared) => prepared,
        Err(outcome) => return outcome,
    };
    let Some(parent) = rfd::FileDialog::new()
        .set_title(tr!("auditPage.evidence.folderTitle"))
        .pick_folder()
    else {
        return Outcome::Cancelled;
    };
    // The page was turned off while the dialog was open.
    if self::generation() != generation {
        return Outcome::Cancelled;
    }
    let folder = parent.join(folder_name(local_now()));
    match write(&folder, &prepared) {
        Ok(saved) => {
            log::info!("audit evidence saved; files={}", saved.files);
            let mut kept = kept();
            if kept.generation == generation {
                kept.saved = Some(folder.clone());
            }
            Outcome::Saved {
                path: folder.display().to_string(),
                files: saved.files,
                sha256: saved.sha256,
                sensitive: prepared.options.include_sensitive,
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
    };

    use super::{Before, Input, Kept, Outcome, folder_name, prepare};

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
            checked_at,
        }
    }

    #[test]
    fn only_the_report_on_the_page_is_saved_and_the_first_must_be_earlier() {
        let first = Some(Arc::new(report(10)));
        let last = Some(Arc::new(report(20)));
        let stale = |result: Result<_, Outcome>| matches!(result, Err(Outcome::Refused { .. }));
        assert!(stale(
            prepare(None, None, input(20, Before::None)).map(|_| ())
        ));
        assert!(stale(
            prepare(first.clone(), last.clone(), input(10, Before::None)).map(|_| ())
        ));
        assert!(stale(
            prepare(last.clone(), last.clone(), input(20, Before::First)).map(|_| ())
        ));
        let prepared = prepare(first, last, input(20, Before::First)).ok().unwrap();
        assert_eq!(prepared.before.map(|before| before.checked_at), Some(10));
        // Blank is no asset ID.
        assert_eq!(prepared.options.asset_id, None);
        assert!(!prepared.options.include_sensitive);
    }

    #[test]
    fn the_folder_is_named_by_the_local_time() {
        let at = time::OffsetDateTime::from_unix_timestamp(0).unwrap();
        assert_eq!(folder_name(at), "GoodGood-KISA-19700101-000000");
    }
}
