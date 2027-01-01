//! In-app updates from GitHub Releases.
//!
//! A background thread checks a minute after start and then daily. An update
//! is downloaded right away but installed only when the user asks, because
//! installing exits GoodGood. Each channel has a manifest attached to the latest
//! stable release (`latest.json`, `beta.json`, written by the release
//! workflow), fetched directly from GitHub. The installer must carry a
//! signature from the key in resources/app.json that also covers its version
//! (the trusted comment's `version:`), so the network can withhold an update
//! but not alter or downgrade one. The release notes the
//! update dialog shows are signed the same way; notes that fail the check are
//! not shown.
//!
//! A downloaded installer is kept in the app's local data folder together
//! with what the dialog shows about it, so it survives a restart. It is
//! checked again when GoodGood starts and right before it runs, and removed once
//! its version is installed.

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::fs;
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::AsRawHandle;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use windows::Win32::Foundation::HANDLE;
use windows::Win32::Storage::FileSystem::{
    BY_HANDLE_FILE_INFORMATION, FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_REPARSE_POINT,
    FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_READ, FILE_SHARE_WRITE,
    FILE_TYPE_DISK, GetFileInformationByHandle, GetFileType,
};

use crate::native_runtime::{Host, Url};
use crate::update_transport::{Error, Update};
use goodgood_core::tr;
use serde::{Deserialize, Serialize};

use crate::settings::{SettingsStore, UpdateChannel};

/// The release repository: every manifest and installer comes from its Releases.
pub(crate) const REPO: &str = "https://github.com/acc0mplish/GoodGood";
/// Passed to the app the installer relaunches.
pub const UPDATED_ARG: &str = "--updated";
/// Left by an update started while the window was hidden: the relaunched app
/// stays in the tray.
const RELAUNCH_HIDDEN: &str = "relaunch-hidden";
/// Left while the installer replaces this program's files, so that the
/// `--mcp` bridge lets go of the executable (GitHub issue 699). Its contents
/// are the Unix milliseconds the installation began.
const UPDATE_MARKER: &str = "update-in-progress";
/// How long after it began an update marker is still taken as under way; the
/// installer removes the files before then, and the relaunched app clears it.
const UPDATE_WINDOW_MS: i64 = 15 * 60 * 1000;
/// The kept installer and what is known about it, in the app's local data folder.
const UPDATES_DIR: &str = "updates";
const PENDING: &str = "pending.json";

const FIRST_CHECK: Duration = Duration::from_secs(60);
const TICK: Duration = Duration::from_secs(3600);
const CHECK_EVERY_MS: i64 = 24 * 3600 * 1000;
const RETRY_AFTER_MS: i64 = 6 * 3600 * 1000;
const MANIFEST_TIMEOUT: Duration = Duration::from_secs(15);
const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(300);
const PROGRESS_EVERY: Duration = Duration::from_millis(250);
/// Bounds on the release notes a manifest may carry.
const MAX_NOTES_BYTES: usize = 512 * 1024;
const MAX_RELEASES: usize = 50;

/// One changelog entry, as changelog/ko-KR.md has it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ReleaseEntry {
    pub version: String,
    /// `YYYY-MM-DD`.
    pub date: String,
    /// The entry's Markdown.
    pub notes: String,
    /// The entry in other languages, by locale (`de-DE`: changelog/de-DE.md).
    /// Notes signed before 0.3 have none, those up to 0.4.0 English only.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub translations: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateStatus {
    /// `disabled`, `idle`, `checking`, `upToDate`, `available` (only for the
    /// standalone exe), `downloading`, `ready`, `installing` or `error`.
    pub state: &'static str,
    pub version: Option<String>,
    /// Signed changelog entries of `version` and the releases before it,
    /// newest first.
    pub releases: Option<Vec<ReleaseEntry>>,
    /// Plain-text notes of a manifest without signed ones (releases before
    /// 0.2). Not signed; not set when signed notes failed the check.
    pub notes: Option<String>,
    /// Release date, Unix ms.
    pub date: Option<i64>,
    pub received: u64,
    /// The installer's size once known.
    pub total: Option<u64>,
    /// Why the last check failed, or why updates are disabled.
    pub error: Option<String>,
    /// Last finished check, Unix ms.
    pub checked_at: Option<i64>,
    /// Not an installation (the standalone exe): updates are downloaded by hand.
    pub portable: bool,
}

/// Release notes as a manifest carries them (`goodgood` in latest.json): the
/// exact text that was signed, and its signature.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SignedNotes {
    release_notes: String,
    signature: String,
}

#[derive(Deserialize)]
struct NotesPayload {
    version: String,
    releases: Vec<ReleaseEntry>,
}

/// A downloaded installer kept for later, saved as `pending.json`.
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Pending {
    version: String,
    channel: UpdateChannel,
    /// The kept file is a portable executable rather than an installer.
    #[serde(default)]
    portable: bool,
    /// The installer's file name in the updates folder.
    file: String,
    signature: String,
    date: Option<i64>,
    notes: Option<String>,
    signed_notes: Option<SignedNotes>,
}

/// The verified installer of `version`, on disk.
#[derive(Clone)]
struct Ready {
    version: String,
    path: PathBuf,
    signature: String,
    portable: bool,
}

struct Inner {
    status: UpdateStatus,
    ready: Option<Ready>,
    next_check: i64,
    /// A check is running (`check`); there is never more than one.
    checking: bool,
    /// Bumped by `reset`: what a running check finds after that belongs to
    /// the channel before, so it drops it and looks again.
    generation: u64,
}

impl Inner {
    fn new(status: UpdateStatus) -> Self {
        Self {
            status,
            ready: None,
            next_check: 0,
            checking: false,
            generation: 0,
        }
    }

    /// Forgets the downloaded update (another channel), unless an installer
    /// is starting. A check under way looks again once it ends, so meanwhile
    /// the state says checking. Returns whether it forgot.
    fn reset(&mut self) -> bool {
        if matches!(self.status.state, "disabled" | "installing") {
            return false;
        }
        self.generation += 1;
        self.ready = None;
        self.next_check = 0;
        self.status = UpdateStatus {
            state: if self.checking { "checking" } else { "idle" },
            portable: self.status.portable,
            ..Default::default()
        };
        true
    }

    /// Starts a check unless one is running: its generation.
    fn begin_check(&mut self) -> Option<u64> {
        if self.checking {
            return None;
        }
        self.checking = true;
        Some(self.generation)
    }

    /// Ends a check of `generation`, or returns the generation to check again
    /// for when a reset came meanwhile. Under the same lock as `reset`, so a
    /// reset either reaches this check or finds none running and the caller
    /// starts one.
    fn end_check(&mut self, generation: u64) -> Option<u64> {
        if self.generation != generation {
            return Some(self.generation);
        }
        self.checking = false;
        None
    }

    /// Whether what a check of `generation` found still applies: not after a
    /// reset, and never while an installer is starting, whose state only the
    /// install itself ends.
    fn current(&self, generation: u64) -> bool {
        self.generation == generation && self.status.state != "installing"
    }

    /// Hands out the ready installer to run, now installing.
    fn start_install(&mut self) -> Option<Ready> {
        let ready = self
            .ready
            .clone()
            .filter(|_| self.status.state == "ready")?;
        self.status.state = "installing";
        self.status.error = None;
        Some(ready)
    }

    /// The installer did not start: offered again, with `error` unless the
    /// administrator prompt was declined; or, `changed` on disk, dropped.
    fn install_failed(&mut self, changed: bool, error: Option<String>) {
        if self.status.state != "installing" {
            return;
        }
        if changed {
            self.ready = None;
            self.next_check = 0;
            self.status.state = "error";
        } else {
            self.status.state = "ready";
        }
        self.status.error = error;
    }
}

pub struct Updates(Mutex<Inner>);

/// Why an update was not installed. `cancelled`: the administrator prompt
/// was declined, which is no failure.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InstallError {
    cancelled: bool,
    message: String,
}

impl InstallError {
    fn failed(message: String) -> Self {
        Self {
            cancelled: false,
            message,
        }
    }
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64)
}

fn pubkey(_app: &Host) -> String {
    goodgood_app::config::manifest()["updater"]["pubkey"]
        .as_str()
        .unwrap_or_default()
        .to_string()
}

/// Whether this image is a portable download rather than the installation:
/// the installed goodgood.exe, or a copy made from it (an administrator start's,
/// or the Task Manager replacement's), neither of which has the uninstaller
/// beside it. A portable download stays portable wherever it runs, even beside
/// another installation's uninstaller.
fn is_portable(id: &str) -> bool {
    let Ok(exe) = std::env::current_exe() else {
        return true;
    };
    let installed = crate::commands::autostart::installed(goodgood_app::config::product_name());
    let admin_source = goodgood_service::admin::is_copy(&exe, id)
        .then(|| goodgood_service::admin::source(id))
        .flatten();
    !installed_image(
        &exe,
        installed.as_deref(),
        admin_source.as_deref(),
        goodgood_service::taskmgr::is_interface_copy(&exe),
    )
}

/// `exe` is the installed image, a Task Manager interface copy (only an
/// installation sets the replacement up), or an administrator copy of the
/// installed image.
fn installed_image(
    exe: &Path,
    installed: Option<&Path>,
    admin_source: Option<&Path>,
    task_manager_copy: bool,
) -> bool {
    let same = |a: &Path, b: &Path| {
        let full = |p: &Path| fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
        full(a)
            .to_string_lossy()
            .eq_ignore_ascii_case(&full(b).to_string_lossy())
    };
    task_manager_copy
        || installed.is_some_and(|installed| {
            same(exe, installed) || admin_source.is_some_and(|source| same(source, installed))
        })
}

/// Read-only package check, before single-instance routing or a window.
/// Exit 0 means an installed image, 1 a portable one.
pub fn run_mode() -> Option<i32> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    args.first()
        .is_some_and(|a| a == "--goodgood-updater-check")
        .then(|| {
            if args.len() == 1 {
                i32::from(is_portable(goodgood_app::config::identifier()))
            } else {
                87
            }
        })
}

/// States while an update is waiting for the user: found (portable),
/// downloading, ready to install, or the installer starting.
pub(crate) fn update_pending(state: &str) -> bool {
    matches!(state, "available" | "downloading" | "ready" | "installing")
}

/// Whether the update dot should show for this status: an update is pending
/// and the user did not skip this version.
pub(crate) fn update_dot(state: &str, version: Option<&str>, dismissed: &str) -> bool {
    update_pending(state)
        && version.is_some_and(|version| !version.is_empty() && version != dismissed)
}

pub fn init(app: &Host) {
    crate::shell::load_update_preferences(app);
    let portable = is_portable(&app.config().identifier);
    let disabled = if cfg!(debug_assertions) {
        Some(tr!("updater.devBuild"))
    } else if pubkey(app).is_empty() {
        Some(tr!("updater.noPublicKey"))
    } else {
        None
    };
    let status = UpdateStatus {
        state: if disabled.is_some() {
            "disabled"
        } else {
            "idle"
        },
        error: disabled.clone(),
        portable,
        ..Default::default()
    };
    app.manage(Updates(Mutex::new(Inner::new(status))));
    if disabled.is_some() {
        return;
    }
    let app = app.clone();
    let _ = std::thread::Builder::new()
        .name("goodgood-updates".into())
        .spawn(move || {
            if portable {
                cleanup_portable_backup();
            }
            if app.state::<SettingsStore>().get().update_check {
                restore(&app);
            }
            std::thread::sleep(FIRST_CHECK);
            loop {
                let due = app.state::<SettingsStore>().get().update_check
                    && now_ms() >= app.state::<Updates>().0.lock().unwrap().next_check;
                if due {
                    crate::async_runtime::block_on(check(&app));
                }
                std::thread::sleep(TICK);
            }
        });
}

pub fn status(app: &Host) -> UpdateStatus {
    app.state::<Updates>().0.lock().unwrap().status.clone()
}

fn publish(app: &Host, status: &UpdateStatus) {
    let _ = app.emit("update-status", status);
    crate::shell::set_tray_update_status(app, status.state, status.version.as_deref());
}

fn update_status(app: &Host, f: impl FnOnce(&mut Inner)) {
    let updates = app.state::<Updates>();
    let status = {
        let mut inner = updates.0.lock().unwrap();
        f(&mut inner);
        inner.status.clone()
    };
    publish(app, &status);
}

/// Applies what a check of `generation` found, unless that no longer applies
/// (`Inner::current`). Returns whether it did.
fn update_found(app: &Host, generation: u64, f: impl FnOnce(&mut Inner)) -> bool {
    let updates = app.state::<Updates>();
    let status = {
        let mut inner = updates.0.lock().unwrap();
        if !inner.current(generation) {
            return false;
        }
        f(&mut inner);
        inner.status.clone()
    };
    publish(app, &status);
    true
}

/// Forgets a downloaded update, e.g. after switching channels; a check under
/// way drops what it finds and looks again.
pub fn reset(app: &Host) {
    let mut forgot = false;
    update_status(app, |inner| forgot = inner.reset());
    if forgot {
        discard(app);
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ReleaseSource {
    GitHub,
}

impl ReleaseSource {
    fn label(&self) -> &'static str {
        "GitHub"
    }

    fn manifest(&self, channel: UpdateChannel) -> Result<Url, String> {
        let file = match channel {
            UpdateChannel::Stable => "latest.json",
            UpdateChannel::Beta => "beta.json",
        };
        Url::parse(&format!("{REPO}/releases/latest/download/{file}")).map_err(|e| e.to_string())
    }

    fn artifact(&self, original: &Url, version: &str, portable: bool) -> Result<Url, String> {
        let file = file_name(version, portable).ok_or_else(|| tr!("updater.invalidVersion"))?;
        // The installer comes from the release the manifest names: a manifest
        // that points at another release is not one this version vouches for.
        if !original
            .path()
            .contains(&format!("/releases/download/v{version}/"))
        {
            return Err(tr!("updater.invalidVersion"));
        }
        Url::parse(&format!("{REPO}/releases/download/v{version}/{file}"))
            .map_err(|e| e.to_string())
    }
}

/// Updates come directly from GitHub Releases.
fn sources() -> Vec<ReleaseSource> {
    vec![ReleaseSource::GitHub]
}

fn describe(e: &Error) -> String {
    match e {
        Error::Minisign | Error::MissingSignedVersion => {
            tr!("updater.signatureFailed")
        }
        Error::ReleaseNotFound => tr!("updater.notFound"),
        Error::Reqwest(e) if e.is_timeout() => tr!("updater.timeout"),
        Error::Reqwest(e) if e.is_connect() => tr!("updater.connectFailed"),
        other => other.to_string(),
    }
}

/// What the diagnostic log records for a failed signature check.
const SIGNATURE: &str = "signature or certificate validation failed";

/// What the log records about an updater error: fixed English words, never
/// the interface text from `describe` (in Korean it classifies as nothing
/// but "operation failed").
fn cause(e: &Error) -> Cow<'static, str> {
    match e {
        _ if signature_error(e) => SIGNATURE.into(),
        Error::ReleaseNotFound => "not found".into(),
        Error::Reqwest(e) => format!(
            "http_status={:?}; timeout={}; connect={}; body={}; causes={}",
            e.status().map(|s| s.as_u16()),
            e.is_timeout(),
            e.is_connect(),
            e.is_body(),
            goodgood_core::diagnostics::error_chain(e)
        )
        .into(),
        other => goodgood_core::diagnostics::failure(&other.to_string()),
    }
}

/// A source that failed: what the dialog says and what the log records.
struct Failed {
    shown: String,
    logged: Cow<'static, str>,
}

impl Failed {
    fn of(e: &Error) -> Self {
        Self {
            shown: describe(e),
            logged: cause(e),
        }
    }

    /// A source address that does not parse.
    fn address(shown: String) -> Self {
        Self {
            shown,
            logged: "invalid update address".into(),
        }
    }
}

/// The failures of several sources as one message.
fn join(failures: &[String]) -> String {
    failures
        .iter()
        .cloned()
        .reduce(|first, second| tr!("app.join", first = first, second = second))
        .unwrap_or_default()
}

fn signature_error(e: &Error) -> bool {
    matches!(e, Error::Minisign | Error::MissingSignedVersion)
}

/// Checks a minisign signature and the version it was signed for (the
/// trusted comment's `version:`), as releases up to 0.3.4 do. The error is
/// for the log only.
pub(crate) fn verify_signed(
    data: &[u8],
    signature: &str,
    pubkey: &str,
    version: &str,
) -> Result<(), &'static str> {
    use base64::Engine;
    use minisign_verify::{PublicKey, Signature};
    let failed = || SIGNATURE;
    // Tauri stores both as base64 of the minisign text files.
    let text = |base64: &str| {
        base64::engine::general_purpose::STANDARD
            .decode(base64.trim())
            .ok()
            .and_then(|bytes| String::from_utf8(bytes).ok())
            .ok_or_else(failed)
    };
    let key = PublicKey::decode(&text(pubkey)?).map_err(|_| failed())?;
    let signature = Signature::decode(&text(signature)?).map_err(|_| failed())?;
    key.verify(data, &signature, true).map_err(|_| failed())?;
    // Only now is the trusted comment, and the version in it, known to be signed.
    let signed = signature
        .trusted_comment()
        .split('\t')
        .find_map(|field| field.strip_prefix("version:"));
    match signed {
        Some(v) if v.trim_start_matches('v') == version.trim_start_matches('v') => Ok(()),
        _ => Err(failed()),
    }
}

/// The signed release notes a manifest carries, if any.
fn signed_notes(raw: &serde_json::Value) -> Option<SignedNotes> {
    raw.get("goodgood")
        .and_then(|value| serde_json::from_value(value.clone()).ok())
}

/// The changelog entries in signed notes, once they pass the signature. The
/// error is for the log only.
fn open_notes(
    notes: &SignedNotes,
    pubkey: &str,
    version: &str,
) -> Result<Vec<ReleaseEntry>, &'static str> {
    if notes.release_notes.len() > MAX_NOTES_BYTES {
        return Err(SIGNATURE);
    }
    verify_signed(
        notes.release_notes.as_bytes(),
        &notes.signature,
        pubkey,
        version,
    )?;
    let payload: NotesPayload =
        serde_json::from_str(&notes.release_notes).map_err(|_| "invalid or unsupported data")?;
    if payload.version != version {
        return Err(SIGNATURE);
    }
    let mut releases = payload.releases;
    releases.truncate(MAX_RELEASES);
    Ok(releases)
}

/// What the dialog may show about `version`: the signed entries, or plain
/// notes from a manifest that has none. Notes that fail the signature are
/// dropped along with the plain ones beside them.
fn notes_for(
    signed: Option<&SignedNotes>,
    plain: Option<String>,
    pubkey: &str,
    version: &str,
) -> (Option<Vec<ReleaseEntry>>, Option<String>) {
    match signed {
        None => (None, plain),
        Some(signed) => match open_notes(signed, pubkey, version) {
            Ok(releases) => (Some(releases), plain),
            Err(e) => {
                log::warn!("release notes rejected: {e}");
                (None, None)
            }
        },
    }
}

async fn find(
    app: &Host,
    channel: UpdateChannel,
    source: &ReleaseSource,
) -> Result<Option<Update>, Failed> {
    let portable = app.state::<Updates>().0.lock().unwrap().status.portable;
    crate::update_transport::check(
        source.manifest(channel).map_err(Failed::address)?,
        &pubkey(app),
        MANIFEST_TIMEOUT,
        portable,
    )
    .await
    .map_err(|e| Failed::of(&e))
}

/// Checks the chosen channel and downloads a newer release. Does nothing while
/// another check, download or install is under way. With an update already
/// downloaded the check runs quietly: that update stays offered unless a
/// newer one replaces it. What it finds after a reset (another channel) is
/// dropped, and it looks again; nothing it finds changes a starting install.
pub async fn check(app: &Host) {
    // A quiet check leaves the state as it is, so the state alone cannot keep
    // two checks from running at once. Release builds abort on a panic, so
    // `checking` needs no guard against unwinding.
    let Some(mut generation) = app.state::<Updates>().0.lock().unwrap().begin_check() else {
        return;
    };
    loop {
        check_once(app, generation).await;
        let again = app
            .state::<Updates>()
            .0
            .lock()
            .unwrap()
            .end_check(generation);
        match again {
            Some(next) => generation = next,
            None => break,
        }
    }
}

async fn check_once(app: &Host, generation: u64) {
    let mut busy = false;
    let mut quiet = false;
    update_status(app, |inner| {
        // `checking` (a reset during the last pass) and `downloading` are this
        // check's own: `begin_check` lets only one run.
        busy = matches!(inner.status.state, "disabled" | "installing");
        quiet = inner.ready.is_some();
        if !busy && !quiet {
            inner.status = UpdateStatus {
                state: "checking",
                portable: inner.status.portable,
                checked_at: inner.status.checked_at,
                ..Default::default()
            };
        }
    });
    if busy {
        return;
    }

    let settings = app.state::<SettingsStore>().get();
    let source = sources()[0];
    // What the check said: for the dialog, and (`causes`) for the log.
    let mut failures = Vec::new();
    let mut causes = Vec::new();
    let now = now_ms();
    let update = match find(app, settings.update_channel, &source).await {
        Ok(update) => update,
        Err(e) => {
            failures.push(tr!(
                "updater.sourceFailed",
                source = source.label(),
                error = e.shown
            ));
            causes.push(e.logged);
            log::warn!("update check failed: {}", causes.join("; "));
            update_found(app, generation, |inner| {
                inner.next_check = now + RETRY_AFTER_MS;
                // A downloaded update can still be installed.
                if inner.ready.is_none() {
                    inner.status.state = "error";
                    inner.status.error = Some(join(&failures));
                    inner.status.checked_at = Some(now);
                }
            });
            return;
        }
    };
    let Some(update) = update else {
        // Nothing newer than this version: a kept installer is no longer
        // offered (a withdrawn release).
        let mut had = false;
        update_found(app, generation, |inner| {
            had = inner.ready.take().is_some();
            inner.next_check = now + CHECK_EVERY_MS;
            inner.status = UpdateStatus {
                state: "upToDate",
                checked_at: Some(now),
                portable: inner.status.portable,
                ..Default::default()
            };
        });
        if had {
            discard(app);
        }
        return;
    };

    log::info!("update available");
    let key = pubkey(app);
    let signed = signed_notes(&update.raw_json);
    let (releases, notes) = notes_for(signed.as_ref(), update.body.clone(), &key, &update.version);
    let date = update.date.map(|d| d.unix_timestamp() * 1000);
    let mut already = false;
    let mut portable = false;
    // The offer a failed download of a newer release falls back to.
    let mut previous = None;
    let applies = update_found(app, generation, |inner| {
        inner.next_check = now + CHECK_EVERY_MS;
        portable = inner.status.portable;
        already = inner
            .ready
            .as_ref()
            .is_some_and(|r| r.version == update.version && r.signature == update.signature);
        if inner.ready.is_some() && !already && inner.status.state == "ready" {
            previous = Some(inner.status.clone());
        }
        let size = if already { inner.status.total } else { None };
        inner.status = UpdateStatus {
            state: if already {
                "ready"
            } else if inner.status.portable && !update.portable_artifact {
                "available"
            } else {
                "downloading"
            },
            version: Some(update.version.clone()),
            releases: releases.clone(),
            notes: notes.clone(),
            date,
            received: size.unwrap_or_default(),
            total: size,
            checked_at: Some(now),
            portable: inner.status.portable,
            ..Default::default()
        };
    });
    if !applies || already || (portable && !update.portable_artifact) {
        return;
    }

    let original = &update.download_url;
    failures.clear();
    causes.clear();
    for source in [source] {
        let mut attempt = update.clone();
        attempt.download_url = match source.artifact(original, &update.version, portable) {
            Ok(url) => url,
            Err(e) => {
                let e = Failed::address(e);
                failures.push(e.shown);
                causes.push(e.logged);
                continue;
            }
        };
        attempt.timeout = Some(DOWNLOAD_TIMEOUT);
        let mut received = 0u64;
        let mut last = Instant::now();
        let result = attempt
            .download(
                |chunk, total| {
                    received += chunk as u64;
                    if last.elapsed() >= PROGRESS_EVERY {
                        last = Instant::now();
                        update_found(app, generation, |inner| {
                            inner.status.received = received;
                            inner.status.total = total;
                        });
                    }
                },
                || {},
            )
            .await;
        match result {
            Ok(bytes) => {
                let pending = Pending {
                    version: update.version.clone(),
                    channel: settings.update_channel,
                    portable,
                    file: String::new(),
                    signature: update.signature.clone(),
                    date,
                    notes: notes.clone(),
                    signed_notes: signed.clone().filter(|_| releases.is_some()),
                };
                match keep(app, pending, &bytes) {
                    Ok(ready) => {
                        let kept = update_found(app, generation, |inner| {
                            inner.ready = Some(ready);
                            inner.status.state = "ready";
                            inner.status.received = bytes.len() as u64;
                            inner.status.total = Some(bytes.len() as u64);
                        });
                        if kept {
                            log::info!("update downloaded");
                        } else if app.state::<Updates>().0.lock().unwrap().generation != generation
                        {
                            // Of the channel before a reset, which removed
                            // the folder already; only this check wrote it
                            // since, and it runs again (`check`).
                            discard(app);
                        }
                        return;
                    }
                    Err(e) => {
                        // An io error keeps its code in any language.
                        causes.push(
                            format!("not kept: {}", goodgood_core::diagnostics::failure(&e)).into(),
                        );
                        failures.push(tr!("updater.saveFailed", error = e));
                        break;
                    }
                }
            }
            Err(e) => {
                let failed = Failed::of(&e);
                failures.push(tr!(
                    "updater.sourceFailed",
                    source = source.label(),
                    error = failed.shown
                ));
                causes.push(failed.logged);
                // A bad artifact is bad from every source.
                if signature_error(&e) {
                    break;
                }
            }
        }
    }
    log::warn!("update download failed: {}", causes.join("; "));
    update_found(app, generation, |inner| {
        inner.next_check = now + RETRY_AFTER_MS;
        match previous.take().filter(|_| inner.ready.is_some()) {
            Some(offer) => inner.status = offer,
            None => {
                inner.status.state = "error";
                inner.status.error = Some(tr!("updater.downloadFailed", error = join(&failures)));
            }
        }
    });
}

fn update_marker_path(app: &Host) -> Option<PathBuf> {
    app.path()
        .app_local_data_dir()
        .ok()
        .map(|dir| dir.join(UPDATE_MARKER))
}

fn mark_update(path: &Path) {
    if let Some(dir) = path.parent() {
        let _ = fs::create_dir_all(dir);
    }
    if let Err(error) = fs::write(path, now_ms().to_string()) {
        goodgood_core::diagnostics::warn(
            "update marker write",
            format!(
                "{}; path={}",
                goodgood_core::diagnostics::io(&error),
                goodgood_core::diagnostics::path(path)
            ),
        );
    }
}

pub(crate) fn clear_update_marker(app: &Host) {
    if let Some(path) = update_marker_path(app) {
        match fs::remove_file(&path) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => goodgood_core::diagnostics::warn(
                "update marker clear",
                format!(
                    "{}; path={}",
                    goodgood_core::diagnostics::io(&error),
                    goodgood_core::diagnostics::path(&path)
                ),
            ),
        }
    }
}

/// Whether an update is replacing this build's files: the `--mcp` bridge
/// checks this before connecting and exits with a notice when it is.
pub(crate) fn update_underway(identifier: &str) -> bool {
    let Some(local) = std::env::var_os("LOCALAPPDATA").map(PathBuf::from) else {
        return false;
    };
    update_underway_at(&local.join(identifier).join(UPDATE_MARKER), now_ms())
}

fn update_underway_at(path: &Path, now: i64) -> bool {
    let Ok(text) = fs::read_to_string(path) else {
        return false;
    };
    let Ok(started) = text.trim().parse::<i64>() else {
        return false;
    };
    (0..UPDATE_WINDOW_MS).contains(&(now - started))
}

fn updates_dir(app: &Host) -> Option<PathBuf> {
    app.path()
        .app_local_data_dir()
        .ok()
        .map(|dir| dir.join(UPDATES_DIR))
}

/// A version is only ever part of a file name; anything else stays out.
fn file_name(version: &str, portable: bool) -> Option<String> {
    (!version.is_empty()
        && version
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '+')))
    .then(|| {
        if portable {
            format!("GoodGood_{version}_x64.exe")
        } else {
            format!("GoodGood_{version}_x64-setup.exe")
        }
    })
}

/// Saves a verified installer for later. An older one stays until the new one
/// and its record are written, so a failure leaves the older offer intact.
fn keep(app: &Host, mut pending: Pending, bytes: &[u8]) -> Result<Ready, String> {
    let dir = updates_dir(app).ok_or_else(|| tr!("updater.noDataFolder"))?;
    let name = file_name(&pending.version, pending.portable)
        .ok_or_else(|| tr!("updater.invalidVersion"))?;
    fs::create_dir_all(&dir).map_err(|e| {
        goodgood_core::diagnostics::file_failure("update cache directory creation", &dir, &e);
        e.to_string()
    })?;
    let path = dir.join(&name);
    write_new(&path, bytes)?;
    pending.file = name.clone();
    let record = serde_json::to_vec(&pending).map_err(|e| e.to_string())?;
    if let Err(e) = write_new(&dir.join(PENDING), &record) {
        let _ = fs::remove_file(&path);
        return Err(e);
    }
    for entry in fs::read_dir(&dir).into_iter().flatten().flatten() {
        let other = entry.file_name();
        if other != name.as_str() && other != PENDING {
            let _ = fs::remove_file(entry.path());
        }
    }
    Ok(Ready {
        version: pending.version,
        path,
        signature: pending.signature,
        portable: pending.portable,
    })
}

/// Writes through a temporary name, so a crash leaves no half file behind.
fn write_new(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let partial = path.with_extension("partial");
    let mut stage = "update cache write temporary file";
    fs::write(&partial, bytes)
        .and_then(|_| {
            stage = "update cache replace file";
            fs::rename(&partial, path)
        })
        .map_err(|e| {
            goodgood_core::diagnostics::warn(
                stage,
                format!(
                    "{}; temporary_path={}; destination_path={}",
                    goodgood_core::diagnostics::io(&e),
                    goodgood_core::diagnostics::path(&partial),
                    goodgood_core::diagnostics::path(path)
                ),
            );
            let _ = fs::remove_file(&partial);
            e.to_string()
        })
}

/// Removes the kept installer. Right after an update the old installer may
/// still be running for a moment; the next start tries again.
fn discard(app: &Host) {
    if let Some(dir) = updates_dir(app)
        && let Err(error) = fs::remove_dir_all(&dir)
        && error.kind() != std::io::ErrorKind::NotFound
    {
        goodgood_core::diagnostics::file_failure("update cache cleanup", &dir, &error);
    }
}

fn newer(version: &str, than: &str) -> bool {
    match (
        semver::Version::parse(version),
        semver::Version::parse(than),
    ) {
        (Ok(a), Ok(b)) => a > b,
        _ => false,
    }
}

/// Offers an installer kept from an earlier run after checking it again, or
/// removes it once its version is installed or no longer belongs to the
/// chosen channel.
fn restore(app: &Host) {
    let Some(dir) = updates_dir(app) else { return };
    let generation = app.state::<Updates>().0.lock().unwrap().generation;
    let Ok(text) = fs::read_to_string(dir.join(PENDING)) else {
        if dir.exists() {
            discard(app);
        }
        return;
    };
    let channel = app.state::<SettingsStore>().get().update_channel;
    let portable = app.state::<Updates>().0.lock().unwrap().status.portable;
    let kept = serde_json::from_str::<Pending>(&text).ok().filter(|p| {
        p.channel == channel
            && p.portable == portable
            && newer(&p.version, env!("CARGO_PKG_VERSION"))
            && file_name(&p.version, portable).as_deref() == Some(p.file.as_str())
    });
    let Some(pending) = kept else {
        discard(app);
        return;
    };
    let path = dir.join(&pending.file);
    let key = pubkey(app);
    let size = match fs::read(&path)
        .map_err(|e| {
            goodgood_core::diagnostics::file_failure("kept update read", &path, &e);
            Cow::Owned(goodgood_core::diagnostics::io(&e))
        })
        .and_then(|bytes| {
            verify_signed(&bytes, &pending.signature, &key, &pending.version)
                .map(|_| bytes.len() as u64)
                .map_err(Cow::from)
        }) {
        Ok(size) => size,
        Err(e) => {
            log::warn!("kept update dropped: {e}");
            discard(app);
            return;
        }
    };
    let (releases, notes) = notes_for(
        pending.signed_notes.as_ref(),
        pending.notes.clone(),
        &key,
        &pending.version,
    );
    update_status(app, |inner| {
        // A check that already got further wins, and a reset (another
        // channel) meanwhile removed the installer.
        if inner.status.state != "idle" || inner.generation != generation {
            return;
        }
        inner.ready = Some(Ready {
            version: pending.version.clone(),
            path,
            signature: pending.signature.clone(),
            portable: pending.portable,
        });
        inner.status = UpdateStatus {
            state: "ready",
            version: Some(pending.version),
            releases,
            notes,
            date: pending.date,
            received: size,
            total: Some(size),
            portable: inner.status.portable,
            ..Default::default()
        };
    });
}

/// Installs a ready update while GoodGood quits, when that setting is on.
/// A declined prompt or failure still lets the app exit normally.
pub fn install_on_quit(app: &Host) {
    let updates = app.state::<Updates>();
    let ready = {
        let inner = updates.0.lock().unwrap();
        inner.status.state == "ready" && inner.ready.is_some()
    };
    if ready {
        let _ = install(app);
    }
}

/// Starts the downloaded installer, which exits GoodGood and relaunches it.
/// Returns only when it did not start. Must not run on the main thread.
pub fn install(app: &Host) -> Result<(), InstallError> {
    let updates = app.state::<Updates>();
    let ready = {
        let mut inner = updates.0.lock().unwrap();
        let ready = inner
            .start_install()
            .ok_or_else(|| InstallError::failed(tr!("updater.nothingReady")))?;
        let status = inner.status.clone();
        drop(inner);
        publish(app, &status);
        ready
    };

    let marker = app
        .path()
        .app_local_data_dir()
        .map(|dir| dir.join(RELAUNCH_HIDDEN));
    let hidden = app
        .get_window("main")
        .is_some_and(|w| !w.is_visible().unwrap_or(true));
    if hidden && let Ok(marker) = &marker {
        if let Some(dir) = marker.parent() {
            let _ = fs::create_dir_all(dir);
        }
        let _ = fs::write(marker, b"");
    }
    if ready.portable {
        return install_portable(app, ready, marker.as_ref().ok().map(PathBuf::as_path));
    }

    let update_marker = update_marker_path(app);
    if let Some(marker) = &update_marker {
        mark_update(marker);
    }
    log::info!("installing update");
    let failure = launch(app, &ready);
    if let Ok(marker) = &marker {
        let _ = fs::remove_file(marker);
    }
    // A successful launch exited the process above, leaving the marker for
    // the relaunched app to clear; a failed one no longer replaces anything.
    if let Some(marker) = &update_marker {
        let _ = fs::remove_file(marker);
    }
    let error = match &failure {
        Failure::Cancelled => {
            log::info!("update installation cancelled at the administrator prompt");
            InstallError {
                cancelled: true,
                message: tr!("updater.cancelled"),
            }
        }
        Failure::Changed => {
            log::warn!("kept update changed on disk; downloading it again");
            InstallError::failed(tr!("updater.keptChanged"))
        }
        Failure::Other { shown, logged } => {
            log::error!("could not start the update installer: {logged}");
            InstallError::failed(tr!("updater.installerFailed", error = shown))
        }
    };
    let changed = matches!(failure, Failure::Changed);
    update_status(app, |inner| {
        inner.install_failed(changed, (!error.cancelled).then(|| error.message.clone()))
    });
    if changed {
        discard(app);
        let handle = app.clone();
        crate::async_runtime::spawn(async move { check(&handle).await });
    }
    Err(error)
}

/// Why the installer did not start.
enum Failure {
    /// The administrator prompt was declined.
    Cancelled,
    /// The kept installer no longer passes the signature.
    Changed,
    /// What the dialog says, and what the log records.
    Other {
        shown: String,
        logged: Cow<'static, str>,
    },
}

impl Failure {
    /// An io error's text carries its code ("(os error 5)") in any language.
    fn io(e: &std::io::Error) -> Self {
        let shown = e.to_string();
        Self::Other {
            logged: goodgood_core::diagnostics::failure(&shown),
            shown,
        }
    }

    /// A Windows error's message is in the system's language; its code is not.
    fn system(e: &windows::core::Error) -> Self {
        Self::Other {
            shown: e.message(),
            logged: goodgood_core::diagnostics::failure(&format!("{:#010x}", e.code().0 as u32)),
        }
    }
}

fn windows_io_error(error: windows::core::Error) -> std::io::Error {
    let code = error.code().0 as u32;
    let code = if code & 0xffff_0000 == 0x8007_0000 {
        code & 0xffff
    } else {
        code
    };
    std::io::Error::from_raw_os_error(code as i32)
}

fn open_plain_directory(dir: &Path) -> std::io::Result<fs::File> {
    let file = fs::OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ.0 | FILE_SHARE_WRITE.0)
        .custom_flags((FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT).0)
        .open(dir)?;
    let handle = HANDLE(file.as_raw_handle());
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    unsafe { GetFileInformationByHandle(handle, &mut info) }.map_err(windows_io_error)?;
    if info.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY.0 == 0
        || info.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0
    {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "installer directory is a reparse point",
        ));
    }
    Ok(file)
}

/// The verified installer and every directory above it, held open so none of
/// them can be renamed or replaced with a reparse point while the installer
/// starts.
struct PinnedInstaller {
    file: fs::File,
    _parents: Vec<fs::File>,
}

impl PinnedInstaller {
    fn open(path: &Path) -> std::io::Result<Self> {
        let mut ancestors: Vec<&Path> = Vec::new();
        let mut current = path.parent();
        while let Some(dir) = current {
            if dir.as_os_str().is_empty() {
                break;
            }
            ancestors.push(dir);
            current = dir.parent();
        }
        let mut parents = Vec::with_capacity(ancestors.len());
        for dir in ancestors.into_iter().rev() {
            parents.push(open_plain_directory(dir)?);
        }
        let file = fs::OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ.0)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0)
            .open(path)?;
        let handle = HANDLE(file.as_raw_handle());
        let mut info = BY_HANDLE_FILE_INFORMATION::default();
        unsafe { GetFileInformationByHandle(handle, &mut info) }.map_err(windows_io_error)?;
        if info.dwFileAttributes & (FILE_ATTRIBUTE_REPARSE_POINT.0 | FILE_ATTRIBUTE_DIRECTORY.0)
            != 0
            || (unsafe { GetFileType(handle) }) != FILE_TYPE_DISK
        {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "installer is not a plain disk file",
            ));
        }
        Ok(Self {
            file,
            _parents: parents,
        })
    }
}

/// Checks the kept installer once more and runs it as earlier releases did:
/// passive, in update mode, relaunching GoodGood as the user with our own
/// arguments (the current ones may carry a one-time task manager handshake).
/// Exits the process when the installer started.
fn launch(app: &Host, ready: &Ready) -> Failure {
    use std::io::Read;
    use windows::Win32::Foundation::ERROR_CANCELLED;
    use windows::Win32::UI::Shell::{
        SEE_MASK_FLAG_NO_UI, SEE_MASK_NOASYNC, SHELLEXECUTEINFOW, ShellExecuteExW,
    };
    use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
    use windows::core::{HSTRING, PCWSTR, w};

    // The folder belongs to the user: hold the file and its directories
    // against changes from the check until the installer has started.
    let mut pinned = match PinnedInstaller::open(&ready.path) {
        Ok(pinned) => pinned,
        Err(e)
            if matches!(
                e.kind(),
                std::io::ErrorKind::NotFound | std::io::ErrorKind::InvalidData
            ) =>
        {
            return Failure::Changed;
        }
        Err(e) => {
            goodgood_core::diagnostics::file_failure("update installer open", &ready.path, &e);
            return Failure::io(&e);
        }
    };
    let mut bytes = Vec::new();
    if let Err(e) = pinned.file.read_to_end(&mut bytes) {
        goodgood_core::diagnostics::file_failure("update installer read", &ready.path, &e);
        return Failure::io(&e);
    }
    if verify_signed(&bytes, &ready.signature, &pubkey(app), &ready.version).is_err() {
        return Failure::Changed;
    }
    drop(bytes);

    let path = HSTRING::from(ready.path.as_os_str());
    let parameters = HSTRING::from(format!("/P /UPDATE /R /ARGS {UPDATED_ARG}"));
    let mut info = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOASYNC | SEE_MASK_FLAG_NO_UI,
        lpVerb: w!("open"),
        lpFile: PCWSTR(path.as_ptr()),
        lpParameters: PCWSTR(parameters.as_ptr()),
        nShow: SW_SHOWNORMAL.0,
        ..Default::default()
    };
    if let Err(e) = unsafe { ShellExecuteExW(&mut info) } {
        return if e.code() == ERROR_CANCELLED.to_hresult() {
            Failure::Cancelled
        } else {
            goodgood_core::diagnostics::warn(
                "update installer ShellExecuteExW",
                format!(
                    "{}; path={}",
                    goodgood_core::diagnostics::code(e.code().0 as u32),
                    goodgood_core::diagnostics::path(&ready.path)
                ),
            );
            Failure::system(&e)
        };
    }
    drop(pinned);
    // std::process::exit skips RunEvent::Exit.
    crate::commands::shutdown_dump(app.state::<crate::AppState>());
    crate::window_state::flush();
    crate::release_power_rules();
    crate::stop_network_session();
    crate::frontend::flush_preferences();
    log::logger().flush();
    std::process::exit(0);
}

/// Replaces the running portable executable with the verified download and
/// reopens GoodGood from the same place. The running image is renamed aside,
/// the new file takes its name, and the relaunched app removes the old one.
fn install_portable(
    app: &Host,
    ready: Ready,
    relaunch_hidden: Option<&Path>,
) -> Result<(), InstallError> {
    let failure = |app: &Host, message: String, changed: bool| {
        update_status(app, |inner| {
            inner.install_failed(changed, Some(message.clone()));
        });
        InstallError::failed(message)
    };
    let current = match std::env::current_exe() {
        Ok(path) => path,
        Err(e) => {
            return Err(failure(
                app,
                tr!("updater.portableFailed", error = e),
                false,
            ));
        }
    };
    let bytes = match fs::read(&ready.path) {
        Ok(bytes) => bytes,
        Err(e) => {
            goodgood_core::diagnostics::file_failure("update executable read", &ready.path, &e);
            return Err(failure(app, tr!("updater.portableFailed", error = e), true));
        }
    };
    if verify_signed(&bytes, &ready.signature, &pubkey(app), &ready.version).is_err() {
        return Err(failure(app, tr!("updater.keptChanged"), true));
    }
    let file_name = current
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| "goodgood.exe".into());
    let backup = current.with_file_name(format!("{file_name}.old"));
    let temporary = current.with_file_name(format!("{file_name}.new"));
    let update_marker = update_marker_path(app);
    if let Some(marker) = &update_marker {
        mark_update(marker);
    }
    let result = (|| -> Result<(), std::io::Error> {
        let _ = fs::remove_file(&backup);
        fs::rename(&current, &backup)?;
        if let Err(e) = fs::write(&temporary, &bytes).and_then(|_| fs::rename(&temporary, &current))
        {
            let _ = fs::remove_file(&temporary);
            let _ = fs::rename(&backup, &current);
            return Err(e);
        }
        // Wait for this process to exit so the single-instance mutex is free.
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let line = format!(
            "ping -n 2 127.0.0.1 >nul & \"{}\" {UPDATED_ARG}",
            current.display()
        );
        if let Err(e) = std::process::Command::new("cmd.exe")
            .arg("/C")
            .raw_arg(line)
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()
        {
            let _ = fs::remove_file(&current);
            let _ = fs::rename(&backup, &current);
            return Err(e);
        }
        Ok(())
    })();
    match result {
        Ok(()) => {
            log::info!("portable update started");
            crate::commands::shutdown_dump(app.state::<crate::AppState>());
            crate::window_state::flush();
            crate::release_power_rules();
            crate::stop_network_session();
            crate::frontend::flush_preferences();
            log::logger().flush();
            std::process::exit(0);
        }
        Err(e) => {
            if let Some(marker) = &relaunch_hidden {
                let _ = fs::remove_file(marker);
            }
            if let Some(marker) = &update_marker {
                let _ = fs::remove_file(marker);
            }
            goodgood_core::diagnostics::warn(
                "portable update replace",
                format!(
                    "{}; path={}",
                    goodgood_core::diagnostics::io(&e),
                    goodgood_core::diagnostics::path(&current)
                ),
            );
            Err(failure(
                app,
                tr!("updater.portableFailed", error = e),
                false,
            ))
        }
    }
}

/// The previous portable executable, left beside the new one while it exited.
fn cleanup_portable_backup() {
    let Ok(exe) = std::env::current_exe() else {
        return;
    };
    let Some(name) = exe
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
    else {
        return;
    };
    let _ = fs::remove_file(exe.with_file_name(format!("{name}.old")));
}

/// Whether the app was relaunched by an update started from the tray; clears the marker.
pub fn take_relaunch_hidden(app: &Host) -> bool {
    app.path()
        .app_local_data_dir()
        .map(|dir| fs::remove_file(dir.join(RELAUNCH_HIDDEN)).is_ok())
        .unwrap_or(false)
}

/// Opens the release page of `version` (the standalone exe updates by hand).
pub fn open_release_page(version: &str) -> Result<(), String> {
    if !version
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '+'))
    {
        return Err(tr!("updater.invalidVersion"));
    }
    crate::shell::open_url(&format!("{REPO}/releases/tag/v{version}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_installer_and_its_folders_are_pinned_and_reparse_points_refused() {
        let root =
            std::env::temp_dir().join(format!("goodgood-updater-pin-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let updates = root.join("updates");
        fs::create_dir_all(&updates).unwrap();
        let installer = updates.join("setup.exe");
        fs::write(&installer, b"installer").unwrap();
        let pinned = PinnedInstaller::open(&installer).unwrap();
        assert!(fs::rename(&installer, updates.join("moved.exe")).is_err());
        assert!(fs::rename(&updates, root.join("moved")).is_err());
        drop(pinned);

        let target = root.join("target.exe");
        fs::write(&target, b"installer").unwrap();
        let link = root.join("link.exe");
        if std::os::windows::fs::symlink_file(&target, &link).is_ok() {
            assert!(PinnedInstaller::open(&link).is_err());
        }
        let real = root.join("real");
        fs::create_dir(&real).unwrap();
        fs::write(real.join("setup.exe"), b"installer").unwrap();
        let junction = root.join("junction");
        if std::os::windows::fs::symlink_dir(&real, &junction).is_ok() {
            assert!(PinnedInstaller::open(&junction.join("setup.exe")).is_err());
        }
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn the_update_dot_follows_pending_states_and_skipped_versions() {
        for state in ["available", "downloading", "ready", "installing"] {
            assert!(update_dot(state, Some("2027.2.0"), ""), "{state}");
            assert!(update_dot(state, Some("2027.2.0"), "2027.1.0"), "{state}");
            assert!(!update_dot(state, Some("2027.2.0"), "2027.2.0"), "{state}");
            assert!(!update_dot(state, None, ""), "{state} without version");
            assert!(!update_dot(state, Some(""), ""), "{state} empty version");
        }
        for state in ["disabled", "idle", "checking", "upToDate", "error", ""] {
            assert!(!update_dot(state, Some("2027.2.0"), ""), "{state}");
        }
        // A skipped version does not hide a different newer version.
        assert!(update_dot("ready", Some("2027.2.0"), "2027.1.0"));
    }

    #[test]
    fn copies_of_the_installation_update_through_the_installer() {
        let installed = Path::new(r"C:Program FilesGoodGoodgoodgood.exe");
        let portable = Path::new(r"C:Downloadsgoodgood.exe");
        let copy = Path::new(r"C:UsersaAppDataLocaladmingoodgood-admin-1.exe");
        assert!(installed_image(installed, Some(installed), None, false));
        assert!(installed_image(
            Path::new(r"c:program filesgoodgoodGOODGOOD.EXE"),
            Some(installed),
            None,
            false
        ));
        assert!(!installed_image(portable, Some(installed), None, false));
        assert!(!installed_image(portable, None, None, false));
        assert!(installed_image(
            copy,
            Some(installed),
            Some(installed),
            false
        ));
        assert!(!installed_image(
            copy,
            Some(installed),
            Some(portable),
            false
        ));
        assert!(installed_image(copy, None, None, true));
    }

    #[test]
    fn updates_come_directly_from_github() {
        assert_eq!(sources(), vec![ReleaseSource::GitHub]);
        assert_eq!(ReleaseSource::GitHub.label(), "GitHub");
        let manifest = ReleaseSource::GitHub
            .manifest(UpdateChannel::Stable)
            .unwrap();
        assert_eq!(
            manifest.as_str(),
            format!("{REPO}/releases/latest/download/latest.json")
        );
    }

    #[test]
    fn installers_come_from_the_same_release_as_the_manifest() {
        let version = "1.2.3-beta.1";
        let upstream = Url::parse(&format!(
            "{REPO}/releases/download/v{version}/GoodGood_{version}_x64-setup.exe"
        ))
        .unwrap();
        assert_eq!(
            ReleaseSource::GitHub
                .artifact(&upstream, version, false)
                .unwrap(),
            upstream
        );
        assert!(
            ReleaseSource::GitHub
                .artifact(&upstream, "1.2.2", false)
                .is_err()
        );
        let portable = Url::parse(&format!(
            "{REPO}/releases/download/v{version}/GoodGood_{version}_x64.exe"
        ))
        .unwrap();
        assert_eq!(
            ReleaseSource::GitHub
                .artifact(&portable, version, true)
                .unwrap(),
            portable
        );
        for (channel, file) in [
            (UpdateChannel::Stable, "latest.json"),
            (UpdateChannel::Beta, "beta.json"),
        ] {
            assert_eq!(
                ReleaseSource::GitHub.manifest(channel).unwrap().as_str(),
                format!("{REPO}/releases/latest/download/{file}")
            );
            assert_eq!(sources(), vec![ReleaseSource::GitHub]);
        }
    }

    #[test]
    fn kept_installers_have_plain_names() {
        assert_eq!(
            file_name("0.2.0-beta.1", false).as_deref(),
            Some("GoodGood_0.2.0-beta.1_x64-setup.exe")
        );
        assert_eq!(
            file_name("0.2.0-beta.1", true).as_deref(),
            Some("GoodGood_0.2.0-beta.1_x64.exe")
        );
        assert_eq!(file_name("../x", false), None);
        assert_eq!(file_name("1.0\\x", false), None);
        assert_eq!(file_name("", false), None);
    }

    // Signed with a throwaway key, never a release key.
    const TEST_KEY: &str = "dW50cnVzdGVkIGNvbW1lbnQ6IG1pbmlzaWduIHB1YmxpYyBrZXk6IEYzMTAwRjE2MTYxMzAxQUIKUldTckFSTVdGZzhROHkyYnA0L2RWakJvN3RITzlvOUlNQm5Ub1NwQXhTbWdjVnZFTGljdTVlc1AK";
    const DATA: &[u8] = b"goodgood signed data";
    /// `DATA`, signed for version 1.2.3.
    const DATA_SIG: &str = "dW50cnVzdGVkIGNvbW1lbnQ6IHNpZ25hdHVyZSBmcm9tIHJzaWduIHNlY3JldCBrZXkKUlVTckFSTVdGZzhROCtSQzJSZ3hFTzNMR0xEdzlOU3VtejlEOWVzaEdOVitOT0x2MXpEY0VrQUwxVVpMbFJlVytDbnVPTG1KWDRDRHB5RWJNZHBKaHFXVGExMS9CYzEyTlF3PQp0cnVzdGVkIGNvbW1lbnQ6IHRpbWVzdGFtcDoxNzkyMTg2NDc3CWZpbGU6ZGF0YS5iaW4JdmVyc2lvbjoxLjIuMwpiYnZpeDVWR0lPcFJzYldkUlp0RmZjcXhUVFJKa0tWRGxLalVQNmMxSU0yL0VXZHV0VlIvV1NqM2dVKy9QR2xURll3cHFpR1hjMU9NZTczenpmWUpEdz09Cg==";
    /// `DATA`, signed without a version.
    const DATA_SIG_UNVERSIONED: &str = "dW50cnVzdGVkIGNvbW1lbnQ6IHNpZ25hdHVyZSBmcm9tIHJzaWduIHNlY3JldCBrZXkKUlVTckFSTVdGZzhRODF0OG82TFRVSDcrN2RTWGlTQ1hmQXlvTUExOVZUZ0szWmovdHY2R3M1RnBwTzYydXNrYXJoY1NsZ2t3SnZEbEx1UVhYVDZsSjdkbW1INVlWYXNTL3djPQp0cnVzdGVkIGNvbW1lbnQ6IHRpbWVzdGFtcDoxNzkyMTg2NDgwCWZpbGU6ZGF0YS5iaW4KeERIblhvQzBSRHBhV0pBdnVWVXNBbHlQb3JkUytTUjV0dWFJRCtLRjRGUG1wUStGY01LaGM5eWd3OVk2NDllRGcxVVc3Nmo4RVA4TkFnaU8wa0I5QUE9PQo=";
    const NOTES: &str = r####"{"version":"1.2.3","releases":[{"version":"1.2.3","date":"2026-10-20","notes":"### Fixes\n\n- A fix"},{"version":"1.2.2","date":"2026-10-01","notes":"- Older"}]}"####;
    /// `NOTES`, signed for version 1.2.3.
    const NOTES_SIG: &str = "dW50cnVzdGVkIGNvbW1lbnQ6IHNpZ25hdHVyZSBmcm9tIHJzaWduIHNlY3JldCBrZXkKUlVTckFSTVdGZzhRODFWdjJEUUlLbTJaVXBlUGtDOGNBRFJETDFLbVV6SXlZaENRQ0R0S3UyamdWMnR2MzFBemMrZVRZVFF3QjZsOStQYXdQcE9pZlArL2hXNGxIamd1S2dVPQp0cnVzdGVkIGNvbW1lbnQ6IHRpbWVzdGFtcDoxNzkyMTg2NDkxCWZpbGU6bm90ZXMuanNvbgl2ZXJzaW9uOjEuMi4zCk1GaG9OcFNrNUs0UUJCb0s2bGZaWUdvZjlZczZEOUdxSnFBT2trRUVSR3FEeG9HNWFYOVZraVRjYjNHcy9sY0tiREZPeDVzbHh4QnArNGtIR1B0c0JnPT0K";

    #[test]
    fn signatures_cover_the_data_and_the_version() {
        assert!(verify_signed(DATA, DATA_SIG, TEST_KEY, "1.2.3").is_ok());
        assert!(verify_signed(DATA, DATA_SIG, TEST_KEY, "v1.2.3").is_ok());
        assert!(verify_signed(b"goodgood signed datA", DATA_SIG, TEST_KEY, "1.2.3").is_err());
        // Another version's signature cannot vouch for this one.
        assert!(verify_signed(DATA, DATA_SIG, TEST_KEY, "1.2.4").is_err());
        assert!(verify_signed(DATA, DATA_SIG_UNVERSIONED, TEST_KEY, "1.2.3").is_err());
        assert!(verify_signed(DATA, "not base64", TEST_KEY, "1.2.3").is_err());
    }

    #[test]
    fn release_notes_show_only_when_signed() {
        let signed = SignedNotes {
            release_notes: NOTES.into(),
            signature: NOTES_SIG.into(),
        };
        let releases = open_notes(&signed, TEST_KEY, "1.2.3").unwrap();
        assert_eq!(releases.len(), 2);
        assert_eq!(releases[0].version, "1.2.3");
        assert_eq!(releases[1].notes, "- Older");
        assert!(open_notes(&signed, TEST_KEY, "1.2.4").is_err());

        let altered = SignedNotes {
            release_notes: NOTES.replace("A fix", "A fiX"),
            signature: NOTES_SIG.into(),
        };
        assert!(open_notes(&altered, TEST_KEY, "1.2.3").is_err());
        // Altered notes take the unsigned text beside them down too.
        assert_eq!(
            notes_for(Some(&altered), Some("plain".into()), TEST_KEY, "1.2.3"),
            (None, None)
        );
        assert_eq!(
            notes_for(None, Some("plain".into()), TEST_KEY, "1.2.3"),
            (None, Some("plain".into()))
        );

        let manifest = serde_json::json!({
            "version": "1.2.3",
            "goodgood": { "releaseNotes": NOTES, "signature": NOTES_SIG },
        });
        let found = signed_notes(&manifest).unwrap();
        assert_eq!(found.release_notes, NOTES);
        assert!(signed_notes(&serde_json::json!({ "version": "1.2.3" })).is_none());
    }

    #[test]
    fn release_notes_carry_their_translations() {
        let payload: NotesPayload = serde_json::from_str(
            r#"{"version":"1.2.3","releases":[
                {"version":"1.2.3","date":"2026-10-21","notes":"- 수정","translations":{"en-US":"- A fix"}},
                {"version":"1.2.2","date":"2026-10-12","notes":"- 이전 버전"}
            ]}"#,
        )
        .unwrap();
        assert_eq!(payload.releases[0].translations["en-US"], "- A fix");
        // Notes signed before translations existed still read.
        assert!(payload.releases[1].translations.is_empty());
        // The interface gets them; an entry without any has no field for them.
        let sent = serde_json::to_value(&payload.releases).unwrap();
        assert_eq!(sent[0]["translations"]["en-US"], "- A fix");
        assert!(sent[1].get("translations").is_none());
    }

    #[test]
    fn the_log_gets_fixed_words_in_any_interface_language() {
        // The dialog's text (`describe`) is in the interface language; the log
        // classifies the error itself.
        for (error, logged) in [
            (Error::MissingSignedVersion, SIGNATURE),
            (Error::Minisign, SIGNATURE),
            (Error::ReleaseNotFound, "not found"),
        ] {
            assert_eq!(cause(&error), logged);
        }
        assert_eq!(
            verify_signed(DATA, DATA_SIG, TEST_KEY, "1.2.4"),
            Err(SIGNATURE)
        );
        let altered = SignedNotes {
            release_notes: NOTES.replace("A fix", "A fiX"),
            signature: NOTES_SIG.into(),
        };
        assert_eq!(
            open_notes(&altered, TEST_KEY, "1.2.3").err(),
            Some(SIGNATURE)
        );

        // An installer that did not start: its error code, never the system's
        // message around it.
        let Failure::Other { logged, .. } = Failure::io(&std::io::Error::from_raw_os_error(5))
        else {
            panic!("an io error is another failure");
        };
        assert_eq!(logged, "access denied (os error 5)");
        let e = windows::core::Error::from_hresult(windows::core::HRESULT(0x8007_0002_u32 as i32));
        let Failure::Other { logged, .. } = Failure::system(&e) else {
            panic!("a Windows error is another failure");
        };
        assert_eq!(logged, "not found (os error 2)");
    }

    fn ready(version: &str) -> Inner {
        let mut inner = Inner::new(UpdateStatus {
            state: "ready",
            version: Some(version.into()),
            ..Default::default()
        });
        inner.ready = Some(Ready {
            version: version.into(),
            path: PathBuf::from(version),
            signature: String::new(),
            portable: false,
        });
        inner
    }

    #[test]
    fn a_check_drops_what_it_finds_after_a_channel_switch_and_looks_again() {
        let mut inner = ready("0.2.0");
        let first = inner.begin_check().unwrap();
        assert_eq!(inner.begin_check(), None, "one check at a time");
        // Switching channels while it fetches: the kept update goes, and the
        // check's result for the old channel no longer applies.
        assert!(inner.reset());
        assert!(inner.ready.is_none());
        assert_eq!(inner.status.state, "checking");
        assert!(!inner.current(first));
        // It runs again for the new channel, then ends.
        let second = inner.end_check(first).unwrap();
        assert!(inner.current(second));
        assert_eq!(inner.end_check(second), None);
        assert_eq!(inner.begin_check(), Some(second));
        assert_eq!(inner.end_check(second), None);
        // With no check running, a reset just goes idle.
        assert!(inner.reset());
        assert_eq!(inner.status.state, "idle");
    }

    #[test]
    fn checks_and_resets_leave_a_starting_installer_alone() {
        let mut inner = ready("0.2.0");
        let generation = inner.begin_check().unwrap();
        let installing = inner.start_install().unwrap();
        assert_eq!(installing.version, "0.2.0");
        assert_eq!(inner.status.state, "installing");
        assert!(inner.start_install().is_none(), "installing already");
        // A newer release found by the quiet check meanwhile is not applied,
        // nor taken as the offer to fall back to.
        assert!(!inner.current(generation));
        assert!(!inner.reset());
        assert_eq!(inner.end_check(generation), None);
        // The administrator prompt declined: the same update offered again.
        inner.install_failed(false, None);
        assert_eq!(inner.status.state, "ready");
        assert_eq!(inner.status.version.as_deref(), Some("0.2.0"));
        assert_eq!(inner.ready.as_ref().unwrap().version, "0.2.0");
        // Only an installing state is ended by the install.
        inner.install_failed(true, Some("changed".into()));
        assert_eq!(inner.status.state, "ready");
        inner.start_install().unwrap();
        inner.install_failed(true, Some("changed".into()));
        assert_eq!(inner.status.state, "error");
        assert!(inner.ready.is_none());
    }

    #[test]
    fn an_update_marker_is_only_taken_as_under_way_while_fresh() {
        let path = std::env::temp_dir().join(format!(
            "goodgood-update-marker-{}.json",
            std::process::id()
        ));
        let now = 1_796_365_925_000;
        let _ = fs::remove_file(&path);
        assert!(!update_underway_at(&path, now));
        fs::write(&path, format!("{}", now - 1000)).unwrap();
        assert!(update_underway_at(&path, now));
        // The relaunched app clears it; a crash leaves it, but not forever.
        fs::write(&path, format!("{}", now - UPDATE_WINDOW_MS)).unwrap();
        assert!(!update_underway_at(&path, now));
        fs::write(&path, format!("{}", now + 1000)).unwrap();
        assert!(!update_underway_at(&path, now));
        fs::write(&path, b"not a time").unwrap();
        assert!(!update_underway_at(&path, now));
        fs::remove_file(&path).unwrap();
    }

    #[test]
    fn versions_compare_as_semver() {
        assert!(newer("0.2.0", "0.1.0"));
        assert!(newer("0.2.0", "0.2.0-beta.2"));
        assert!(newer("0.2.0-beta.10", "0.2.0-beta.2"));
        assert!(!newer("0.1.0", "0.1.0"));
        assert!(!newer("0.1.0", "0.2.0"));
        assert!(!newer("x", "0.1.0"));
    }

    #[test]
    fn versions_compare_as_calver() {
        assert!(newer("2026.11.1", "2026.11.0"));
        assert!(newer("2026.12.0", "2026.11.5"));
        assert!(newer("2026.11.0", "0.5.0"));
        assert!(!newer("2026.11.0-rc.1", "2026.11.0"));
        assert!(!newer("2026.11.0", "2026.11.0"));
    }
}
