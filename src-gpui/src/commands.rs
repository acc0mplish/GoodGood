use std::collections::HashMap;
use std::os::windows::process::CommandExt;
use std::sync::{Arc, Condvar, Mutex, atomic::AtomicBool};
use std::time::{Duration, Instant};

use crate::native_runtime::State;

use goodgood_core::actions::{
    self, ActionError, IoPriority, MemoryPriority, Priority, TreeKillReport,
};
use goodgood_core::connections::{self, Connection};
use goodgood_core::details::{self, ProcessDetails};
use goodgood_core::disk_usage::{FolderListing, FolderTree, ScanError};
use goodgood_core::docker::{ContainerView, Shared as DockerState};
use goodgood_core::filelock::{self, LockReport};
use goodgood_core::hardware::disk_details::guard::{Begin, Guard};
use goodgood_core::hardware::disk_details::{DiskDetails, DiskQuery, DiskQueryState};
use goodgood_core::history::{
    self as core_history, HistoryMemoryTrends, HistoryMoment, HistoryPoint, HistoryUsage,
};
use goodgood_core::inspect::{self, InspectReply};
use goodgood_core::installed_apps::{self, FolderApps, InstalledApps};
use goodgood_core::rules::events::EventsView;
use goodgood_core::rules::preview::{self, CurrentProcess, RulePreview};
use goodgood_core::rules::{ProcessRule, RuleEngine, RuleStats};
use goodgood_core::services::{ServiceAction, ServiceDependencies, ServiceInfo, StartType};
use goodgood_core::startup::{self, StartupItem};
use goodgood_core::tr;
use goodgood_service::{Operation, OutdatedReason, Reply, Routed, ServiceStatus};
use serde::{Deserialize, Serialize};

use crate::hotkey::HotkeyError;
use crate::sampler::Control;
use crate::settings::{
    BACKGROUND_INTERVALS, Language, MONITOR_OPACITIES, Reading, ReadingStyle, SettingsStore,
    SettingsView, TaskbarContrast, TaskbarPlace, TaskbarStyle, Theme, TopProcessMetric, TrayIcon,
    TrayMenu, UpdateChannel, normalize_hex_color,
};
use crate::updater::{self, UpdateStatus};
use crate::{AppState, HistoryDir, Latest, shell};

pub(crate) mod autostart;
pub(crate) mod devices;
pub(crate) mod editors;
pub(crate) mod evidence;
pub(crate) mod explorer_menu;
pub(crate) mod history;
pub(crate) mod logs;
pub(crate) mod print;
pub(crate) mod report;

/// Reads the user or system environment variables for the editor.
pub fn env_editor_load(
    host: crate::native_runtime::Host,
    scope: String,
) -> Result<serde_json::Value, goodgood_core::editors::EditorError> {
    editors::env_load(&host, scope)
}

/// Checks PATH entries: empty items, duplicates, quotes, unresolved
/// variables and missing directories.
pub fn env_editor_path_issues(
    entries: Vec<String>,
    variables: serde_json::Value,
) -> Result<serde_json::Value, goodgood_core::editors::EditorError> {
    editors::env_path_issues(entries, variables)
}

/// Saves a draft. System variables ask for elevation through UAC only when
/// the current token is not elevated.
pub fn env_editor_save(
    host: crate::native_runtime::Host,
    scope: String,
    original: serde_json::Value,
    draft: serde_json::Value,
) -> Result<serde_json::Value, goodgood_core::editors::EditorError> {
    editors::env_save(&host, scope, original, draft)
}

/// Restores one environment backup after backing up the current state.
pub fn env_editor_restore(
    host: crate::native_runtime::Host,
    scope: String,
    file: String,
) -> Result<serde_json::Value, goodgood_core::editors::EditorError> {
    editors::env_restore(&host, scope, file)
}

pub fn env_editor_backups(
    host: crate::native_runtime::Host,
    scope: String,
) -> Result<serde_json::Value, goodgood_core::editors::EditorError> {
    editors::env_backups(&host, scope)
}

pub fn env_editor_backup(
    host: crate::native_runtime::Host,
    scope: String,
    file: String,
) -> Result<serde_json::Value, goodgood_core::editors::EditorError> {
    editors::env_backup(&host, scope, file)
}

/// Reads the hosts file without elevation, keeping its encoding and endings.
pub fn hosts_editor_load(
    host: crate::native_runtime::Host,
) -> Result<serde_json::Value, goodgood_core::editors::EditorError> {
    editors::hosts_load(&host)
}

/// Saves hosts, backing up first and asking for elevation through UAC.
pub fn hosts_editor_save(
    host: crate::native_runtime::Host,
    document: serde_json::Value,
    expected_raw_hex: Option<String>,
    overwrite: bool,
) -> Result<serde_json::Value, goodgood_core::editors::EditorError> {
    editors::hosts_save(&host, document, expected_raw_hex, overwrite)
}

pub fn hosts_editor_restore(
    host: crate::native_runtime::Host,
    file: String,
) -> Result<serde_json::Value, goodgood_core::editors::EditorError> {
    editors::hosts_restore(&host, file)
}

pub fn hosts_editor_backups(
    host: crate::native_runtime::Host,
) -> Result<serde_json::Value, goodgood_core::editors::EditorError> {
    editors::hosts_backups(&host)
}

pub fn hosts_editor_backup(
    host: crate::native_runtime::Host,
    file: String,
) -> Result<serde_json::Value, goodgood_core::editors::EditorError> {
    editors::hosts_backup(&host, file)
}

pub fn desktop_shell() -> Option<crate::explorer::Identity> {
    crate::explorer::current()
}

pub fn restart_explorer(pid: u32, create_time: i64) -> Result<(), crate::explorer::RestartError> {
    crate::explorer::restart(pid, create_time)
}

pub fn run_task(
    app: crate::native_runtime::Host,
    command: String,
    elevated: bool,
) -> Result<(), crate::tasks::TaskError> {
    let owner = app
        .get_window("main")
        .and_then(|w| w.hwnd().ok())
        .map_or(0, |h| h.0 as usize);
    crate::tasks::launch(owner, command, elevated)
}

/// Opens Control Panel's User Accounts, as Task Manager's "Manage user
/// accounts" does. Started with the desktop's rights also when GoodGood is
/// elevated: Control Panel asks for elevation where a change needs it.
pub fn open_user_accounts(app: crate::native_runtime::Host) -> Result<(), crate::tasks::TaskError> {
    let owner = app
        .get_window("main")
        .and_then(|w| w.hwnd().ok())
        .map_or(0, |h| h.0 as usize);
    crate::tasks::launch(
        owner,
        "control.exe /name Microsoft.UserAccounts".into(),
        false,
    )
}

/// Signs a user out of the sessions the process list showed for them. Acts
/// with GoodGood's own rights: another user's session needs an elevated GoodGood.
pub fn sign_out_user(
    state: State<'_, AppState>,
    user: String,
    domain: String,
    sessions: Vec<u32>,
) -> Result<(), ActionError> {
    let result = action_result(
        "sign out user",
        "local",
        goodgood_core::sessions::sign_out(&user, &domain, &sessions),
    );
    state.sampler.send(Control::Refresh);
    result
}

pub fn task_manager_status() -> Result<goodgood_service::taskmgr::Status, String> {
    goodgood_service::taskmgr::status()
}

pub fn open_native_task_manager() -> Result<(), String> {
    goodgood_service::taskmgr::open_native()
}

pub fn manage_task_manager(action: String) -> Result<goodgood_service::taskmgr::Status, String> {
    goodgood_service::taskmgr::manage(&action).map_err(|failure| {
        log::warn!(
            "task manager {} failed {}",
            goodgood_core::diagnostics::action(&action),
            failure.log()
        );
        failure.message
    })
}

pub fn task_manager_ready(app: crate::native_runtime::Host) {
    for completion in goodgood_service::taskmgr::ready::complete() {
        if completion.should_show() {
            shell::show_main(&app);
            crate::TASKMGR_COMPLETED.store(true, std::sync::atomic::Ordering::Release);
        }
        completion.acknowledge();
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AppInfo {
    /// The release version, for comparisons.
    version: &'static str,
    /// The version shown: a build that is not of a release adds its commit
    /// (`build-support/build-version.rs`).
    build: &'static str,
    build_kind: goodgood_app::config::BuildKind,
    windows: Option<&'static str>,
    elevated: bool,
    /// Relaunched by the installer of an update.
    updated: bool,
    /// Started by the task manager replacement: the system may be struggling,
    /// so the UI holds back what is not urgent.
    task_manager: bool,
    /// The standalone exe of a release or test build, which the interface
    /// tells what it lacks beside the installed version. Not a development
    /// build: it is no download either.
    portable: bool,
}

pub fn ai_access_status(
    app: crate::native_runtime::Host,
    retry: Option<bool>,
) -> goodgood_app::automation::protocol::AccessStatus {
    if retry == Some(true) {
        crate::automation::apply(&app, true);
    }
    crate::automation::status(&app)
}

/// Records the user's acceptance or rejection of an AI process action
/// proposal. The bridge polling the proposal reads the decision next; the
/// outcome says whether the decision was recorded, or the proposal expired.
pub fn ai_action_decide(
    id: String,
    accepted: bool,
) -> goodgood_app::automation::protocol::DecisionOutcome {
    crate::automation::decide(&id, accepted)
}

pub fn app_info(app: crate::native_runtime::Host) -> AppInfo {
    let state = app.state::<AppState>();
    AppInfo {
        version: env!("CARGO_PKG_VERSION"),
        build: env!("GOODGOOD_VERSION"),
        build_kind: goodgood_app::config::build_kind(
            env!("GOODGOOD_VERSION"),
            cfg!(debug_assertions),
        ),
        windows: crate::diagnostics::windows_version(),
        elevated: state.elevated,
        updated: std::env::args().any(|a| a == updater::UPDATED_ARG),
        task_manager: state.task_manager_start,
        portable: !cfg!(debug_assertions) && updater::status(&app).portable,
    }
}

pub fn set_interval(state: State<'_, AppState>, ms: u64) {
    let ms = ms.clamp(250, 10_000);
    state
        .sampler
        .send(Control::SetInterval(Duration::from_millis(ms)));
}

pub fn set_paused(state: State<'_, AppState>, paused: bool) {
    state.sampler.send(Control::SetPaused(paused));
}

pub fn process_details(pid: u32, path: Option<String>) -> ProcessDetails {
    details::query(pid, path.as_deref())
}

/// Checks a program file's signature, on the caller's worker thread.
pub fn check_signature(
    state: State<'_, AppState>,
    path: String,
) -> goodgood_core::signatures::Signature {
    (*state.signatures.check(&path)).clone()
}

/// Whether the programs that processes run have their signatures checked in
/// the background.
pub fn set_signature_checks(state: State<'_, AppState>, enabled: bool) {
    state
        .signatures
        .set_enabled(enabled && state.signature_checks);
}

/// Whether samples carry the sockets each process listens on. Turning the
/// column off stops reading the endpoint tables.
pub fn set_listening_ports(state: State<'_, AppState>, enabled: bool) {
    state
        .listening_ports
        .store(enabled, std::sync::atomic::Ordering::Relaxed);
}

/// Runs the window aimer until a window is chosen, the user cancels or the
/// aimer times out. Runs on the request's worker thread.
pub fn pick_window() -> crate::window_pick::PickResult {
    crate::window_pick::pick()
}

/// Cancellation and completion of the memory dump being written.
///
/// The interface creates a fresh flag before it asks for a dump, so a cancel
/// pressed before the worker starts is kept. On a normal exit the quit
/// handler cancels the current dump and waits briefly for its partial file
/// to be removed.
#[derive(Default)]
pub struct DumpCancel {
    state: Mutex<DumpCancelState>,
    finished: Condvar,
}

#[derive(Default)]
struct DumpCancelState {
    flag: Option<Arc<AtomicBool>>,
    /// Whether a dump was asked for and has not reported that it finished.
    active: bool,
}

impl DumpCancel {
    fn lock(&self) -> std::sync::MutexGuard<'_, DumpCancelState> {
        self.state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Starts a new dump with a fresh, uncancelled flag.
    fn begin(&self) -> Arc<AtomicBool> {
        let mut state = self.lock();
        let flag = Arc::new(AtomicBool::new(false));
        state.flag = Some(flag.clone());
        state.active = true;
        flag
    }

    /// The cancellation flag of the current dump.
    fn flag(&self) -> Arc<AtomicBool> {
        self.lock()
            .flag
            .get_or_insert_with(|| Arc::new(AtomicBool::new(false)))
            .clone()
    }

    fn cancel(&self) {
        if let Some(flag) = &self.lock().flag {
            flag.store(true, std::sync::atomic::Ordering::Release);
        }
    }

    fn finish(&self) {
        let mut state = self.lock();
        state.active = false;
        self.finished.notify_all();
    }

    /// Cancels the current dump and waits up to `timeout` for its worker to
    /// clean up.
    fn shutdown(&self, timeout: Duration) {
        self.cancel();
        let deadline = Instant::now() + timeout;
        let mut state = self.lock();
        while state.active {
            let now = Instant::now();
            if now >= deadline {
                break;
            }
            let (guard, _) = self
                .finished
                .wait_timeout(state, deadline - now)
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            state = guard;
        }
        // Several exit paths call this in turn: only the first one waits.
        state.active = false;
    }
}

/// Marks the dump finished when its worker leaves `create_dump`.
struct DumpGuard<'a>(&'a DumpCancel);

impl Drop for DumpGuard<'_> {
    fn drop(&mut self) {
        self.0.finish();
    }
}

/// Creates the cancellation flag for a new dump before the interface sends
/// `create_dump`, so a cancel pressed meanwhile is not overwritten.
pub fn begin_dump(state: State<'_, AppState>) {
    let _ = state.dump_cancel.begin();
}

/// Cancels the current dump on a normal exit and waits at most two seconds
/// for its partial file to be removed.
pub fn shutdown_dump(state: State<'_, AppState>) {
    state.dump_cancel.shutdown(Duration::from_secs(2));
}

/// One folder-size scan for the volume usage dialog. Starting a new scan or
/// closing the dialog cancels the previous one; a finished tree stays in
/// memory only while its dialog is open.
#[derive(Clone, Default)]
pub struct FolderUsage {
    state: Arc<Mutex<FolderUsageState>>,
}

#[derive(Default)]
struct FolderUsageState {
    token: Option<u64>,
    cancel: Option<Arc<AtomicBool>>,
    tree: Option<Arc<FolderTree>>,
}

impl FolderUsage {
    fn lock(&self) -> std::sync::MutexGuard<'_, FolderUsageState> {
        self.state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Registers `token` with a fresh flag, cancelling an earlier scan. If the
    /// same token is already registered (a cancel pressed before its worker
    /// starts), its flag is kept so that cancel is not lost.
    fn begin(&self, token: u64) -> Arc<AtomicBool> {
        let mut state = self.lock();
        if state.token == Some(token)
            && let Some(cancel) = &state.cancel
        {
            return cancel.clone();
        }
        if let Some(cancel) = &state.cancel {
            cancel.store(true, std::sync::atomic::Ordering::Release);
        }
        let cancel = Arc::new(AtomicBool::new(false));
        state.token = Some(token);
        state.cancel = Some(cancel.clone());
        state.tree = None;
        cancel
    }

    fn finish(&self, token: u64, tree: Option<FolderTree>) -> bool {
        let mut state = self.lock();
        if state.token != Some(token) {
            return false;
        }
        state.cancel = None;
        state.tree = tree.map(Arc::new);
        true
    }

    fn cancel(&self, token: u64) {
        let state = self.lock();
        if state.token == Some(token)
            && let Some(cancel) = &state.cancel
        {
            cancel.store(true, std::sync::atomic::Ordering::Release);
        }
    }

    fn close(&self, token: u64) {
        let mut state = self.lock();
        if state.token != Some(token) {
            return;
        }
        if let Some(cancel) = &state.cancel {
            cancel.store(true, std::sync::atomic::Ordering::Release);
        }
        state.token = None;
        state.cancel = None;
        state.tree = None;
    }

    fn children(&self, token: u64, node: u64) -> Result<FolderListing, String> {
        let tree = {
            let state = self.lock();
            if state.token != Some(token) {
                return Err("staleScan".into());
            }
            state
                .tree
                .clone()
                .ok_or_else(|| "scanNotReady".to_owned())?
        };
        tree.listing(node).ok_or_else(|| "missingFolder".into())
    }
}

/// Starts scanning a volume's folder sizes on its own thread. Progress and
/// completion arrive as `folder-usage-progress` and `folder-usage-done`
/// events carrying the dialog's `token`.
pub fn start_folder_usage(
    app: crate::native_runtime::Host,
    state: State<'_, AppState>,
    letter: String,
    token: u64,
) -> Result<(), String> {
    let upper = letter.to_ascii_uppercase();
    let bytes = upper.as_bytes();
    if bytes.len() != 2 || !bytes[0].is_ascii_uppercase() || bytes[1] != b':' {
        return Err(tr!("host.invalidDrive"));
    }
    let usage = state.folder_usage.clone();
    let cancel = usage.begin(token);
    let finished = usage.clone();
    let worker_app = app.clone();
    let worker_letter = upper.clone();
    let spawned = std::thread::Builder::new()
        .name("folder-usage".into())
        .spawn(move || {
            let mut last_emit = Instant::now()
                .checked_sub(Duration::from_secs(1))
                .unwrap_or_else(Instant::now);
            let mut report = |progress: goodgood_core::disk_usage::ScanProgress| {
                let now = Instant::now();
                if now.duration_since(last_emit) < Duration::from_millis(120) {
                    return;
                }
                last_emit = now;
                let _ = worker_app.emit(
                    "folder-usage-progress",
                    serde_json::json!({
                        "token": token,
                        "bytes": progress.bytes,
                        "files": progress.files,
                        "dirs": progress.dirs,
                        "denied": progress.denied,
                        "reparse": progress.reparse,
                    }),
                );
            };
            let result =
                goodgood_core::disk_usage::scan_volume(&worker_letter, &cancel, &mut report);
            let (cancelled, error) = match result {
                Ok(tree) => {
                    let summary = tree.summary();
                    let stored = finished.finish(token, Some(tree));
                    let _ = worker_app.emit(
                        "folder-usage-done",
                        serde_json::json!({
                            "token": token,
                            "letter": worker_letter,
                            "cancelled": false,
                            "error": serde_json::Value::Null,
                            "summary": summary,
                            "stored": stored,
                        }),
                    );
                    return;
                }
                Err(ScanError::Cancelled) => (true, None),
                Err(ScanError::InvalidVolume) => (false, Some("invalidVolume")),
                Err(ScanError::RootUnavailable) => (false, Some("rootUnavailable")),
            };
            let _ = finished.finish(token, None);
            let _ = worker_app.emit(
                "folder-usage-done",
                serde_json::json!({
                    "token": token,
                    "letter": worker_letter,
                    "cancelled": cancelled,
                    "error": error,
                    "summary": serde_json::Value::Null,
                    "stored": false,
                }),
            );
        });
    if spawned.is_err() {
        let _ = usage.finish(token, None);
        let _ = app.emit(
            "folder-usage-done",
            serde_json::json!({
                "token": token,
                "letter": upper,
                "cancelled": false,
                "error": "scanFailed",
                "summary": serde_json::Value::Null,
                "stored": false,
            }),
        );
    }
    Ok(())
}

/// Registers the dialog's scan token before its worker is requested, so a
/// cancel pressed before the worker starts is kept.
pub fn begin_folder_usage(state: State<'_, AppState>, token: u64) {
    let _ = state.folder_usage.begin(token);
}

/// Asks a volume scan to stop; its partial tree is discarded.
pub fn cancel_folder_usage(state: State<'_, AppState>, token: u64) {
    state.folder_usage.cancel(token);
}

/// Drops a volume scan and its stored tree when its dialog closes.
pub fn close_folder_usage(state: State<'_, AppState>, token: u64) {
    state.folder_usage.close(token);
}

/// One directory of a finished volume scan.
pub fn folder_usage_children(
    state: State<'_, AppState>,
    token: u64,
    node: u64,
) -> Result<FolderListing, String> {
    state.folder_usage.children(token, node)
}

/// The size a memory dump is expected to take and the room on the chosen
/// folder's volume.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DumpInfo {
    pid: u32,
    create_time: i64,
    folder: String,
    expected: u64,
    available: u64,
    required: u64,
    sufficient: bool,
}

/// Prepares a memory dump: the target's estimated size and the destination
/// volume's free space. `folder` defaults to the temporary folder.
pub fn dump_info(
    pid: u32,
    create_time: i64,
    folder: Option<String>,
) -> Result<DumpInfo, goodgood_core::dump::DumpError> {
    let folder = folder.unwrap_or_else(|| std::env::temp_dir().to_string_lossy().into_owned());
    let expected = goodgood_core::dump::estimate(pid, create_time)?;
    let available = goodgood_core::dump::free_space(std::path::Path::new(&folder))?;
    let required = goodgood_core::dump::required_space(expected);
    Ok(DumpInfo {
        pid,
        create_time,
        folder,
        expected,
        available,
        required,
        sufficient: available >= required,
    })
}

/// Writes a full memory dump of a process instance into `folder`. Returns
/// the file's path, or None when cancelled.
pub fn create_dump(
    app: crate::native_runtime::Host,
    state: State<'_, AppState>,
    pid: u32,
    create_time: i64,
    folder: String,
) -> Result<Option<String>, goodgood_core::dump::DumpError> {
    use std::sync::atomic::Ordering;
    let control = &state.dump_cancel;
    let cancel = control.flag();
    let _finished = DumpGuard(control);
    let mut last = None;
    let result = goodgood_core::dump::create_in(
        std::path::Path::new(&folder),
        pid,
        create_time,
        &mut |progress| {
            if cancel.load(Ordering::Acquire) {
                return false;
            }
            let now = Instant::now();
            if last.is_none_or(|at: Instant| now.duration_since(at) >= Duration::from_millis(100)) {
                last = Some(now);
                let _ = app.emit(
                    "dump-progress",
                    serde_json::json!({
                        "pid": pid,
                        "createTime": create_time,
                        "written": progress.written,
                        "total": progress.total,
                    }),
                );
            }
            true
        },
    );
    match result {
        Ok(path) => Ok(Some(path.to_string_lossy().into_owned())),
        Err(goodgood_core::dump::DumpError::Cancelled) => Ok(None),
        Err(error) => Err(error),
    }
}

/// Asks the memory dump being written to stop; its partial file is removed.
pub fn cancel_dump(state: State<'_, AppState>) {
    state.dump_cancel.cancel();
}

/// One tab (`threads`, `handles`, `modules` or `memory`) of the process
/// inspection dialog, read now. It runs on a request thread and with GoodGood's
/// own rights: what cannot be opened comes back as an access state, never as an
/// error. The core opens the process for query only and does not touch it.
pub fn inspect_process(pid: u32, create_time: i64, kind: String) -> InspectReply {
    inspect::inspect(pid, create_time, &kind)
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DiskDetailsResponse {
    #[serde(flatten)]
    details: DiskDetails,
    #[serde(skip_serializing_if = "Option::is_none")]
    smart_history: Option<goodgood_core::hardware::disk_details::smart_history::SmartHistoryView>,
}

/// The per-process audio sessions of the active render endpoints, read with
/// GoodGood's own rights. No audio device or a failed read is an ordinary
/// answer without processes.
pub fn audio_sessions() -> goodgood_core::audio::AudioSnapshot {
    goodgood_core::audio::snapshot()
}

/// Mutes or unmutes the audio sessions of the given processes.
pub fn audio_set_muted(
    pids: Vec<u32>,
    muted: bool,
) -> Result<usize, goodgood_core::audio::AudioError> {
    goodgood_core::audio::set_muted(&pids, muted)
}

/// Sets the volume (0 to 1) of the audio sessions of the given processes.
pub fn audio_set_volume(
    pids: Vec<u32>,
    volume: f32,
) -> Result<usize, goodgood_core::audio::AudioError> {
    goodgood_core::audio::set_volume(&pids, volume)
}

/// Computes a file's SHA-256 on request, streaming it; an unchanged file's
/// digest is reused from memory.
pub fn file_hash(
    path: String,
) -> Result<goodgood_core::file_hash::FileHash, goodgood_core::file_hash::HashError> {
    goodgood_core::file_hash::sha256(&path)
}

/// Opens the VirusTotal lookup page of a SHA-256 digest in the default
/// browser. Only the digest is sent; nothing is uploaded.
pub fn open_virustotal(hash: String) -> Result<(), String> {
    let valid = hash.len() == 64 && hash.bytes().all(|byte| byte.is_ascii_hexdigit());
    if !valid {
        return Err(tr!("app.invalidRequest"));
    }
    shell::open_url(&format!(
        "https://www.virustotal.com/gui/file/{}",
        hash.to_ascii_lowercase()
    ))
}

/// Reads one disk behind the crash guard. `manual` is true only for a read the
/// user asked for; an automatic read stays paused while a marker exists. With
/// history recording on, the day's SMART snapshot and its changes are kept.
pub fn disk_details(
    guard: State<'_, Guard>,
    settings: State<'_, SettingsStore>,
    history: State<'_, HistoryDir>,
    index: u32,
    manual: bool,
) -> Result<DiskDetailsResponse, serde_json::Value> {
    let details = guarded(&guard, index, manual, goodgood_service::disk_details)?;
    let smart_history = if settings.get().history {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as u64;
        goodgood_core::hardware::disk_details::smart_history::record(&history.0, &details, now)
    } else {
        None
    };
    Ok(DiskDetailsResponse {
        details,
        smart_history,
    })
}

/// A read is definitive unless the service query came back `Unavailable`
/// (timeout, refusal or malformed reply); only a definitive read may clear the
/// marker.
fn definitive(details: &DiskDetails) -> bool {
    !details
        .queries
        .iter()
        .any(|q| q.query == DiskQuery::Service && q.state == DiskQueryState::Unavailable)
}

fn guarded(
    guard: &Guard,
    index: u32,
    manual: bool,
    query: impl FnOnce(u32) -> DiskDetails,
) -> Result<DiskDetails, serde_json::Value> {
    match guard.begin(manual, index) {
        Begin::Paused => Err(serde_json::json!({ "code": "readPaused" })),
        Begin::Unwritable(detail) => {
            Err(serde_json::json!({ "code": "guardUnwritable", "detail": detail }))
        }
        Begin::Started(ticket) => {
            // A panic in `query` drops the ticket, which keeps the marker.
            let details = query(index);
            ticket.finish(definitive(&details));
            Ok(details)
        }
    }
}

/// Runs `operation` in the privileged service when one runs for this account,
/// else `local` with GoodGood's own rights. `replied` takes the service's answer,
/// None for one this host does not expect.
fn privileged<T>(
    state: &AppState,
    operation: Operation,
    replied: impl FnOnce(Reply) -> Option<T>,
    local: impl FnOnce() -> Result<T, ActionError>,
) -> Result<T, ActionError> {
    let operation = match &operation {
        Operation::Terminate { .. } => ("terminate process", operation),
        Operation::Priority { .. } => ("set process priority", operation),
        Operation::Efficiency { .. } => ("set process efficiency", operation),
        Operation::IoPriority { .. } => ("set process I/O priority", operation),
        Operation::MemoryPriority { .. } => ("set process memory priority", operation),
        Operation::Suspend { .. } => ("suspend or resume process", operation),
        Operation::ControlService { .. } => ("control Windows service", operation),
        Operation::ServiceStartType { .. } => ("set service start type", operation),
        Operation::CloseConnection { .. } => ("close TCP connection", operation),
        _ => ("privileged operation", operation),
    };
    if state.elevated {
        return action_result(operation.0, "local elevated", local());
    }
    let routed = goodgood_service::route(operation.1).map_err(ActionError::Os);
    let routed = action_result(operation.0, "service routing", routed)?;
    let source = route_source(&routed);
    action_result(operation.0, source, settle(routed, replied, local))
}

fn route_source(routed: &Routed) -> &'static str {
    match routed {
        Routed::Absent => "local fallback (no service)",
        Routed::Outdated(OutdatedReason::Protocol) => "local fallback (incompatible protocol)",
        Routed::Outdated(OutdatedReason::ClientImage) => "local fallback (client image mismatch)",
        Routed::Replied(_) => "privileged service",
    }
}

fn action_result<T>(
    operation: &'static str,
    source: &'static str,
    result: Result<T, ActionError>,
) -> Result<T, ActionError> {
    if let Err(error) = &result {
        goodgood_core::diagnostics::warn(
            operation,
            format!("source={source}; {}", error.diagnostic()),
        );
    }
    result
}

/// What an operation comes to once the service has `routed` it.
fn settle<T>(
    routed: Routed,
    replied: impl FnOnce(Reply) -> Option<T>,
    local: impl FnOnce() -> Result<T, ActionError>,
) -> Result<T, ActionError> {
    match routed {
        Routed::Absent => local(),
        Routed::Outdated(reason) => {
            warn_outdated_once(reason);
            outdated(local())
        }
        Routed::Replied(reply) => match *reply {
            Reply::Error(e) => Err(e),
            reply => replied(reply).ok_or_else(|| ActionError::Os(tr!("host.serviceReply"))),
        },
    }
}

/// Says once per mismatch why the service was bypassed: a protocol or client
/// image mismatch. A later mismatch of the other kind is still recorded.
fn warn_outdated_once(reason: OutdatedReason) {
    static LOGGED: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);
    let bit = match reason {
        OutdatedReason::Protocol => 0x1,
        OutdatedReason::ClientImage => 0x2,
    };
    if std::sync::atomic::AtomicU8::fetch_or(&LOGGED, bit, std::sync::atomic::Ordering::Relaxed)
        & bit
        == 0
    {
        log::warn!(
            "privileged service: {}; acting with own rights",
            reason.description()
        );
    }
}

/// The outdated service refused the operation without running it, so it ran
/// here: where GoodGood's own rights fall short, updating the service helps, and
/// the UI offers it.
fn outdated<T>(result: Result<T, ActionError>) -> Result<T, ActionError> {
    result.map_err(|e| match e {
        ActionError::AccessDenied => ActionError::ServiceOutdated,
        e => e,
    })
}

fn done(reply: Reply) -> Option<()> {
    matches!(reply, Reply::Done).then_some(())
}

fn terminate(state: &AppState, pid: u32, create_time: i64, force: bool) -> Result<(), ActionError> {
    if pid == std::process::id() {
        return Err(ActionError::Refused);
    }
    crate::explorer::check_termination(pid)?;
    privileged(
        state,
        Operation::Terminate { pid, create_time },
        done,
        || actions::terminate(pid, create_time, force),
    )
}

pub fn kill_process(
    state: State<'_, AppState>,
    pid: u32,
    create_time: i64,
    force: bool,
) -> Result<(), ActionError> {
    let result = terminate(&state, pid, create_time, force);
    state.sampler.send(Control::Refresh);
    result
}

pub fn kill_process_tree(
    state: State<'_, AppState>,
    pid: u32,
    create_time: i64,
) -> Result<TreeKillReport, ActionError> {
    crate::explorer::check_termination(pid)?;
    let result = actions::terminate_tree_with(pid, create_time, |pid, created| {
        terminate(&state, pid, created, false)
    });
    state.sampler.send(Control::Refresh);
    result
}

pub fn set_priority(
    state: State<'_, AppState>,
    pid: u32,
    create_time: i64,
    priority: Priority,
) -> Result<Priority, ActionError> {
    let result = privileged(
        &state,
        Operation::Priority {
            pid,
            create_time,
            priority,
        },
        |reply| match reply {
            Reply::Priority(p) => Some(p),
            _ => None,
        },
        || actions::set_priority(pid, create_time, priority),
    );
    state.sampler.send(Control::Refresh);
    result
}

pub fn set_efficiency_mode(
    state: State<'_, AppState>,
    pid: u32,
    create_time: i64,
    on: bool,
) -> Result<(), ActionError> {
    let result = privileged(
        &state,
        Operation::Efficiency {
            pid,
            create_time,
            on,
        },
        done,
        || actions::set_efficiency_mode(pid, create_time, on),
    );
    state.sampler.send(Control::Refresh);
    result
}

pub fn set_io_priority(
    state: State<'_, AppState>,
    pid: u32,
    create_time: i64,
    priority: IoPriority,
) -> Result<(), ActionError> {
    let result = privileged(
        &state,
        Operation::IoPriority {
            pid,
            create_time,
            priority,
        },
        done,
        || actions::set_io_priority(pid, create_time, priority).map(|_| ()),
    );
    state.sampler.send(Control::Refresh);
    result
}

pub fn set_memory_priority(
    state: State<'_, AppState>,
    pid: u32,
    create_time: i64,
    priority: MemoryPriority,
) -> Result<(), ActionError> {
    let result = privileged(
        &state,
        Operation::MemoryPriority {
            pid,
            create_time,
            priority,
        },
        done,
        || actions::set_memory_priority(pid, create_time, priority).map(|_| ()),
    );
    state.sampler.send(Control::Refresh);
    result
}

pub fn set_suspended(
    state: State<'_, AppState>,
    pid: u32,
    create_time: i64,
    suspend: bool,
) -> Result<(), ActionError> {
    let result = privileged(
        &state,
        Operation::Suspend {
            pid,
            create_time,
            suspend,
        },
        done,
        || actions::set_suspended(pid, create_time, suspend),
    );
    state.sampler.send(Control::Refresh);
    result
}

/// Opens Explorer with the file selected.
pub fn reveal_in_explorer(path: String) -> Result<(), String> {
    if !std::path::Path::new(&path).exists() {
        return Err(tr!("host.fileMissing"));
    }
    // Windows paths cannot contain `"`, so quoting is safe; explorer needs the
    // `/select,"path"` form verbatim, hence raw_arg.
    std::process::Command::new("explorer.exe")
        .raw_arg(format!("/select,\"{path}\""))
        .spawn()
        .map(|_| ())
        .map_err(|e| e.to_string())
}

/// Opens a local drive root in Explorer.
pub fn open_drive(letter: String) -> Result<(), String> {
    let bytes = letter.as_bytes();
    if bytes.len() != 2 || !bytes[0].is_ascii_uppercase() || bytes[1] != b':' {
        return Err(tr!("host.invalidDrive"));
    }
    std::process::Command::new("explorer.exe")
        .raw_arg(format!("{letter}\\"))
        .spawn()
        .map(|_| ())
        .map_err(|e| e.to_string())
}

fn settings_view(app: &crate::native_runtime::Host) -> SettingsView {
    let store = app.state::<SettingsStore>();
    SettingsView {
        settings: store.get(),
        autostart: app.autolaunch().is_enabled().unwrap_or(false),
        explorer_menu: explorer_menu::enabled(),
        explorer_menu_supported: explorer_menu::supported(),
        hotkey_error: crate::hotkey::error(app),
        default_hotkey: crate::settings::DEFAULT_HOTKEY,
        kill_hotkey_error: crate::hotkey::kill_error(app),
        default_kill_hotkey: crate::settings::DEFAULT_KILL_HOTKEY,
        mic_mute_hotkey_error: crate::hotkey::extra_error(app, crate::hotkey::ExtraAction::MicMute),
        default_mic_mute_hotkey: crate::settings::DEFAULT_MIC_MUTE_HOTKEY,
        next_playback_hotkey_error: crate::hotkey::extra_error(
            app,
            crate::hotkey::ExtraAction::NextPlayback,
        ),
        default_next_playback_hotkey: crate::settings::DEFAULT_NEXT_PLAYBACK_HOTKEY,
        next_recording_hotkey_error: crate::hotkey::extra_error(
            app,
            crate::hotkey::ExtraAction::NextRecording,
        ),
        default_next_recording_hotkey: crate::settings::DEFAULT_NEXT_RECORDING_HOTKEY,
    }
}

pub fn get_settings(app: crate::native_runtime::Host) -> SettingsView {
    autostart::repair_once(&app.package_info().name);
    settings_view(&app)
}

pub fn privileged_service_status() -> Result<ServiceStatus, String> {
    goodgood_service::status()
}

pub fn manage_privileged_service(
    state: State<'_, AppState>,
    action: String,
) -> Result<ServiceStatus, String> {
    let status = goodgood_service::manage(&action).inspect_err(|e| {
        log::warn!(
            "privileged service {} failed: {}",
            goodgood_core::diagnostics::action(&action),
            goodgood_core::diagnostics::failure(e)
        )
    })?;
    state.sampler.send(Control::Refresh);
    Ok(status)
}

/// Switches the language of all text; the tray follows at once and the UI
/// redraws on `goodgood-language`.
pub fn set_language(
    app: crate::native_runtime::Host,
    language: Language,
) -> Result<SettingsView, String> {
    app.state::<SettingsStore>()
        .update(|s| s.language = language)
        .map_err(|e| e.to_string())?;
    crate::catalog::set_locale(language.resolve());
    shell::apply_language(&app);
    Ok(settings_view(&app))
}

pub fn set_theme(app: crate::native_runtime::Host, theme: Theme) -> Result<SettingsView, String> {
    app.state::<SettingsStore>()
        .update(|s| s.theme = theme)
        .map_err(|e| e.to_string())?;
    shell::apply_theme(&app, theme);
    Ok(settings_view(&app))
}

/// The administrator start's state, for settings and onboarding.
pub fn administrator_status(app: crate::native_runtime::Host) -> goodgood_service::admin::Status {
    crate::admin::status(&app)
}

/// Turns the administrator start on or off (`admin::set_mode`).
pub fn set_administrator_mode(
    app: crate::native_runtime::Host,
    enabled: bool,
    defer: bool,
    repair: Option<bool>,
) -> Result<goodgood_service::admin::Status, String> {
    crate::admin::set_mode(&app, enabled, defer, repair)
}

/// Applies a deferred administrator start change.
pub fn apply_administrator_mode(app: crate::native_runtime::Host) -> Result<(), String> {
    crate::admin::apply_mode(&app)
}

/// Records that the onboarding of `version` was completed or skipped.
pub fn complete_onboarding(
    app: crate::native_runtime::Host,
    version: u32,
) -> Result<SettingsView, String> {
    app.state::<SettingsStore>()
        .update(|s| s.onboarding = s.onboarding.max(version))
        .map_err(|e| e.to_string())?;
    Ok(settings_view(&app))
}

/// Whether the first start of a new version shows what it changed.
pub fn set_whats_new(
    app: crate::native_runtime::Host,
    enabled: bool,
) -> Result<SettingsView, String> {
    app.state::<SettingsStore>()
        .update(|s| s.whats_new = enabled)
        .map_err(|e| e.to_string())?;
    Ok(settings_view(&app))
}

/// Draws the interface with the graphics card or, turned off, with the
/// system's software rasterizer. The open windows change renderer in place.
pub fn set_hardware_acceleration(
    app: crate::native_runtime::Host,
    enabled: bool,
) -> Result<SettingsView, String> {
    app.state::<SettingsStore>()
        .update(|s| s.hardware_acceleration = enabled)
        .map_err(|e| e.to_string())?;
    log::info!("hardware acceleration set; enabled={enabled}");
    gpui_kit::gpui::set_windows_software_rendering(!enabled);
    Ok(settings_view(&app))
}

/// Records that the first start of this version has been dealt with, so what
/// it changed does not show again.
pub fn note_version_seen(app: crate::native_runtime::Host) -> Result<SettingsView, String> {
    let store = app.state::<SettingsStore>();
    let version = env!("CARGO_PKG_VERSION");
    if store.get().seen_version != version {
        store
            .update(|s| s.seen_version = version.into())
            .map_err(|e| e.to_string())?;
    }
    Ok(settings_view(&app))
}

pub fn set_close_to_tray(
    app: crate::native_runtime::Host,
    value: bool,
) -> Result<SettingsView, String> {
    app.state::<SettingsStore>()
        .update(|s| s.close_to_tray = value)
        .map_err(|e| e.to_string())?;
    Ok(settings_view(&app))
}

/// The tray icon's look, its hover card and what a right click opens; each
/// one given changes, and the icon follows at once.
pub fn set_tray(
    app: crate::native_runtime::Host,
    state: State<'_, AppState>,
    icon: Option<TrayIcon>,
    metric: Option<crate::settings::TrayMetric>,
    card: Option<bool>,
    menu: Option<TrayMenu>,
) -> Result<SettingsView, String> {
    let before = app.state::<SettingsStore>().get();
    let saved = app
        .state::<SettingsStore>()
        .update(|s| {
            if let Some(icon) = icon {
                s.tray_icon = icon;
            }
            if let Some(metric) = metric {
                s.tray_metric = metric;
            }
            if let Some(card) = card {
                s.tray_card = card;
            }
            if let Some(menu) = menu {
                s.tray_menu = menu;
            }
        })
        .map_err(|e| e.to_string())?;
    shell::apply_tray(&saved);
    if saved.tray_icon != before.tray_icon || saved.tray_metric != before.tray_metric {
        state.sampler.send(Control::Refresh);
    }
    Ok(settings_view(&app))
}

/// A monitor's readings as asked for: each once, in the order given.
fn distinct(metrics: Vec<Reading>) -> Vec<Reading> {
    let mut kept = Vec::with_capacity(metrics.len());
    for metric in metrics {
        if !kept.contains(&metric) {
            kept.push(metric);
        }
    }
    kept
}

/// The desktop monitor's settings; each one given changes. The interface
/// shows, hides or rearranges the monitor's window from the settings
/// returned.
#[allow(clippy::too_many_arguments)]
pub fn set_desktop_monitor(
    app: crate::native_runtime::Host,
    enabled: Option<bool>,
    metrics: Option<Vec<Reading>>,
    topmost: Option<bool>,
    locked: Option<bool>,
    click_through: Option<bool>,
    auto_hide_fullscreen: Option<bool>,
    opacity: Option<u8>,
    position: Option<[i32; 2]>,
) -> Result<SettingsView, String> {
    if opacity.is_some_and(|value| !MONITOR_OPACITIES.contains(&value)) {
        return Err(tr!("app.invalidRequest"));
    }
    app.state::<SettingsStore>()
        .update(|s| {
            let monitor = &mut s.desktop_monitor;
            if let Some(enabled) = enabled {
                monitor.enabled = enabled;
            }
            if let Some(metrics) = metrics {
                monitor.metrics = distinct(metrics);
            }
            if let Some(topmost) = topmost {
                monitor.topmost = topmost;
            }
            if let Some(locked) = locked {
                monitor.locked = locked;
            }
            if let Some(click_through) = click_through {
                monitor.click_through = click_through;
            }
            if let Some(auto_hide) = auto_hide_fullscreen {
                monitor.auto_hide_fullscreen = auto_hide;
            }
            if let Some(opacity) = opacity {
                monitor.opacity = opacity;
            }
            if let Some(position) = position {
                monitor.position = Some(position);
            }
        })
        .map_err(|e| e.to_string())?;
    Ok(settings_view(&app))
}

/// Top-process summaries in the desktop monitor and the tray hover card;
/// both share one metric.
pub fn set_top_processes(
    app: crate::native_runtime::Host,
    desktop: Option<bool>,
    tray_card: Option<bool>,
    metric: Option<String>,
) -> Result<SettingsView, String> {
    let metric = match metric {
        Some(name) => {
            Some(TopProcessMetric::from_key(&name).ok_or_else(|| tr!("app.invalidRequest"))?)
        }
        None => None,
    };
    app.state::<SettingsStore>()
        .update(|s| {
            if let Some(desktop) = desktop {
                s.top_processes.desktop = desktop;
            }
            if let Some(tray_card) = tray_card {
                s.top_processes.tray_card = tray_card;
            }
            if let Some(metric) = metric {
                s.top_processes.metric = metric;
            }
        })
        .map_err(|e| e.to_string())?;
    Ok(settings_view(&app))
}

/// The taskbar monitor's settings; each one given changes, and the monitor
/// follows at once.
#[allow(clippy::too_many_arguments)]
pub fn set_taskbar_monitor(
    app: crate::native_runtime::Host,
    enabled: Option<bool>,
    metrics: Option<Vec<Reading>>,
    place: Option<TaskbarPlace>,
    style: Option<TaskbarStyle>,
    monitor: Option<String>,
    contrast: Option<TaskbarContrast>,
    text_color: Option<String>,
    background_color: Option<String>,
    background_opacity: Option<u8>,
) -> Result<SettingsView, String> {
    let clean_color = |text: Option<String>| -> Result<Option<Option<String>>, String> {
        let Some(text) = text else {
            return Ok(None);
        };
        if text.trim().is_empty() {
            return Ok(Some(None));
        }
        normalize_hex_color(Some(text))
            .map(|color| Some(Some(color)))
            .ok_or_else(|| tr!("app.invalidRequest"))
    };
    let text_color = clean_color(text_color)?;
    let background_color = clean_color(background_color)?;
    if background_opacity.is_some_and(|opacity| opacity > 100) {
        return Err(tr!("app.invalidRequest"));
    }
    let display = monitor.map(|value| value.trim().to_owned());
    if let Some(display) = &display
        && (display.chars().count() > 64 || display.chars().any(char::is_control))
    {
        return Err(tr!("app.invalidRequest"));
    }
    let saved = app
        .state::<SettingsStore>()
        .update(|s| {
            let target = &mut s.taskbar_monitor;
            if let Some(enabled) = enabled {
                target.enabled = enabled;
            }
            if let Some(metrics) = metrics {
                target.metrics = distinct(metrics);
            }
            if let Some(place) = place {
                target.place = place;
            }
            if let Some(style) = style {
                target.style = style;
            }
            if let Some(display) = display {
                target.monitor = if display.eq_ignore_ascii_case("primary") {
                    String::new()
                } else {
                    display
                };
            }
            if let Some(contrast) = contrast {
                target.contrast = contrast;
            }
            if let Some(color) = text_color.clone() {
                target.text_color = color;
            }
            if let Some(color) = background_color.clone() {
                target.background_color = color;
            }
            if let Some(opacity) = background_opacity {
                target.background_opacity = opacity;
            }
        })
        .map_err(|e| e.to_string())?;
    shell::apply_taskbar_monitor(&app, &saved.taskbar_monitor);
    Ok(settings_view(&app))
}

/// Changes one reading's display style on the desktop or taskbar monitor:
/// `monitor` names the settings field (`desktopMonitor` or `taskbarMonitor`),
/// `reading` is the reading's saved text, and `style` replaces its style
/// (none clears it).
pub fn set_monitor_style(
    app: crate::native_runtime::Host,
    monitor: String,
    reading: String,
    style: Option<ReadingStyle>,
) -> Result<SettingsView, String> {
    if Reading::parse(&reading).is_none() {
        return Err(tr!("app.invalidRequest"));
    }
    let style = style
        .map(ReadingStyle::sanitized)
        .filter(|style| !style.is_empty());
    let saved = app
        .state::<SettingsStore>()
        .update(|s| {
            let target = match monitor.as_str() {
                "desktopMonitor" => &mut s.desktop_monitor.styles,
                "taskbarMonitor" => &mut s.taskbar_monitor.styles,
                _ => return,
            };
            match style {
                Some(style) => {
                    target.insert(reading, style);
                }
                None => {
                    target.remove(&reading);
                }
            }
        })
        .map_err(|e| e.to_string())?;
    shell::apply_taskbar_monitor(&app, &saved.taskbar_monitor);
    Ok(settings_view(&app))
}

/// Applies the profile-managed settings that take effect at once after a
/// profile switch, creation or reset. Global settings are not touched here.
fn apply_profile_runtime(
    app: &crate::native_runtime::Host,
    state: &AppState,
    dir: &HistoryDir,
    saved: &crate::settings::Settings,
) {
    state.sampler.send(saved.background_intervals());
    state
        .sampler
        .send(Control::SetHistoryDir(saved.history.then(|| dir.0.clone())));
    state.rules.set_events_persist(saved.history);
    state.rules.set_rules(saved.rules.clone());
    state.sampler.send(Control::Refresh);
    shell::apply_tray(saved);
    shell::apply_taskbar_monitor(app, &saved.taskbar_monitor);
}

fn profile_code<T>(
    result: Result<T, crate::settings::profiles::ProfileError>,
) -> Result<T, String> {
    result.map_err(|error| error.code().to_owned())
}

fn settings_backup_folder(app: &crate::native_runtime::Host) -> Result<std::path::PathBuf, String> {
    let local = app
        .path()
        .app_local_data_dir()
        .map_err(|_| "io".to_owned())?;
    Ok(goodgood_app::settings::backup::folder(&local))
}

fn current_preferences(
    app: &crate::native_runtime::Host,
    supplied: Option<serde_json::Value>,
) -> goodgood_app::preferences::Preferences {
    if let Some(value) = supplied
        && let Ok(preferences) = serde_json::from_value(value)
    {
        return preferences;
    }
    app.path()
        .app_config_dir()
        .ok()
        .and_then(|dir| goodgood_app::preferences::load(&dir.join("preferences.json")).ok())
        .unwrap_or_default()
}

fn backup_with_preferences(
    app: &crate::native_runtime::Host,
    preferences: &goodgood_app::preferences::Preferences,
    reason: goodgood_app::settings::backup::BackupReason,
) {
    let dir = match settings_backup_folder(app) {
        Ok(dir) => dir,
        Err(_) => {
            goodgood_core::diagnostics::warn(
                "create settings backup",
                format!("reason={}; error=io", reason.key()),
            );
            return;
        }
    };
    let settings = app.state::<SettingsStore>().get();
    let now = goodgood_app::settings::transfer::now_unix_secs();
    let _ = goodgood_app::settings::backup::automatic(
        &dir,
        &settings,
        preferences,
        env!("GOODGOOD_VERSION"),
        reason,
        now,
    );
}

/// Writes an automatic snapshot before a change. Failures are logged and
/// never block the change itself.
fn backup_before(
    app: &crate::native_runtime::Host,
    preferences: Option<serde_json::Value>,
    reason: goodgood_app::settings::backup::BackupReason,
) {
    let preferences = current_preferences(app, preferences);
    backup_with_preferences(app, &preferences, reason);
}

/// Switches the active profile, saving edits to the one that was active.
pub fn set_profile_active(
    app: crate::native_runtime::Host,
    state: State<'_, AppState>,
    dir: State<'_, HistoryDir>,
    profile: String,
    preferences: Option<serde_json::Value>,
) -> Result<SettingsView, String> {
    backup_before(
        &app,
        preferences,
        goodgood_app::settings::backup::BackupReason::ProfileSwitch,
    );
    let mut result = Ok(());
    let saved = app
        .state::<SettingsStore>()
        .update(|s| result = s.activate_profile(&profile))
        .map_err(|e| e.to_string())?;
    profile_code(result)?;
    apply_profile_runtime(&app, &state, &dir, &saved);
    Ok(settings_view(&app))
}

/// Creates a user profile from the settings currently in effect and makes it
/// active.
pub fn set_profile_create(
    app: crate::native_runtime::Host,
    state: State<'_, AppState>,
    dir: State<'_, HistoryDir>,
    name: String,
) -> Result<SettingsView, String> {
    let mut result = Ok(String::new());
    let saved = app
        .state::<SettingsStore>()
        .update(|s| result = s.create_profile(&name))
        .map_err(|e| e.to_string())?;
    profile_code(result)?;
    apply_profile_runtime(&app, &state, &dir, &saved);
    Ok(settings_view(&app))
}

/// Copies a profile into a new user profile without switching to it.
pub fn set_profile_duplicate(
    app: crate::native_runtime::Host,
    profile: String,
    name: String,
) -> Result<SettingsView, String> {
    let mut result = Ok(String::new());
    app.state::<SettingsStore>()
        .update(|s| result = s.duplicate_profile(&profile, &name))
        .map_err(|e| e.to_string())?;
    profile_code(result)?;
    Ok(settings_view(&app))
}

/// Renames the active profile.
pub fn set_profile_rename(
    app: crate::native_runtime::Host,
    name: String,
) -> Result<SettingsView, String> {
    let mut result = Ok(());
    app.state::<SettingsStore>()
        .update(|s| result = s.rename_active_profile(&name))
        .map_err(|e| e.to_string())?;
    profile_code(result)?;
    Ok(settings_view(&app))
}

/// Deletes a user profile; deleting the active one applies the work preset.
pub fn set_profile_delete(
    app: crate::native_runtime::Host,
    state: State<'_, AppState>,
    dir: State<'_, HistoryDir>,
    profile: String,
    preferences: Option<serde_json::Value>,
) -> Result<SettingsView, String> {
    backup_before(
        &app,
        preferences,
        goodgood_app::settings::backup::BackupReason::ProfileSwitch,
    );
    let mut result = Ok(());
    let saved = app
        .state::<SettingsStore>()
        .update(|s| result = s.delete_profile(&profile))
        .map_err(|e| e.to_string())?;
    profile_code(result)?;
    apply_profile_runtime(&app, &state, &dir, &saved);
    Ok(settings_view(&app))
}

/// Restores a profile to its initial values; an active profile is applied at
/// once.
pub fn set_profile_reset(
    app: crate::native_runtime::Host,
    state: State<'_, AppState>,
    dir: State<'_, HistoryDir>,
    profile: String,
    preferences: Option<serde_json::Value>,
) -> Result<SettingsView, String> {
    backup_before(
        &app,
        preferences,
        goodgood_app::settings::backup::BackupReason::ProfileSwitch,
    );
    let mut result = Ok(());
    let saved = app
        .state::<SettingsStore>()
        .update(|s| result = s.reset_profile(&profile))
        .map_err(|e| e.to_string())?;
    profile_code(result)?;
    apply_profile_runtime(&app, &state, &dir, &saved);
    Ok(settings_view(&app))
}

/// The displays the taskbar monitor can choose, primary first.
pub fn taskbar_monitors() -> serde_json::Value {
    serde_json::to_value(crate::shell::displays()).unwrap_or_default()
}

/// Whether the taskbar monitor had to fall back to the primary display.
pub fn taskbar_monitor_status() -> serde_json::Value {
    serde_json::to_value(crate::shell::taskbar_status()).unwrap_or_default()
}

/// How often to sample while minimized and while in the tray, ms; takes
/// effect at once.
pub fn set_background_intervals(
    app: crate::native_runtime::Host,
    state: State<'_, AppState>,
    minimized: u64,
    tray: u64,
) -> Result<SettingsView, String> {
    if ![minimized, tray]
        .iter()
        .all(|ms| BACKGROUND_INTERVALS.contains(ms))
    {
        return Err(tr!("host.invalidInterval"));
    }
    let saved = app
        .state::<SettingsStore>()
        .update(|s| {
            s.minimized_interval = minimized;
            s.tray_interval = tray;
        })
        .map_err(|e| e.to_string())?;
    state.sampler.send(saved.background_intervals());
    Ok(settings_view(&app))
}

/// Replaces the show/hide hotkey and turns it on. On failure the old one
/// stays.
pub fn set_hotkey(
    app: crate::native_runtime::Host,
    hotkey: String,
) -> Result<SettingsView, HotkeyError> {
    crate::hotkey::set(&app, &hotkey)?;
    Ok(settings_view(&app))
}

/// Turns the hotkey on or off, keeping the combination.
pub fn set_hotkey_enabled(
    app: crate::native_runtime::Host,
    enabled: bool,
) -> Result<SettingsView, HotkeyError> {
    crate::hotkey::set_enabled(&app, enabled)?;
    Ok(settings_view(&app))
}

/// Frees the hotkey while the settings page records a new one.
pub fn suspend_hotkey(app: crate::native_runtime::Host) {
    crate::hotkey::suspend(&app);
}

/// Registers the saved hotkey again: after recording, or to retry one that
/// another program held.
pub fn resume_hotkey(app: crate::native_runtime::Host) -> SettingsView {
    crate::hotkey::resume(&app);
    settings_view(&app)
}

/// Replaces the foreground-kill hotkey and turns it on. On failure the old one
/// stays.
pub fn set_kill_hotkey(
    app: crate::native_runtime::Host,
    hotkey: String,
) -> Result<SettingsView, HotkeyError> {
    crate::hotkey::set_kill(&app, &hotkey)?;
    Ok(settings_view(&app))
}

/// Turns the foreground-kill hotkey on or off, keeping the combination.
pub fn set_kill_hotkey_enabled(
    app: crate::native_runtime::Host,
    enabled: bool,
) -> Result<SettingsView, HotkeyError> {
    crate::hotkey::set_kill_enabled(&app, enabled)?;
    Ok(settings_view(&app))
}

/// Frees the foreground-kill hotkey while the settings page records a new one.
pub fn suspend_kill_hotkey(app: crate::native_runtime::Host) {
    crate::hotkey::suspend_kill(&app);
}

/// Registers the saved foreground-kill hotkey again: after recording, or to
/// retry one that another program held.
pub fn resume_kill_hotkey(app: crate::native_runtime::Host) -> SettingsView {
    crate::hotkey::resume_kill_hotkey(&app);
    settings_view(&app)
}

fn extra_action(action: &str) -> crate::hotkey::ExtraAction {
    match action {
        "playback" => crate::hotkey::ExtraAction::NextPlayback,
        "recording" => crate::hotkey::ExtraAction::NextRecording,
        _ => crate::hotkey::ExtraAction::MicMute,
    }
}

fn set_audio_hotkey(
    app: crate::native_runtime::Host,
    action: &str,
    hotkey: String,
) -> Result<SettingsView, HotkeyError> {
    crate::hotkey::set_extra(&app, extra_action(action), &hotkey)?;
    Ok(settings_view(&app))
}

fn set_audio_hotkey_enabled(
    app: crate::native_runtime::Host,
    action: &str,
    enabled: bool,
) -> Result<SettingsView, HotkeyError> {
    crate::hotkey::set_extra_enabled(&app, extra_action(action), enabled)?;
    Ok(settings_view(&app))
}

fn suspend_audio_hotkey(app: crate::native_runtime::Host, action: &str) {
    crate::hotkey::suspend_extra(&app, extra_action(action));
}

fn resume_audio_hotkey(app: crate::native_runtime::Host, action: &str) -> SettingsView {
    crate::hotkey::resume_extra(&app, extra_action(action));
    settings_view(&app)
}

/// Replaces the all-microphones mute hotkey and turns it on. On failure the
/// old one stays.
pub fn set_mic_mute_hotkey(
    app: crate::native_runtime::Host,
    hotkey: String,
) -> Result<SettingsView, HotkeyError> {
    set_audio_hotkey(app, "mic", hotkey)
}

/// Turns the all-microphones mute hotkey on or off, keeping the combination.
pub fn set_mic_mute_hotkey_enabled(
    app: crate::native_runtime::Host,
    enabled: bool,
) -> Result<SettingsView, HotkeyError> {
    set_audio_hotkey_enabled(app, "mic", enabled)
}

/// Frees the all-microphones mute hotkey while the settings page records one.
pub fn suspend_mic_mute_hotkey(app: crate::native_runtime::Host) {
    suspend_audio_hotkey(app, "mic");
}

/// Registers the all-microphones mute hotkey again after recording.
pub fn resume_mic_mute_hotkey(app: crate::native_runtime::Host) -> SettingsView {
    resume_audio_hotkey(app, "mic")
}

/// Replaces the next-playback-device hotkey and turns it on.
pub fn set_next_playback_hotkey(
    app: crate::native_runtime::Host,
    hotkey: String,
) -> Result<SettingsView, HotkeyError> {
    set_audio_hotkey(app, "playback", hotkey)
}

/// Turns the next-playback-device hotkey on or off, keeping the combination.
pub fn set_next_playback_hotkey_enabled(
    app: crate::native_runtime::Host,
    enabled: bool,
) -> Result<SettingsView, HotkeyError> {
    set_audio_hotkey_enabled(app, "playback", enabled)
}

/// Frees the next-playback-device hotkey while the settings page records one.
pub fn suspend_next_playback_hotkey(app: crate::native_runtime::Host) {
    suspend_audio_hotkey(app, "playback");
}

/// Registers the next-playback-device hotkey again after recording.
pub fn resume_next_playback_hotkey(app: crate::native_runtime::Host) -> SettingsView {
    resume_audio_hotkey(app, "playback")
}

/// Replaces the next-recording-device hotkey and turns it on.
pub fn set_next_recording_hotkey(
    app: crate::native_runtime::Host,
    hotkey: String,
) -> Result<SettingsView, HotkeyError> {
    set_audio_hotkey(app, "recording", hotkey)
}

/// Turns the next-recording-device hotkey on or off, keeping the combination.
pub fn set_next_recording_hotkey_enabled(
    app: crate::native_runtime::Host,
    enabled: bool,
) -> Result<SettingsView, HotkeyError> {
    set_audio_hotkey_enabled(app, "recording", enabled)
}

/// Frees the next-recording-device hotkey while the settings page records one.
pub fn suspend_next_recording_hotkey(app: crate::native_runtime::Host) {
    suspend_audio_hotkey(app, "recording");
}

/// Registers the next-recording-device hotkey again after recording.
pub fn resume_next_recording_hotkey(app: crate::native_runtime::Host) -> SettingsView {
    resume_audio_hotkey(app, "recording")
}

pub fn set_autostart(
    app: crate::native_runtime::Host,
    enabled: bool,
) -> Result<SettingsView, String> {
    let launcher = app.autolaunch();
    if !enabled {
        launcher.disable().map_err(|e| e.to_string())?;
    } else if let Some(path) = goodgood_service::admin::launcher(&app.config().identifier) {
        autostart::enable_admin(&app, &path)?;
    } else if autostart::running_as_copy() {
        // Enabling as usual would name this copy of the task manager replacement.
        autostart::enable_installed(&app.package_info().name)?;
    } else {
        launcher.enable().map_err(|e| e.to_string())?;
    }
    Ok(settings_view(&app))
}

/// Adds or removes the current user's Explorer file and folder menu entry.
pub fn set_explorer_menu(
    app: crate::native_runtime::Host,
    enabled: bool,
) -> Result<SettingsView, String> {
    explorer_menu::apply(&app, enabled)?;
    Ok(settings_view(&app))
}

/// Replaces the process rules and applies them to running processes at once.
pub fn set_rules(
    app: crate::native_runtime::Host,
    state: State<'_, AppState>,
    rules: Vec<ProcessRule>,
) -> Result<SettingsView, String> {
    app.state::<SettingsStore>()
        .update(|s| s.rules = rules.clone())
        .map_err(|e| e.to_string())?;
    state.rules.set_rules(rules);
    state.sampler.send(Control::Refresh);
    Ok(settings_view(&app))
}

pub fn rule_stats(state: State<'_, AppState>) -> HashMap<String, RuleStats> {
    state.rules.stats()
}

/// Replaces the resource alert settings; thresholds and durations are made
/// valid and the interface follows on the next sample.
pub fn set_alerts(
    app: crate::native_runtime::Host,
    alerts: goodgood_core::alerts::AlertsSettings,
) -> Result<SettingsView, String> {
    let alerts = alerts.sanitized();
    app.state::<SettingsStore>()
        .update(|s| {
            s.alerts = alerts;
            s.thresholds.apply_to_alerts(&mut s.alerts);
        })
        .map_err(|e| e.to_string())?;
    Ok(settings_view(&app))
}

/// Replaces the shared usage thresholds; the table heat, tray icon, usage
/// alert rules and chart lines follow on the next draw.
pub fn set_thresholds(
    app: crate::native_runtime::Host,
    state: State<'_, AppState>,
    thresholds: goodgood_core::thresholds::UsageThresholds,
) -> Result<SettingsView, String> {
    let thresholds = thresholds.sanitized();
    app.state::<SettingsStore>()
        .update(|s| {
            s.thresholds = thresholds;
            s.thresholds.apply_to_alerts(&mut s.alerts);
        })
        .map_err(|e| e.to_string())?;
    state.sampler.send(Control::Refresh);
    Ok(settings_view(&app))
}

/// Holds or releases the manual keep-awake timer's request. The power worker
/// combines it with the running rules' requests so neither overrides the other.
pub fn set_awake(state: State<'_, AppState>, keep: Option<goodgood_core::power::KeepAwake>) {
    state.rules.set_manual_keep_awake(keep);
}

/// Exports the current settings and interface preferences to a JSON file
/// chosen with the save dialog (or `path` when given). Returns whether a file
/// was written.
pub fn export_settings(
    app: crate::native_runtime::Host,
    preferences: serde_json::Value,
    path: Option<String>,
) -> Result<bool, String> {
    let preferences: goodgood_app::preferences::Preferences =
        serde_json::from_value(preferences).map_err(|_| "io".to_owned())?;
    let path = match path {
        Some(path) => std::path::PathBuf::from(path),
        None => {
            let Some(path) = rfd::FileDialog::new()
                .set_title(tr!("settings.importExport.exportTitle"))
                .add_filter(tr!("settings.importExport.filter"), &["json"])
                .set_file_name("goodgood-settings.json")
                .save_file()
            else {
                return Ok(false);
            };
            path
        }
    };
    let settings = app.state::<SettingsStore>().get();
    let bytes = goodgood_app::settings::transfer::export(
        &settings,
        &preferences,
        env!("GOODGOOD_VERSION"),
        &goodgood_app::settings::transfer::format_exported_at(
            goodgood_app::settings::transfer::now_unix_secs(),
        ),
    )
    .map_err(|_| "corrupt".to_owned())?;
    goodgood_app::settings::transfer::write_file(&path, &bytes)
        .map_err(|error| error.code().to_owned())?;
    log::info!("settings exported; bytes={}", bytes.len());
    Ok(true)
}

// ---- System state snapshots ------------------------------------------------------

const SNAPSHOT_MAX_BYTES: u64 = 16 * 1024 * 1024;

fn unix_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_millis() as u64)
}

/// Captures a read-only state snapshot from the latest sample and the service,
/// startup and connection readers. Account names, command lines and service
/// paths are not stored.
pub fn capture_state_snapshot(
    app: crate::native_runtime::Host,
    state: State<'_, AppState>,
) -> Result<goodgood_core::state_snapshot::SystemSnapshot, String> {
    let processes = {
        let latest = app.state::<Latest>();
        let guard = latest.0.read().map_err(|_| "capture".to_owned())?;
        let processes = guard
            .as_ref()
            .map(|snapshot| snapshot.processes.clone())
            .ok_or_else(|| "notReady".to_owned())?;
        drop(guard);
        processes
    };
    let services = state
        .services
        .list_with(true)
        .map_err(|_| "capture".to_owned())?;
    let startup = goodgood_core::startup::list(&state.meta);
    let connections = goodgood_core::connections::list();
    Ok(goodgood_core::state_snapshot::SystemSnapshot::from_sources(
        unix_ms(),
        &processes,
        &services,
        &startup,
        &connections,
    ))
}

/// Saves a snapshot as JSON. Returns false when the save dialog was cancelled.
pub fn save_state_snapshot(
    snapshot: goodgood_core::state_snapshot::SystemSnapshot,
    path: Option<String>,
) -> Result<bool, String> {
    let path = match path {
        Some(path) => std::path::PathBuf::from(path),
        None => {
            let Some(path) = rfd::FileDialog::new()
                .set_title(tr!("shell.snapshot.saveTitle"))
                .add_filter(tr!("shell.snapshot.filter"), &["json"])
                .set_file_name("goodgood-snapshot.json")
                .save_file()
            else {
                return Ok(false);
            };
            path
        }
    };
    let bytes = serde_json::to_vec_pretty(&snapshot).map_err(|_| "serialize".to_owned())?;
    goodgood_app::settings::transfer::write_file(&path, &bytes).map_err(|_| "io".to_owned())?;
    Ok(true)
}

/// Loads a snapshot from a JSON file. Returns null when the open dialog was
/// cancelled.
pub fn load_state_snapshot(
    path: Option<String>,
) -> Result<Option<goodgood_core::state_snapshot::SystemSnapshot>, String> {
    let path = match path {
        Some(path) => std::path::PathBuf::from(path),
        None => {
            let Some(path) = rfd::FileDialog::new()
                .set_title(tr!("shell.snapshot.loadTitle"))
                .add_filter(tr!("shell.snapshot.filter"), &["json"])
                .pick_file()
            else {
                return Ok(None);
            };
            path
        }
    };
    let metadata = std::fs::metadata(&path).map_err(|_| "io".to_owned())?;
    if metadata.len() > SNAPSHOT_MAX_BYTES {
        return Err("tooLarge".into());
    }
    let bytes = std::fs::read(&path).map_err(|_| "io".to_owned())?;
    let snapshot: goodgood_core::state_snapshot::SystemSnapshot =
        serde_json::from_slice(&bytes).map_err(|_| "corrupt".to_owned())?;
    if snapshot.version != goodgood_core::state_snapshot::VERSION {
        return Err("version".into());
    }
    Ok(Some(snapshot))
}

/// Compares two snapshots and returns only added, removed and changed entries.
pub fn compare_state_snapshots(
    baseline: goodgood_core::state_snapshot::SystemSnapshot,
    current: goodgood_core::state_snapshot::SystemSnapshot,
) -> Result<goodgood_core::state_snapshot::Diff, String> {
    Ok(goodgood_core::state_snapshot::diff(&baseline, &current))
}

/// The settings file read and validated by the preview, kept until the
/// confirmation is answered so applying never reads the file again.
struct PendingImport {
    imported: goodgood_app::settings::transfer::ImportedConfig,
}

static PENDING_IMPORT: std::sync::Mutex<Option<PendingImport>> = std::sync::Mutex::new(None);

fn validate_import_file(
    path: &std::path::Path,
) -> Result<goodgood_app::settings::transfer::ImportedConfig, String> {
    let mut imported = goodgood_app::settings::transfer::read_file(path)
        .map_err(|error| error.code().to_owned())?;
    crate::settings::check_imported_hotkey(&mut imported.settings).map_err(str::to_owned)?;
    Ok(imported)
}

/// Reads and validates `path` into `slot`, discarding whatever was there.
fn stage_import(
    slot: &mut Option<PendingImport>,
    path: &std::path::Path,
) -> Result<goodgood_app::settings::transfer::ImportedConfig, String> {
    *slot = None;
    let imported = validate_import_file(path)?;
    *slot = Some(PendingImport {
        imported: imported.clone(),
    });
    Ok(imported)
}

fn take_pending_import(
    slot: &mut Option<PendingImport>,
) -> Option<goodgood_app::settings::transfer::ImportedConfig> {
    slot.take().map(|pending| pending.imported)
}

/// Lets the user pick a settings file and describes what importing it would
/// change without changing anything.
pub fn pick_settings_import(
    app: crate::native_runtime::Host,
    preferences: serde_json::Value,
) -> Result<serde_json::Value, String> {
    let preferences: goodgood_app::preferences::Preferences =
        serde_json::from_value(preferences).map_err(|_| "io".to_owned())?;
    *PENDING_IMPORT.lock().unwrap() = None;
    let Some(path) = rfd::FileDialog::new()
        .set_title(tr!("settings.importExport.importTitle"))
        .add_filter(tr!("settings.importExport.filter"), &["json"])
        .pick_file()
    else {
        return Ok(serde_json::json!({"cancelled": true}));
    };
    let imported = {
        let mut slot = PENDING_IMPORT.lock().unwrap();
        stage_import(&mut slot, &path)?
    };
    let local = app.state::<SettingsStore>().get();
    let plan = goodgood_app::settings::transfer::plan(&imported, &local, &preferences);
    let update_changes = goodgood_app::settings::transfer::update_changes(&plan.settings, &local);
    Ok(serde_json::json!({
        "cancelled": false,
        "appVersion": plan.app_version,
        "exportedAt": plan.exported_at,
        "changedSettings": plan.changed_settings,
        "changedPreferences": plan.changed_preferences,
        "rules": plan.rules,
        "unknownKeys": plan.unknown_keys,
        "updateChanges": update_changes,
    }))
}

/// Applies each saved setting that takes effect at once. Only immediate
/// effects: no privilege action and no network request is started here (a
/// changed channel just forgets a saved download). Callers run it after both
/// files are saved.
fn apply_saved_settings(
    app: &crate::native_runtime::Host,
    state: &AppState,
    dir: &HistoryDir,
    saved: &crate::settings::Settings,
) {
    crate::catalog::set_locale(saved.language.resolve());
    crate::shell::apply_language(app);
    crate::shell::apply_theme(app, saved.theme);
    log::info!(
        "hardware acceleration set; enabled={}",
        saved.hardware_acceleration
    );
    gpui_kit::gpui::set_windows_software_rendering(!saved.hardware_acceleration);
    state.sampler.send(saved.background_intervals());
    state
        .sampler
        .send(Control::SetHistoryDir(saved.history.then(|| dir.0.clone())));
    state.rules.set_events_persist(saved.history);
    state.rules.set_rules(saved.rules.clone());
    state
        .sampler
        .send(Control::SetKernelSensors(saved.kernel_sensors));
    state.sampler.send(Control::Refresh);
    crate::shell::apply_tray(saved);
    crate::shell::apply_taskbar_monitor(app, &saved.taskbar_monitor);
    crate::hotkey::apply_saved(app);
}

/// Applies the settings file whose preview was confirmed over the local
/// machine's excluded settings, saves it, and applies each setting that takes
/// effect at once. Returns the merged settings view and preferences for the
/// interface to write to its preference file.
pub fn apply_settings_import(
    app: crate::native_runtime::Host,
    state: State<'_, AppState>,
    dir: State<'_, HistoryDir>,
    preferences: serde_json::Value,
) -> Result<serde_json::Value, String> {
    let imported = take_pending_import(&mut PENDING_IMPORT.lock().unwrap());
    let preferences: goodgood_app::preferences::Preferences =
        serde_json::from_value(preferences).map_err(|_| "io".to_owned())?;
    let Some(imported) = imported else {
        return Err("io".into());
    };
    let store = app.state::<SettingsStore>();
    let local = store.get();
    let mut plan = goodgood_app::settings::transfer::plan(&imported, &local, &preferences);
    crate::settings::check_imported_hotkey(&mut plan.settings).map_err(str::to_owned)?;
    backup_with_preferences(
        &app,
        &preferences,
        goodgood_app::settings::backup::BackupReason::Import,
    );
    let preferences_path = app
        .path()
        .app_config_dir()
        .map_err(|_| "io".to_owned())?
        .join("preferences.json");
    goodgood_app::settings::transfer::save_import(
        &preferences_path,
        &plan,
        &preferences,
        |saved| store.update(|current| *current = saved.clone()).map(|_| ()),
    )
    .map_err(|error| match error {
        goodgood_app::settings::transfer::ImportSaveError::Rollback => "rollbackFailed",
        _ => "io",
    })?;
    let saved = plan.settings.clone();
    apply_saved_settings(&app, &state, &dir, &saved);
    if local.update_channel != saved.update_channel {
        updater::reset(&app);
    }
    log::info!(
        "settings imported; changed_settings={}; changed_preferences={}; rules={}; unknown_keys={}",
        plan.changed_settings,
        plan.changed_preferences,
        plan.rules,
        plan.unknown_keys
    );
    Ok(serde_json::json!({
        "view": settings_view(&app),
        "preferences": plan.preferences,
        "changedSettings": plan.changed_settings,
        "changedPreferences": plan.changed_preferences,
        "rules": plan.rules,
        "unknownKeys": plan.unknown_keys,
    }))
}

/// Returns changed settings and interface preferences to their defaults,
/// saving both files with the same rollback as an import and applying each
/// immediate effect. `preferences` is the interface's current preference map;
/// the returned `preferences` replaces it in memory.
pub fn reset_settings(
    app: crate::native_runtime::Host,
    state: State<'_, AppState>,
    dir: State<'_, HistoryDir>,
    preferences: serde_json::Value,
    keys: Vec<String>,
    preference_keys: Vec<String>,
) -> Result<serde_json::Value, String> {
    let preferences: goodgood_app::preferences::Preferences =
        serde_json::from_value(preferences).map_err(|_| "io".to_owned())?;
    let store = app.state::<SettingsStore>();
    let local = store.get();
    let mut next_settings = local.clone();
    goodgood_app::settings::changed::reset_settings(&mut next_settings, &keys)
        .map_err(|_| tr!("app.invalidRequest"))?;
    crate::settings::check_imported_hotkey(&mut next_settings).map_err(str::to_owned)?;
    let mut next_preferences = preferences.clone();
    goodgood_app::settings::changed::reset_preferences(&mut next_preferences, &preference_keys)
        .map_err(|_| tr!("app.invalidRequest"))?;
    let plan = goodgood_app::settings::transfer::ImportPlan {
        app_version: None,
        exported_at: None,
        settings: next_settings,
        preferences: next_preferences,
        changed_settings: 0,
        changed_preferences: 0,
        rules: 0,
        unknown_keys: 0,
    };
    let preferences_path = app
        .path()
        .app_config_dir()
        .map_err(|_| "io".to_owned())?
        .join("preferences.json");
    goodgood_app::settings::transfer::save_import(
        &preferences_path,
        &plan,
        &preferences,
        |saved| store.update(|current| *current = saved.clone()).map(|_| ()),
    )
    .map_err(|error| match error {
        goodgood_app::settings::transfer::ImportSaveError::Rollback => "rollbackFailed",
        _ => "io",
    })?;
    let saved = plan.settings.clone();
    apply_saved_settings(&app, &state, &dir, &saved);
    if local.update_channel != saved.update_channel {
        updater::reset(&app);
    }
    log::info!(
        "settings reset; settings={}; preferences={}",
        keys.len(),
        preference_keys.len()
    );
    Ok(serde_json::json!({
        "view": settings_view(&app),
        "preferences": plan.preferences,
    }))
}

/// Lists the local settings backups, newest first. Damaged or newer-format
/// files are included with their error code.
pub fn list_settings_backups(
    app: crate::native_runtime::Host,
) -> Result<Vec<goodgood_app::settings::backup::BackupEntry>, String> {
    let dir = settings_backup_folder(&app)?;
    Ok(goodgood_app::settings::backup::list(&dir))
}

/// Writes a manual backup of the current settings and interface preferences
/// and returns the updated list.
pub fn create_settings_backup(
    app: crate::native_runtime::Host,
    preferences: serde_json::Value,
) -> Result<Vec<goodgood_app::settings::backup::BackupEntry>, String> {
    let preferences: goodgood_app::preferences::Preferences =
        serde_json::from_value(preferences).map_err(|_| "io".to_owned())?;
    let dir = settings_backup_folder(&app)?;
    let settings = app.state::<SettingsStore>().get();
    let now = goodgood_app::settings::transfer::now_unix_secs();
    let exported_at = goodgood_app::settings::transfer::format_exported_at(now);
    goodgood_app::settings::backup::create(
        &dir,
        &settings,
        &preferences,
        env!("GOODGOOD_VERSION"),
        &exported_at,
        goodgood_app::settings::backup::BackupReason::Manual,
        now,
    )
    .map_err(|error| error.code().to_owned())?;
    log::info!("settings backup created; reason=manual");
    Ok(goodgood_app::settings::backup::list(&dir))
}

/// Deletes a local settings backup and returns the updated list.
pub fn delete_settings_backup(
    app: crate::native_runtime::Host,
    id: String,
) -> Result<Vec<goodgood_app::settings::backup::BackupEntry>, String> {
    let dir = settings_backup_folder(&app)?;
    goodgood_app::settings::backup::delete(&dir, &id).map_err(|error| error.code().to_owned())?;
    Ok(goodgood_app::settings::backup::list(&dir))
}

/// Restores a local backup: validates it and its shortcut, backs up the
/// current settings and preferences, then saves and applies the restored
/// configuration. Returns the same shape as an applied import.
pub fn restore_settings_backup(
    app: crate::native_runtime::Host,
    state: State<'_, AppState>,
    dir: State<'_, HistoryDir>,
    preferences: serde_json::Value,
    id: String,
) -> Result<serde_json::Value, String> {
    let preferences: goodgood_app::preferences::Preferences =
        serde_json::from_value(preferences).map_err(|_| "io".to_owned())?;
    let backup_dir = settings_backup_folder(&app)?;
    let store = app.state::<SettingsStore>();
    let local = store.get();
    let preferences_path = app
        .path()
        .app_config_dir()
        .map_err(|_| "io".to_owned())?
        .join("preferences.json");
    let now = goodgood_app::settings::transfer::now_unix_secs();
    let restored = goodgood_app::settings::backup::restore(
        &backup_dir,
        &id,
        &local,
        &preferences,
        &preferences_path,
        env!("GOODGOOD_VERSION"),
        now,
        crate::settings::check_imported_hotkey,
        |saved| store.update(|current| *current = saved.clone()).map(|_| ()),
    )
    .map_err(|error| error.code().to_owned())?;
    let plan = restored.plan;
    let saved = plan.settings.clone();
    apply_saved_settings(&app, &state, &dir, &saved);
    if local.update_channel != saved.update_channel {
        updater::reset(&app);
    }
    log::info!(
        "settings restored from backup; changed_settings={}; changed_preferences={}; rules={}",
        plan.changed_settings,
        plan.changed_preferences,
        plan.rules
    );
    Ok(serde_json::json!({
        "view": settings_view(&app),
        "preferences": plan.preferences,
        "changedSettings": plan.changed_settings,
        "changedPreferences": plan.changed_preferences,
        "rules": plan.rules,
        "unknownKeys": plan.unknown_keys,
    }))
}

/// What the rules would do to the programs running now, without doing it:
/// the preview asks the engine the live rules use and reads only the
/// processor sets of the matched programs. `rule_id` names the rule to list
/// (empty lists them all), and that rule is previewed as if it were enabled,
/// so a rule can be looked at before it is switched on. It runs on a request
/// thread when the user asks, never from the sampler.
pub fn preview_rules(
    state: State<'_, AppState>,
    latest: State<'_, Latest>,
    rules: Vec<ProcessRule>,
    rule_id: String,
) -> RulePreview {
    let mut rules = rules;
    let Some(snapshot) = latest.0.read().unwrap().clone() else {
        return RulePreview::default();
    };
    if let Some(rule) = rules.iter_mut().find(|r| r.id == rule_id) {
        rule.enabled = true;
    }
    let mut engine = RuleEngine::with_cpu((*snapshot.hardware.cpu).clone());
    engine.set_rules(rules);
    let own = std::process::id();
    let context = preview::Context {
        self_elevated: state.elevated,
        // An elevated GoodGood runs the rules itself and never asks the service.
        service_available: !state.elevated && state.rules.service_available(),
        own_session: snapshot
            .processes
            .iter()
            .find(|p| p.pid == own)
            .map(|p| p.session_id),
        limits: preview::Limits::default(),
    };
    preview::preview(
        &engine,
        snapshot.processes.iter().map(|p| CurrentProcess {
            pid: p.pid,
            create_time: p.create_time,
            name: &p.name,
            base_priority: p.base_priority,
            efficiency: p.efficiency,
            elevated: p.facts.elevated,
            session_id: p.session_id,
        }),
        &context,
        (!rule_id.is_empty()).then_some(rule_id.as_str()),
        actions::read_affinity,
    )
}

/// The events of the rules after `since` (0 for all that are kept).
pub fn rule_events(state: State<'_, AppState>, since: u64) -> EventsView {
    state.rules.events(since)
}

/// The containers of a local Docker engine, read-only, one round of the
/// containers page's poll. The interface asks only while that page is open
/// and the window is shown; nothing is opened or polled otherwise.
pub fn list_containers(state: State<'_, DockerState>) -> ContainerView {
    state.read()
}

/// One container's read-only details, fetched with a `GET` when its row is
/// selected.
pub fn container_details(
    state: State<'_, DockerState>,
    id: String,
) -> Result<goodgood_core::docker::ContainerDetails, String> {
    state.details(&id).map_err(str::to_owned)
}

/// Every present device with judgments, system information and counts, for the
/// devices page.
pub fn list_devices() -> Result<devices::DeviceListView, String> {
    devices::list_devices()
}

/// Read-only inventory of published third-party driver packages in the
/// DriverStore. `active_infs` names the INF files present devices currently use.
pub fn list_driver_store(
    active_infs: Vec<String>,
) -> goodgood_core::devices::driver_store::DriverStoreView {
    let active: std::collections::HashSet<String> = active_infs
        .into_iter()
        .map(|inf| inf.to_ascii_lowercase())
        .collect();
    goodgood_core::devices::driver_store::read(&active)
}

/// Saves the shown device list as CSV or HTML to a chosen file.
pub fn devices_save(
    view: crate::commands::devices::DeviceListView,
    include_software: bool,
    format: String,
) -> crate::commands::devices::Saved {
    devices::save(&view, include_software, &format)
}

/// Opens Windows Device Manager with standard rights.
pub fn open_device_manager(app: crate::native_runtime::Host) -> Result<(), String> {
    devices::open_device_manager(app)
}

/// Follows device arrivals and removals until `stop_devices_watch`.
pub fn watch_devices(app: crate::native_runtime::Host) -> Result<(), String> {
    devices::watch_devices(app)
}

pub fn stop_devices_watch() {
    devices::stop_watch();
}

/// Starts or stops recording external storage dropouts; off removes the watcher.
pub fn set_device_dropout(
    app: crate::native_runtime::Host,
    enabled: bool,
    sequence: u64,
) -> Result<(), String> {
    devices::set_device_dropout(&app, enabled, sequence)
}

/// Saved external storage dropouts, newest first with the total count.
pub fn device_dropouts(app: crate::native_runtime::Host) -> devices::DropoutListView {
    devices::device_dropouts(&app)
}

/// Deletes the saved external storage dropout records.
pub fn clear_device_dropouts(app: crate::native_runtime::Host) -> Result<(), String> {
    devices::clear_device_dropouts(&app)
}

/// One read-only security audit (`goodgood_core::audit`), run when the user
/// presses the button and never polled. Not in the interface-thread list in
/// `frontend/backend.rs`, so it runs on its own thread.
pub fn run_audit() -> goodgood_core::audit::Report {
    let generation = evidence::generation();
    let report = goodgood_core::audit::run(None);
    evidence::keep(generation, &report);
    #[cfg(feature = "remediation")]
    remedy::remember(&report);
    report
}

/// Drops the reports kept for the evidence folder: the page was turned off.
pub fn audit_forget() {
    evidence::forget();
    #[cfg(feature = "remediation")]
    remedy::forget();
}

/// Screenshots for one item, chosen in a native dialog and checked at once.
pub fn audit_attach_pick(
    app: crate::native_runtime::Host,
    item: String,
) -> Option<crate::commands::evidence::Picked> {
    evidence::pick(&app, item)
}

/// Photographs the Windows windows of the report's items, when the user asks
/// for it: they open and close on the desktop. Runs on its own thread for
/// minutes.
pub fn audit_capture(checked_at: i64) -> Option<crate::commands::evidence::Captured> {
    evidence::capture(checked_at)
}

/// Starts GoodGood again with administrator rights (the Windows prompt), which
/// checks and, with `capture`, photographs the windows. This one ends then.
pub fn audit_elevate(app: crate::native_runtime::Host, capture: bool) -> Result<(), String> {
    let next = if capture {
        crate::admin::Continue::Capture
    } else {
        crate::admin::Continue::Check
    };
    crate::admin::reopen_elevated(&app, next)
}

/// Starts GoodGood again with administrator rights (the Windows prompt), which
/// opens the logs page on `period`. This one ends then.
pub fn logs_elevate(
    app: crate::native_runtime::Host,
    period: crate::admin::LogPeriod,
) -> Result<(), String> {
    crate::admin::reopen_elevated(&app, crate::admin::Continue::Logs(period))
}

/// Picks one or more event log files to open; None when the dialog is cancelled.
pub fn logs_pick_open() -> Option<Vec<String>> {
    logs::pick_open()
}

/// Saves CSV text to a file chosen with the native save dialog.
pub fn logs_save_csv(name: String, content: String) -> crate::commands::logs::Saved {
    logs::save_csv(name, content)
}

/// Exports one channel or event log file to a chosen `.evtx` file.
pub fn logs_save_evtx(
    name: String,
    channel: Option<String>,
    file: Option<String>,
    query: String,
) -> crate::commands::logs::Saved {
    logs::save_evtx(name, channel, file, query)
}

/// Ends it and closes the window at hand; what was taken before is kept.
pub fn audit_capture_stop() {
    evidence::stop_capture();
}

/// Picks the folder for the report summary step, with the default subfolder name.
pub fn audit_evidence_folder(
    app: crate::native_runtime::Host,
) -> Option<crate::commands::evidence::FolderChoice> {
    evidence::pick_folder(&app)
}

/// Writes the evidence folder into one chosen in a native dialog, from the
/// report the page shows (`checked_at`). Nothing is written when an input is
/// refused.
#[allow(clippy::too_many_arguments)]
pub fn audit_evidence(
    app: crate::native_runtime::Host,
    asset_id: Option<String>,
    before: crate::commands::evidence::Before,
    attachments: Vec<crate::commands::evidence::Attach>,
    sensitive: bool,
    logs: bool,
    mark: Option<goodgood_core::audit::evidence::MarkStyle>,
    checked_at: i64,
    exceptions: std::collections::BTreeMap<String, String>,
    parent: Option<String>,
    folder: Option<String>,
) -> crate::commands::evidence::Outcome {
    evidence::save(
        &app,
        evidence::Input {
            asset_id,
            before,
            attachments,
            sensitive,
            logs,
            mark,
            checked_at,
            exceptions,
            parent,
            folder,
        },
    )
}

/// Shows the printer chooser and prints the kept report on the chosen device
/// context. Runs on a worker thread so the interface keeps answering while the
/// dialog is open and the job spools.
pub fn audit_print(
    app: crate::native_runtime::Host,
    checked_at: i64,
    attachments: Vec<crate::commands::evidence::Attach>,
    exceptions: std::collections::BTreeMap<String, String>,
) -> crate::commands::print::Outcome {
    print::run(&app, checked_at, &attachments, exceptions)
}

/// Opens the evidence folder written last; the page names no path.
pub fn audit_open_evidence() -> Result<(), String> {
    let folder = evidence::saved_folder()
        .filter(|folder| folder.is_dir())
        .ok_or_else(|| tr!("auditPage.evidence.openFailed"))?;
    open_folder(&folder)
}

fn evidence_file_command(file: &std::path::Path) -> String {
    crate::tasks::quote(&file.to_string_lossy())
}

/// Opens one of the report files written last in its default program, with
/// the account's standard rights: the folder is user-writable, so an elevated
/// GoodGood must not hand its own token to the program chosen for the file.
pub fn audit_open_evidence_file(
    app: crate::native_runtime::Host,
    format: String,
) -> Result<(), String> {
    let file =
        evidence::saved_report(&format).ok_or_else(|| tr!("auditPage.evidence.openFailed"))?;
    let owner = app
        .get_window("main")
        .and_then(|window| window.hwnd().ok())
        .map_or(0, |handle| handle.0 as usize);
    crate::tasks::launch(owner, evidence_file_command(&file), false)
        .map_err(|_| tr!("auditPage.evidence.openFailed"))
}

/// Explorer at a folder; quoted, as it would split a path at a comma.
fn open_folder(folder: &std::path::Path) -> Result<(), String> {
    std::process::Command::new("explorer.exe")
        .raw_arg(format!("\"{}\"", folder.display()))
        .spawn()
        .map(|_| ())
        .map_err(|e| e.to_string())
}

/// The plan the review dialog shows, read and not written. Without `items`:
/// every item that can be offered, from a fresh check. With them: exactly what
/// applying those would change. `generation` names the dialog's session, so a
/// late whole plan of an older one does not replace the kept check. Runs on its
/// own thread. The remedy commands answer with an error in a build without
/// remedies.
pub fn audit_plan(
    items: Option<Vec<String>>,
    generation: Option<u64>,
) -> Result<serde_json::Value, String> {
    #[cfg(feature = "remediation")]
    return Ok(remedy::plan(items, generation));
    #[cfg(not(feature = "remediation"))]
    {
        let _ = (items, generation);
        Err(goodgood_core::tr!("app.invalidRequest"))
    }
}

/// Applies the approved items through this program's command line, started
/// with administrator rights (the Windows prompt) and waited for. Nothing is
/// written unless its plan has the digest of the one shown (`plan`).
pub fn audit_apply(items: Vec<String>, plan: String) -> Result<serde_json::Value, String> {
    #[cfg(feature = "remediation")]
    return remedy::apply_arguments(&items, &plan)
        .map(|arguments| remedy::run_elevated("audit apply elevation", &arguments))
        .ok_or_else(|| goodgood_core::tr!("app.invalidRequest"));
    #[cfg(not(feature = "remediation"))]
    {
        let _ = (items, plan);
        Err(goodgood_core::tr!("app.invalidRequest"))
    }
}

/// Puts the saved values back, the same way: of `items`, or of everything ever
/// applied when there are none.
pub fn audit_rollback(items: Vec<String>) -> Result<serde_json::Value, String> {
    #[cfg(feature = "remediation")]
    return remedy::rollback_arguments(&items)
        .map(|arguments| remedy::run_elevated("audit rollback elevation", &arguments))
        .ok_or_else(|| goodgood_core::tr!("app.invalidRequest"));
    #[cfg(not(feature = "remediation"))]
    {
        let _ = items;
        Err(goodgood_core::tr!("app.invalidRequest"))
    }
}

#[cfg(feature = "remediation")]
mod remedy {
    use goodgood_app::tasks::{Handle, wide};
    use goodgood_core::audit::{
        self, Finding, Grade, Report, Status, catalog,
        remedy::{
            Kind,
            plan::{self, Plan, Selection},
            system::Windows,
            targets::AccountField,
        },
    };
    use serde_json::{Value, json};
    use std::sync::{Mutex, PoisonError};
    use windows::Win32::Foundation::{ERROR_CANCELLED, GetLastError, WAIT_OBJECT_0};
    use windows::Win32::System::Threading::{GetExitCodeProcess, INFINITE, WaitForSingleObject};
    use windows::Win32::UI::Shell::{
        SEE_MASK_FLAG_NO_UI, SEE_MASK_NOASYNC, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW,
        ShellExecuteExW,
    };
    use windows::Win32::UI::WindowsAndMessaging::SW_HIDE;
    use windows::core::{PCWSTR, w};

    /// The check the open review plans from, so that a changed choice reads the
    /// values again and not the whole check. The elevated run checks afresh and
    /// compares the plans.
    #[derive(Default)]
    struct Checked {
        report: Option<Report>,
        /// The newest review generation that asked for a plan. A whole plan
        /// that finishes late for an older dialog does not replace the report.
        generation: u64,
        /// Increases whenever the kept report is replaced or dropped, so a plan
        /// that started before a page check does not put its older check back.
        epoch: u64,
    }

    static CHECKED: Mutex<Checked> = Mutex::new(Checked {
        report: None,
        generation: 0,
        epoch: 0,
    });

    impl Checked {
        fn remember(&mut self, report: &Report) {
            self.report = Some(report.clone());
            self.epoch = self.epoch.wrapping_add(1);
        }

        fn forget(&mut self) {
            self.report = None;
            self.epoch = self.epoch.wrapping_add(1);
        }

        /// Starts a plan for `generation`: the kept report for a preview, the
        /// epoch it must still be at to save what a whole plan reads.
        fn begin(&mut self, preview: bool, generation: Option<u64>) -> (u64, Option<Report>) {
            if let Some(generation) = generation {
                self.generation = self.generation.max(generation);
            }
            let kept = preview.then(|| self.report.clone()).flatten();
            (self.epoch, kept)
        }

        /// Saves what a whole plan read unless a newer generation or page check
        /// has taken over since `begin`.
        fn finish(&mut self, report: &Report, generation: Option<u64>, epoch: u64) -> bool {
            let current = generation.is_none_or(|generation| self.generation == generation)
                && self.epoch == epoch;
            if current {
                self.report = Some(report.clone());
            }
            current
        }
    }

    /// Keeps the report of the page's check, so a review opened afterwards
    /// plans from the values the page shows and not an earlier check.
    pub(super) fn remember(report: &Report) {
        CHECKED
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remember(report);
    }

    /// Drops the kept report when the page is turned off.
    pub(super) fn forget() {
        CHECKED
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .forget();
    }

    pub(super) fn plan(items: Option<Vec<String>>, generation: Option<u64>) -> Value {
        let (epoch, kept) = CHECKED
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .begin(items.is_some(), generation);
        let report = match kept {
            Some(report) => report,
            None => {
                let report = audit::run(None);
                CHECKED
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .finish(&report, generation, epoch);
                report
            }
        };
        // The same selection the command line makes of `--items`, with no
        // values for the items that need a policy file.
        let plan_of = |items| {
            let selection = Selection {
                items,
                ..Selection::default()
            };
            plan::plan(&report, &selection, &Windows::reader())
        };
        match items {
            Some(items) => view(&plan_of(items), &report),
            None => {
                let mut view = view(&offered(&candidates(&report), plan_of), &report);
                view["unread"] = json!(unread(&report.findings));
                view["elevated"] = json!(report.elevated);
                view
            }
        }
    }

    fn remediable(id: &str) -> bool {
        catalog::find(id).is_some_and(|item| matches!(item.grade, Grade::Auto | Grade::Approve))
    }

    /// The vulnerable and manually checked items a program may change.
    fn candidates(report: &Report) -> Vec<String> {
        report
            .findings
            .iter()
            .filter(|finding| {
                matches!(finding.status, Status::Vulnerable | Status::Manual)
                    && remediable(finding.id)
            })
            .map(|finding| finding.id.to_owned())
            .collect()
    }

    /// Items a program may change that could not be read well enough to be
    /// among them.
    pub(super) fn unread(findings: &[Finding]) -> Vec<&'static str> {
        findings
            .iter()
            .filter(|finding| {
                finding.status == Status::Unreadable
                    || finding.partial
                        && !matches!(
                            finding.status,
                            Status::Vulnerable | Status::Manual | Status::NotApplicable
                        )
            })
            .map(|finding| finding.id)
            .filter(|id| remediable(id))
            .collect()
    }

    /// The plan of all the candidates, and for those without a step in it the
    /// step they have alone: another item's step may hold their value already,
    /// yet they can be chosen without it.
    pub(super) fn offered(candidates: &[String], plan_of: impl Fn(Vec<String>) -> Plan) -> Plan {
        let mut all = plan_of(candidates.to_vec());
        for id in candidates {
            if all.steps.iter().any(|step| step.item == id) {
                continue;
            }
            let mut alone = plan_of(vec![id.clone()]);
            if !alone.steps.is_empty() {
                all.skipped.retain(|skipped| &skipped.item != id);
                all.steps.append(&mut alone.steps);
                all.skipped.append(&mut alone.skipped);
            }
        }
        all
    }

    /// The unit a number of the target is shown in.
    fn unit(kind: Kind) -> &'static str {
        match kind {
            Kind::Account(AccountField::MaxAge | AccountField::MinAge) => "days",
            Kind::Account(AccountField::LockoutDuration | AccountField::LockoutWindow) => "minutes",
            Kind::LogSize(_) => "bytes",
            Kind::Audit(_) => "audit",
            Kind::Template(_) | Kind::Guest => "switch",
            _ => "",
        }
    }

    /// The plan as the review dialog reads it.
    pub(super) fn view(plan: &Plan, report: &Report) -> Value {
        let steps: Vec<Value> = plan
            .steps
            .iter()
            .map(|step| {
                let changes: Vec<Value> = step
                    .edits
                    .iter()
                    .map(|edit| {
                        let target = edit.change.target;
                        json!({
                            "target": target.id,
                            "unit": unit(target.kind),
                            "before": edit.before,
                            "after": edit.change.setting,
                            "reversible": target.reversible(),
                        })
                    })
                    .collect();
                let manual = report
                    .findings
                    .iter()
                    .any(|finding| finding.id == step.item && finding.status == Status::Manual);
                json!({
                    "item": step.item,
                    "effect": step.effect,
                    "manual": manual,
                    "after": step.after,
                    "changes": changes,
                })
            })
            .collect();
        json!({"steps": steps, "skipped": plan.skipped, "digest": plan.digest()})
    }

    /// The numbers of the catalog a program changes, joined; anything else
    /// does not reach the elevated process. Empty for none.
    fn numbers(items: &[String]) -> Option<String> {
        let ids = items
            .iter()
            .map(|id| {
                catalog::find(id)
                    .filter(|item| remediable(item.id))
                    .map(|item| item.id)
            })
            .collect::<Option<Vec<_>>>()?;
        Some(ids.join(","))
    }

    pub(super) fn apply_arguments(items: &[String], digest: &str) -> Option<String> {
        let ids = numbers(items)?;
        let hex = digest.len() == 64 && digest.bytes().all(|byte| byte.is_ascii_hexdigit());
        (!ids.is_empty() && hex)
            .then(|| format!("--cli audit apply --items {ids} --expect-plan {digest}"))
    }

    pub(super) fn rollback_arguments(items: &[String]) -> Option<String> {
        let ids = numbers(items)?;
        Some(if ids.is_empty() {
            "--cli audit rollback".to_owned()
        } else {
            format!("--cli audit rollback --items {ids}")
        })
    }

    /// How an elevated run went: its exit code, or the Win32 error that kept it
    /// from starting or from being followed to its end.
    #[derive(Debug, Clone, Copy)]
    pub(super) enum Ran {
        Exited(u32),
        NotStarted(u32),
        Unknown(u32),
    }

    pub(super) fn ending(ran: Ran) -> Value {
        let (state, code) = match ran {
            Ran::Exited(0) => ("done", 0),
            Ran::Exited(code) => ("failed", code),
            Ran::NotStarted(code) if code == ERROR_CANCELLED.0 => ("cancelled", code),
            Ran::NotStarted(code) => ("notStarted", code),
            Ran::Unknown(code) => ("unknown", code),
        };
        json!({"state": state, "code": code})
    }

    pub(super) fn run_elevated(stage: &'static str, arguments: &str) -> Value {
        let ran = launch(arguments);
        match ran {
            Ran::Exited(0) => {}
            Ran::NotStarted(code) if code == ERROR_CANCELLED.0 => {}
            Ran::Exited(code) | Ran::NotStarted(code) | Ran::Unknown(code) => {
                goodgood_core::diagnostics::warn(stage, format_args!("code {code}"));
            }
        }
        ending(ran)
    }

    fn code(error: windows::core::Error) -> u32 {
        let result = error.code().0 as u32;
        // HRESULT_FROM_WIN32 keeps the Win32 code in the low half.
        if result & 0xFFFF_0000 == 0x8007_0000 {
            result & 0xFFFF
        } else {
            result
        }
    }

    /// Starts this executable with the `runas` verb, without a window, and
    /// waits for it.
    fn launch(arguments: &str) -> Ran {
        let executable = match std::env::current_exe() {
            Ok(executable) => executable,
            Err(error) => {
                return Ran::NotStarted(error.raw_os_error().unwrap_or_default() as u32);
            }
        };
        let file = wide(&executable.to_string_lossy());
        let parameters = wide(arguments);
        let mut info = SHELLEXECUTEINFOW {
            cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
            fMask: SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC | SEE_MASK_FLAG_NO_UI,
            lpVerb: w!("runas"),
            lpFile: PCWSTR(file.as_ptr()),
            lpParameters: PCWSTR(parameters.as_ptr()),
            nShow: SW_HIDE.0,
            ..Default::default()
        };
        if let Err(error) = unsafe { ShellExecuteExW(&mut info) } {
            return Ran::NotStarted(code(error));
        }
        // From here on it has started, and may have changed settings.
        if info.hProcess.is_invalid() {
            // ERROR_INVALID_HANDLE: nothing to wait for.
            return Ran::Unknown(6);
        }
        let process = Handle(info.hProcess);
        if unsafe { WaitForSingleObject(process.0, INFINITE) } != WAIT_OBJECT_0 {
            return Ran::Unknown(unsafe { GetLastError() }.0);
        }
        let mut exit = 0;
        match unsafe { GetExitCodeProcess(process.0, &mut exit) } {
            Ok(()) => Ran::Exited(exit),
            Err(error) => Ran::Unknown(code(error)),
        }
    }

    #[cfg(test)]
    mod tests {
        use super::{
            Ran, apply_arguments, candidates, ending, forget, offered, remember,
            rollback_arguments, unread, view,
        };
        use goodgood_core::audit::remedy::{
            Change, Kind, Setting, Target,
            plan::{Edit, Effect, Plan, Skip, Skipped, Step},
        };
        use goodgood_core::audit::{
            Domain, Finding, OsInfo, Profile, Report, SCHEMA, STANDARD, Status, Summary,
        };

        fn items(ids: &[&str]) -> Vec<String> {
            ids.iter().map(|id| id.to_string()).collect()
        }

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

        #[test]
        fn audit_plan_remember_keeps_the_latest_check_and_forget_drops_it() {
            let checked = || {
                super::CHECKED
                    .lock()
                    .unwrap()
                    .report
                    .as_ref()
                    .map(|r| r.checked_at)
            };
            remember(&report(10));
            assert_eq!(checked(), Some(10));
            remember(&report(20));
            assert_eq!(checked(), Some(20));
            forget();
            assert_eq!(checked(), None);
        }

        #[test]
        fn a_late_plan_of_an_older_generation_does_not_replace_the_kept_check() {
            let mut checked = super::Checked::default();
            // A whole plan of an older dialog started before the page check ended.
            let (epoch, kept) = checked.begin(false, Some(1));
            assert!(kept.is_none());
            checked.remember(&report(10));
            assert!(!checked.finish(&report(5), Some(1), epoch));
            assert_eq!(checked.report.as_ref().map(|r| r.checked_at), Some(10));

            // A newer dialog then asks for its preview: the older whole plan is late.
            let (epoch, _) = checked.begin(false, Some(2));
            let preview = checked.begin(true, Some(3)).1;
            assert_eq!(preview.as_ref().map(|r| r.checked_at), Some(10));
            assert!(!checked.finish(&report(20), Some(2), epoch));
            assert_eq!(checked.report.as_ref().map(|r| r.checked_at), Some(10));

            // A plan of the newest generation still saves the check it read.
            let (epoch, _) = checked.begin(false, Some(3));
            assert!(checked.finish(&report(30), Some(3), epoch));
            assert_eq!(checked.report.as_ref().map(|r| r.checked_at), Some(30));

            // Turning the page off also keeps an earlier plan from saving.
            let (epoch, _) = checked.begin(false, Some(4));
            checked.forget();
            assert!(!checked.finish(&report(40), Some(4), epoch));
            assert!(checked.report.is_none());
        }

        #[test]
        fn only_catalog_numbers_and_a_digest_reach_the_command_line() {
            let digest = "a".repeat(64);
            assert_eq!(
                apply_arguments(&items(&["W-10", "W-04"]), &digest),
                Some(format!(
                    "--cli audit apply --items W-10,W-04 --expect-plan {digest}"
                ))
            );
            for refused in [
                &[][..],
                &["W-10", "W-99"],
                // Guidance only, and access impact.
                &["W-01"],
                &["W-11"],
                &["W-10 --profile x"],
                &["W-10,W-52"],
            ] {
                let refused = items(refused);
                assert_eq!(apply_arguments(&refused, &digest), None, "{refused:?}");
            }
            for digest in ["", "abc", &format!("{} --x", "a".repeat(60))] {
                assert_eq!(apply_arguments(&items(&["W-10"]), digest), None);
            }
            assert_eq!(
                rollback_arguments(&[]).as_deref(),
                Some("--cli audit rollback")
            );
            assert_eq!(
                rollback_arguments(&items(&["W-50"])).as_deref(),
                Some("--cli audit rollback --items W-50")
            );
            assert_eq!(rollback_arguments(&items(&["W-50 --x"])), None);
        }

        #[test]
        fn a_refused_prompt_and_a_lost_run_are_told_from_a_failed_one() {
            assert_eq!(ending(Ran::Exited(0))["state"], "done");
            assert_eq!(ending(Ran::Exited(1))["state"], "failed");
            assert_eq!(ending(Ran::NotStarted(1223))["state"], "cancelled");
            assert_eq!(ending(Ran::NotStarted(2))["state"], "notStarted");
            assert_eq!(ending(Ran::Unknown(6))["state"], "unknown");
            // An exit code is not a launch error, whatever its number.
            assert_eq!(ending(Ran::Exited(1223))["state"], "failed");
        }

        fn skipped(item: &str, reason: Skip) -> Skipped {
            Skipped {
                item: item.into(),
                reason,
                error: None,
            }
        }

        #[test]
        fn what_could_not_be_read_is_listed_and_not_just_left_out() {
            let finding = Finding::new;
            let findings = [
                finding("W-40", Status::Unreadable),
                finding("W-04", Status::Good).partial(),
                // Already among the candidates.
                finding("W-10", Status::Vulnerable).partial(),
                // Manually checked items are offered among the steps.
                finding("W-34", Status::Manual).partial(),
                finding("W-05", Status::Manual),
                finding("W-08", Status::NotApplicable).partial(),
                finding("W-52", Status::Good),
                // Guidance only: no program changes it.
                finding("W-01", Status::Unreadable),
            ];
            assert_eq!(unread(&findings), ["W-40", "W-04"]);
        }

        #[test]
        fn an_item_hidden_by_anothers_value_is_still_offered() {
            let step = |item: &'static str| Step {
                item,
                edits: Vec::new(),
                effect: Effect::Now,
                after: None,
            };
            // Together W-04 covers W-08; W-40 is refused either way.
            let plan = offered(&items(&["W-04", "W-08", "W-40"]), |asked| {
                match asked.join(",").as_str() {
                    "W-08" => Plan {
                        steps: vec![step("W-08")],
                        skipped: Vec::new(),
                    },
                    "W-40" => Plan {
                        steps: Vec::new(),
                        skipped: vec![skipped("W-40", Skip::NeedsItem)],
                    },
                    _ => Plan {
                        steps: vec![step("W-04")],
                        skipped: vec![
                            skipped("W-08", Skip::AlreadySet),
                            skipped("W-40", Skip::NeedsRestart),
                        ],
                    },
                }
            });
            let steps: Vec<_> = plan.steps.iter().map(|step| step.item).collect();
            assert_eq!(steps, ["W-04", "W-08"]);
            assert_eq!(plan.skipped, [skipped("W-40", Skip::NeedsRestart)]);
        }

        #[test]
        fn candidates_offer_vulnerable_and_manual_items_a_program_may_change() {
            let mut report = report(0);
            report.findings = vec![
                Finding::new("W-34", Status::Manual),
                Finding::new("W-10", Status::Manual),
                Finding::new("W-04", Status::Vulnerable),
                Finding::new("W-13", Status::Good),
                Finding::new("W-01", Status::Manual),
                Finding::new("W-15", Status::Unreadable),
                Finding::new("PC-01", Status::Manual),
            ];
            assert_eq!(candidates(&report), ["W-34", "W-10", "W-04", "PC-01"]);
        }

        #[test]
        fn the_view_marks_what_cannot_be_put_back() {
            static SECRET: Target = Target {
                id: "test.secret",
                kind: Kind::Secret {
                    path: "test",
                    name: "test",
                },
            };
            let mut report = report(0);
            report.findings.push(Finding::new("W-52", Status::Manual));
            let view = view(
                &Plan {
                    steps: vec![Step {
                        item: "W-52",
                        edits: vec![Edit {
                            change: Change {
                                target: &SECRET,
                                setting: Setting::Missing,
                            },
                            before: Setting::Secret,
                        }],
                        effect: Effect::NextSignIn,
                        after: None,
                    }],
                    skipped: vec![Skipped {
                        item: "W-41".into(),
                        reason: Skip::NeedsParameter,
                        error: None,
                    }],
                },
                &report,
            );
            let change = &view["steps"][0]["changes"][0];
            assert_eq!(change["reversible"], false);
            assert_eq!(change["before"]["type"], "secret");
            assert_eq!(view["steps"][0]["effect"], "nextSignIn");
            assert_eq!(view["steps"][0]["manual"], true);
            assert_eq!(view["skipped"][0]["reason"], "needsParameter");
        }

        #[test]
        fn the_view_marks_only_manually_checked_items() {
            let step = |item: &'static str| Step {
                item,
                edits: Vec::new(),
                effect: Effect::Now,
                after: None,
            };
            let mut report = report(0);
            report.findings.push(Finding::new("W-34", Status::Manual));
            let view = view(
                &Plan {
                    steps: vec![step("W-34"), step("W-10")],
                    skipped: Vec::new(),
                },
                &report,
            );
            assert_eq!(view["steps"][0]["manual"], true);
            assert_eq!(view["steps"][1]["manual"], false);
        }
    }
}

/// Power plans for the rule editor. Not in the interface-thread list in
/// `frontend/backend.rs`, so it runs on its own thread.
pub fn power_schemes() -> goodgood_core::power::PlanList {
    goodgood_core::power::plan_list()
}

// ---- History --------------------------------------------------------------------

/// Unix ms of the first and last recorded frame.
pub fn history_range(dir: State<'_, HistoryDir>) -> Option<(i64, i64)> {
    core_history::range(&dir.0)
}

pub fn history_series(
    dir: State<'_, HistoryDir>,
    from: i64,
    to: i64,
    buckets: usize,
) -> Vec<HistoryPoint> {
    core_history::series(&dir.0, from, to, buckets.min(4096))
}

pub fn history_moment(dir: State<'_, HistoryDir>, ts: i64) -> Option<HistoryMoment> {
    core_history::moment(&dir.0, ts)
}

/// Process instances whose memory grew steadily in `[from, to]`.
pub fn history_memory_trends(
    dir: State<'_, HistoryDir>,
    from: i64,
    to: i64,
) -> HistoryMemoryTrends {
    core_history::memory_trends(&dir.0, from, to)
}

pub fn history_usage(dir: State<'_, HistoryDir>) -> HistoryUsage {
    let mut usage = core_history::usage(&dir.0);
    usage.bytes = usage
        .bytes
        .saturating_add(goodgood_core::watch::WatchRecorder::storage_bytes(&dir.0));
    usage
}

/// Exports the chosen period into system and process CSV files picked with
/// the native save dialogs.
pub fn history_export(dir: State<'_, HistoryDir>, from: i64, to: i64) -> history::Saved {
    history::export(&dir.0, from, to)
}

/// Explicit observation runs on the sampler, where its file and instance handle live.
pub fn watch_process(
    state: State<'_, AppState>,
    dir: State<'_, HistoryDir>,
    action: goodgood_core::watch::WatchAction,
) -> Result<Option<goodgood_core::watch::WatchView>, String> {
    use goodgood_core::watch::WatchError;
    let (tx, rx) = std::sync::mpsc::channel();
    state
        .sampler
        .send(Control::Watch(dir.0.clone(), action, tx));
    let result = rx
        .recv_timeout(std::time::Duration::from_secs(5))
        .map_err(|_| tr!("history.watch.error.unavailable"))?;
    result.map_err(|error| {
        goodgood_core::i18n::text(match error {
            WatchError::Identity => "history.watch.error.identity",
            WatchError::Access => "history.watch.error.access",
            WatchError::Existing => "history.watch.error.existing",
            WatchError::Missing => "history.watch.error.missing",
            WatchError::Storage => "history.watch.error.storage",
            WatchError::Invalid => "history.watch.error.invalid",
        })
    })
}

/// Starts or stops recording; what is already recorded stays until it expires.
pub fn set_history_enabled(
    app: crate::native_runtime::Host,
    state: State<'_, AppState>,
    dir: State<'_, HistoryDir>,
    enabled: bool,
) -> Result<SettingsView, String> {
    app.state::<SettingsStore>()
        .update(|s| s.history = enabled)
        .map_err(|e| e.to_string())?;
    state
        .sampler
        .send(Control::SetHistoryDir(enabled.then(|| dir.0.clone())));
    // The rule events file follows the same setting.
    state.rules.set_events_persist(enabled);
    Ok(settings_view(&app))
}

static SENSOR_CHANGE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// The explicit switch action may request UAC; startup never does. Persist
/// only after the driver is ready, so cancellation/failure leaves it off.
pub fn set_kernel_sensors(
    app: crate::native_runtime::Host,
    state: State<'_, AppState>,
    enabled: bool,
) -> Result<SettingsView, String> {
    use std::sync::atomic::Ordering;
    if SENSOR_CHANGE.swap(true, Ordering::AcqRel) {
        return Err(tr!("sensorSetup.busy"));
    }
    struct Change;
    impl Drop for Change {
        fn drop(&mut self) {
            SENSOR_CHANGE.store(false, Ordering::Release);
        }
    }
    let _change = Change;
    if enabled {
        goodgood_service::driver::ensure_ready().inspect_err(|error| {
            goodgood_core::diagnostics::warn(
                "kernel sensor preparation failed",
                format!(
                    "{}; PawnIO state after failure: {}",
                    goodgood_core::diagnostics::failure(error),
                    goodgood_service::driver::diagnostic_status()
                ),
            );
        })?;
    }
    app.state::<SettingsStore>()
        .update(|s| s.kernel_sensors = enabled)
        .map_err(|e| e.to_string())?;
    state.sampler.send(Control::SetKernelSensors(enabled));
    Ok(settings_view(&app))
}

/// Deletes all recorded history.
pub fn clear_history(state: State<'_, AppState>, dir: State<'_, HistoryDir>) -> Result<(), String> {
    // The recorded rule events are part of the history.
    let events = state.rules.clear_events();
    let (tx, rx) = std::sync::mpsc::channel();
    state.sampler.send(Control::ClearHistory(dir.0.clone(), tx));
    match rx.recv_timeout(Duration::from_secs(10)) {
        Ok(result) => result.map_err(|e| {
            goodgood_core::diagnostics::file_failure("history clear", &dir.0, &e);
            e.to_string()
        }),
        Err(error) => {
            goodgood_core::diagnostics::warn("history clear", format!("sampler_reply={error:?}"));
            Err(tr!("host.samplerStalled"))
        }
    }?;
    events.map_err(|e| e.to_string())
}

pub fn quit(app: crate::native_runtime::Host) {
    if app.state::<SettingsStore>().get().update_auto_install {
        updater::install_on_quit(&app);
    }
    app.exit(0);
}

// ---- Updates --------------------------------------------------------------------

pub fn update_status(app: crate::native_runtime::Host) -> UpdateStatus {
    updater::status(&app)
}

/// Starts a check; progress arrives as `update-status` events.
pub fn check_update(app: crate::native_runtime::Host) -> UpdateStatus {
    let handle = app.clone();
    crate::async_runtime::spawn(async move { updater::check(&handle).await });
    updater::status(&app)
}

/// Runs the downloaded installer; GoodGood exits and the installer relaunches it.
pub fn install_update(app: crate::native_runtime::Host) -> Result<(), updater::InstallError> {
    updater::install(&app)
}

pub fn set_update_settings(
    app: crate::native_runtime::Host,
    check: bool,
    auto_install: bool,
    channel: UpdateChannel,
) -> Result<SettingsView, String> {
    let store = app.state::<SettingsStore>();
    let previous = store.get();
    store
        .update(|s| {
            s.update_check = check;
            s.update_auto_install = auto_install;
            s.update_channel = channel;
        })
        .map_err(|e| e.to_string())?;
    // A downloaded update belongs to the old channel; look at the new one now.
    // Turning automatic checking off drops a waiting update and its dot.
    if previous.update_channel != channel {
        updater::reset(&app);
        let handle = app.clone();
        crate::async_runtime::spawn(async move { updater::check(&handle).await });
    } else if previous.update_check != check {
        updater::reset(&app);
        if check {
            let handle = app.clone();
            crate::async_runtime::spawn(async move { updater::check(&handle).await });
        }
    }
    Ok(settings_view(&app))
}

pub fn open_release_page(version: String) -> Result<(), String> {
    updater::open_release_page(&version)
}

pub fn open_sensor_driver_page() -> Result<(), String> {
    crate::shell::open_url("https://pawnio.eu/")
}

/// Opens the same project homepage shown in Settings and the installer.
pub fn open_homepage() -> Result<(), String> {
    crate::shell::open_url(
        goodgood_app::config::manifest()["homepage"]
            .as_str()
            .expect("project homepage"),
    )
}

/// Opens the source repository, where releases and issues are too.
pub fn open_repository() -> Result<(), String> {
    crate::shell::open_url(updater::REPO)
}

/// Opens the GitHub Releases list, where portable copies download installers.
pub fn open_download_page() -> Result<(), String> {
    crate::shell::open_url(&format!("{}/releases", updater::REPO))
}

/// The repository's changelog file for the interface language.
fn changelog_file(locale: goodgood_core::i18n::Locale) -> &'static str {
    use goodgood_core::i18n::Locale;
    match locale {
        Locale::KoKr => "ko-KR.md",
        Locale::EnUs => "en-US.md",
        Locale::EsEs => "es-ES.md",
        Locale::DeDe => "de-DE.md",
        Locale::JaJp => "ja-JP.md",
        Locale::FrFr => "fr-FR.md",
        Locale::RuRu => "ru-RU.md",
    }
}

/// The address of one of the pages the About page's link cards lead to, by
/// the name the interface gives it; `None` for any other name, so the
/// interface can only open these.
fn project_page(locale: goodgood_core::i18n::Locale, page: &str) -> Option<String> {
    let repository = updater::REPO;
    Some(match page {
        "download" => format!("{repository}/releases/latest"),
        "changelog" => format!(
            "{repository}/blob/main/changelog/{}",
            changelog_file(locale)
        ),
        // The guide is written in Korean alone; every language opens it.
        "guide" => format!("{repository}/blob/main/docs/guide/README.md"),
        // The issue forms, with the questions forum and the guide among them.
        "issues" => format!("{repository}/issues/new/choose"),
        "discussions" => format!("{repository}/discussions"),
        _ => return None,
    })
}

/// Opens one of the project's pages named by `project_page`.
pub fn open_project_page(page: String) -> Result<(), String> {
    let url = project_page(goodgood_core::i18n::locale(), &page)
        .ok_or_else(|| format!("unknown project page {page}"))?;
    crate::shell::open_url(&url)
}

/// Opens the newest release on GitHub, with the installer among its files.
pub fn open_latest_release() -> Result<(), String> {
    crate::shell::open_url(&format!("{}/releases/latest", updater::REPO))
}

/// Opens the folder with `goodgood.log`, for attaching to bug reports.
pub fn open_log_dir(app: crate::native_runtime::Host) -> Result<(), String> {
    let dir = app
        .path()
        .app_log_dir()
        .map_err(|e| e.to_string())?
        .join("diagnostics");
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    open_folder(&dir)
}

// ---- Services -----------------------------------------------------------------

pub fn list_services(
    state: State<'_, AppState>,
    drivers: bool,
) -> Result<Vec<ServiceInfo>, ActionError> {
    action_result(
        "list Windows services",
        "local",
        state.services.list_with(drivers),
    )
}

/// Drivers are read-only. Refuse a known driver before asking the privileged
/// service or the SCM; the catalog checks the service type again for requests
/// that arrive before any list.
fn mutable_service_kind(kind: Option<&str>) -> Result<(), ActionError> {
    match kind {
        Some("kernelDriver" | "fileSystemDriver") => Err(ActionError::Refused),
        _ => Ok(()),
    }
}

fn control_service_routed(
    state: &AppState,
    name: &str,
    action: ServiceAction,
) -> Result<(), ActionError> {
    privileged(
        state,
        Operation::ControlService {
            name: name.to_owned(),
            action,
        },
        |reply| {
            done(reply)?;
            state.services.invalidate(name);
            Some(())
        },
        || state.services.control(name, action),
    )
}

pub fn control_service(
    state: State<'_, AppState>,
    name: String,
    action: ServiceAction,
) -> Result<(), ActionError> {
    mutable_service_kind(state.services.known_kind(&name))?;
    let result = control_service_routed(&state, &name, action);
    state.sampler.send(Control::Refresh);
    result
}

/// The service's required and dependent services, read with standard rights.
pub fn service_dependencies(state: State<'_, AppState>, name: String) -> ServiceDependencies {
    state.services.dependencies(&name)
}

/// Stops the services that depend on `name`, deepest first, waiting for each
/// to stop before stopping `name` itself. Any failure leaves later services
/// running and reports the failure.
pub fn stop_service_tree(state: State<'_, AppState>, name: String) -> Result<(), ActionError> {
    mutable_service_kind(state.services.known_kind(&name))?;
    let dependencies = state.services.dependencies(&name);
    if dependencies.dependents_state != "ok" {
        state.sampler.send(Control::Refresh);
        return action_result(
            "stop Windows service with dependents",
            "local",
            Err(ActionError::Os(tr!(
                "core.services.dependenciesUnavailable"
            ))),
        );
    }
    for dependent in &dependencies.dependents {
        if state.services.is_stopped(dependent).unwrap_or(false) {
            continue;
        }
        if let Err(error) = control_service_routed(&state, dependent, ServiceAction::Stop) {
            state.sampler.send(Control::Refresh);
            return Err(error);
        }
        if let Err(error) = state
            .services
            .wait_stopped(dependent, std::time::Duration::from_secs(20))
        {
            state.sampler.send(Control::Refresh);
            return Err(error);
        }
    }
    let result = control_service_routed(&state, &name, ServiceAction::Stop);
    state.sampler.send(Control::Refresh);
    result
}

pub fn set_service_start_type(
    state: State<'_, AppState>,
    name: String,
    start_type: StartType,
) -> Result<(), ActionError> {
    mutable_service_kind(state.services.known_kind(&name))?;
    privileged(
        &state,
        Operation::ServiceStartType {
            name: name.clone(),
            start_type,
        },
        |reply| {
            done(reply)?;
            state.services.invalidate(&name);
            Some(())
        },
        || state.services.set_start_type(&name, start_type),
    )
}

/// Opens the Windows Services console, for what GoodGood does not cover.
pub fn open_services_console() -> Result<(), String> {
    std::process::Command::new("mmc.exe")
        .arg("services.msc")
        .spawn()
        .map(|_| ())
        .map_err(|e| e.to_string())
}

// ---- Startup ------------------------------------------------------------------

pub fn list_startup(state: State<'_, AppState>) -> Vec<StartupItem> {
    startup::list(&state.meta)
}

pub fn set_startup_enabled(id: String, enabled: bool) -> Result<(), ActionError> {
    action_result(
        if enabled {
            "enable startup item"
        } else {
            "disable startup item"
        },
        "local",
        startup::set_enabled(&id, enabled),
    )
}

pub fn delete_startup_item(id: String) -> Result<(), ActionError> {
    action_result("delete startup item", "local", startup::delete(&id))
}

// ---- Connections ----------------------------------------------------------------

pub fn list_connections() -> Vec<Connection> {
    connections::list()
}

// ---- Captured traffic ------------------------------------------------------------

fn traffic_status(
    state: &AppState,
    mut status: goodgood_app::traffic::Status,
) -> goodgood_app::traffic::Status {
    let trust = traffic_ca_trust(state);
    status.ca_trusted = trust.state == goodgood_app::traffic::TrustState::Trusted;
    status.ca_trust = trust.state.key().to_owned();
    status.ca_trust_reason = trust.reason;
    status.ca_fingerprint = trust.fingerprint;
    status.no_proxy = std::env::var("NO_PROXY").unwrap_or_default();
    status
}

/// Resolves the proxy's active or recent client ports to their owning
/// processes using the existing socket table and the latest process sample.
/// No extra sampling is started here.
fn traffic_clients(
    app: &crate::native_runtime::Host,
    state: &AppState,
    status: &goodgood_app::traffic::Status,
) -> Vec<goodgood_app::proxy_app::ClientProcess> {
    if !status.running {
        return Vec::new();
    }
    let ports = state
        .traffic
        .client_ports(std::time::Duration::from_secs(60));
    if ports.is_empty() {
        return Vec::new();
    }
    let Some(latest) = app.try_state::<Latest>() else {
        return Vec::new();
    };
    let snapshot = latest.0.read().unwrap_or_else(|e| e.into_inner()).clone();
    let processes: Vec<(u32, String, String)> = snapshot
        .map(|snapshot| {
            snapshot
                .processes
                .iter()
                .map(|process| {
                    (
                        process.pid,
                        process.name.to_string(),
                        process.description.as_deref().unwrap_or("").to_owned(),
                    )
                })
                .collect()
        })
        .unwrap_or_default();
    let connections = goodgood_core::connections::list();
    goodgood_app::proxy_app::client_processes(&ports, status.port, &connections, &processes)
}

fn traffic_ca_trust(state: &AppState) -> goodgood_app::traffic::CaTrust {
    let der = state.traffic.certificate_der();
    goodgood_app::traffic::ca_trust::classify(der.as_deref(), trusted_root_certificates())
}

fn traffic_now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

fn traffic_options(
    settings: &goodgood_app::settings::Settings,
) -> goodgood_app::traffic::DiagnosisOptions {
    goodgood_app::traffic::DiagnosisOptions {
        known_services: settings.traffic_known_services.clone(),
        rules: settings.traffic_rules.clone(),
        thresholds: goodgood_app::traffic::DiagnosisThresholds::default(),
    }
}

fn traffic_limits(
    settings: &goodgood_app::settings::Settings,
) -> goodgood_app::traffic::CompareLimits {
    goodgood_app::traffic::CompareLimits {
        latency_ms: settings.traffic_baseline_latency_ms,
        latency_percent: settings.traffic_baseline_latency_percent as f64,
        error_rate: settings.traffic_baseline_error_rate_percent as f64 / 100.,
    }
    .sanitized()
}

fn traffic_scope_from_settings(
    settings: &goodgood_app::settings::Settings,
) -> goodgood_app::traffic::CaptureScope {
    goodgood_app::traffic::CaptureScope {
        mode: settings.traffic_scope_mode,
        target_hosts: settings.traffic_target_hosts.clone(),
        bypass_hosts: settings.traffic_bypass_hosts.clone(),
    }
}

/// Applies the saved capture scope to the running or stopped proxy. Scope is
/// read by each new connection and request, so the proxy is not restarted.
fn sync_traffic_scope(state: &AppState, settings: &goodgood_app::settings::Settings) {
    state
        .traffic
        .set_scope(traffic_scope_from_settings(settings));
}

#[cfg(windows)]
fn certificate_store() -> Option<windows::Win32::Security::Cryptography::HCERTSTORE> {
    use windows::Win32::Security::Cryptography::{
        CERT_OPEN_STORE_FLAGS, CERT_QUERY_ENCODING_TYPE, CERT_STORE_OPEN_EXISTING_FLAG,
        CERT_STORE_PROV_SYSTEM_W, CERT_SYSTEM_STORE_CURRENT_USER, CertOpenStore,
        PKCS_7_ASN_ENCODING, X509_ASN_ENCODING,
    };
    let mut name = "Root".encode_utf16().collect::<Vec<_>>();
    name.push(0);
    let encoding = CERT_QUERY_ENCODING_TYPE(X509_ASN_ENCODING.0 | PKCS_7_ASN_ENCODING.0);
    let flags =
        CERT_OPEN_STORE_FLAGS(CERT_STORE_OPEN_EXISTING_FLAG.0 | CERT_SYSTEM_STORE_CURRENT_USER);
    unsafe {
        CertOpenStore(
            CERT_STORE_PROV_SYSTEM_W,
            encoding,
            None,
            flags,
            Some(name.as_ptr().cast()),
        )
        .ok()
    }
}

#[cfg(windows)]
fn trusted_root_certificates() -> Result<Vec<Vec<u8>>, &'static str> {
    use windows::Win32::Security::Cryptography::{
        CERT_CONTEXT, CertCloseStore, CertEnumCertificatesInStore,
    };
    let store = certificate_store().ok_or("storeUnavailable")?;
    let mut certificates = Vec::new();
    let mut current: *mut CERT_CONTEXT = std::ptr::null_mut();
    loop {
        current = unsafe {
            CertEnumCertificatesInStore(store, (!current.is_null()).then_some(current as *const _))
        };
        if current.is_null() {
            break;
        }
        let context = unsafe { &*current };
        let length = context.cbCertEncoded as usize;
        if length > 0 {
            let encoded = unsafe { std::slice::from_raw_parts(context.pbCertEncoded, length) };
            certificates.push(encoded.to_vec());
        }
    }
    let _ = unsafe { CertCloseStore(Some(store), 0) };
    Ok(certificates)
}

#[cfg(not(windows))]
fn trusted_root_certificates() -> Result<Vec<Vec<u8>>, &'static str> {
    Err("unsupported")
}

/// The traffic history as of `revision`: the rows and diagnosis come only when
/// it changed.
pub fn traffic_snapshot(
    app: crate::native_runtime::Host,
    state: State<'_, AppState>,
    settings: State<'_, SettingsStore>,
    revision: u64,
) -> goodgood_app::traffic::Snapshot {
    let saved = settings.get();
    sync_traffic_scope(&state, &saved);
    let options = traffic_options(&saved);
    let mut snapshot = state
        .traffic
        .snapshot_with(revision, &options, traffic_now_ms());
    snapshot.status = traffic_status(&state, snapshot.status);
    snapshot.status.clients = traffic_clients(&app, &state, &snapshot.status);
    snapshot
}

pub fn traffic_detail(
    state: State<'_, AppState>,
    id: u64,
) -> Option<goodgood_app::traffic::Detail> {
    state.traffic.detail(id)
}

pub fn start_traffic(
    state: State<'_, AppState>,
    settings: State<'_, SettingsStore>,
    port: u16,
) -> Result<goodgood_app::traffic::Status, String> {
    let current = settings.get();
    sync_traffic_scope(&state, &current);
    state.traffic.configure_capture(
        current.traffic_capture_limit as usize,
        current.traffic_clear_on_start,
    );
    state
        .traffic
        .configure_breakpoints(&current.traffic_breakpoints);
    state.traffic.configure_rewrites(&current.traffic_rewrites);
    state
        .traffic
        .start(port)
        .map(|status| traffic_status(&state, status))
        .map_err(str::to_owned)
}

/// The editable payload of a flow waiting at a breakpoint.
pub fn traffic_breakpoint_detail(
    state: State<'_, AppState>,
    id: u64,
) -> Option<goodgood_app::traffic::BreakpointDetail> {
    state.traffic.breakpoint_detail(id)
}

/// Resumes or aborts a pending breakpoint with the user's edits.
pub fn resolve_traffic_breakpoint(
    state: State<'_, AppState>,
    id: u64,
    resolve: goodgood_app::traffic::BreakpointResolve,
) -> Result<(), String> {
    state
        .traffic
        .resolve_breakpoint(id, resolve)
        .map_err(str::to_owned)
}

/// Validates and stores breakpoint rules. Invalid rules are reported and the
/// previous rules stay active. Returns the validation errors, empty on save.
pub fn set_traffic_breakpoints(
    state: State<'_, AppState>,
    settings: State<'_, SettingsStore>,
    rules: serde_json::Value,
) -> Result<Vec<goodgood_app::traffic::RuleError>, String> {
    let array = rules.as_array().ok_or("invalidRules")?;
    let (_, errors) = goodgood_app::traffic::parse_breakpoints(array);
    if !errors.is_empty() {
        return Ok(errors);
    }
    let stored: Vec<serde_json::Value> = array
        .iter()
        .take(goodgood_app::traffic::MAX_BREAKPOINT_RULES)
        .cloned()
        .collect();
    state.traffic.configure_breakpoints(&stored);
    settings
        .update(|s| s.traffic_breakpoints = stored)
        .map_err(|e| e.to_string())?;
    Ok(errors)
}

/// Validates and stores rewrite rule groups. Invalid rules are reported and
/// the previous rules stay active. Returns the validation errors, empty on save.
pub fn set_traffic_rewrites(
    state: State<'_, AppState>,
    settings: State<'_, SettingsStore>,
    groups: serde_json::Value,
) -> Result<Vec<goodgood_app::traffic::RewriteError>, String> {
    let array = groups.as_array().ok_or("invalidRules")?;
    let (_, errors) = goodgood_app::traffic::parse_rewrites(array);
    if !errors.is_empty() {
        return Ok(errors);
    }
    let stored: Vec<serde_json::Value> = array
        .iter()
        .take(goodgood_app::traffic::MAX_REWRITE_GROUPS)
        .cloned()
        .collect();
    state.traffic.configure_rewrites(&stored);
    settings
        .update(|s| s.traffic_rewrites = stored)
        .map_err(|e| e.to_string())?;
    Ok(errors)
}

pub fn stop_traffic(state: State<'_, AppState>) -> goodgood_app::traffic::Status {
    let status = state.traffic.stop();
    traffic_status(&state, status)
}

pub fn clear_traffic(state: State<'_, AppState>) -> goodgood_app::traffic::Status {
    let status = state.traffic.clear();
    traffic_status(&state, status)
}

/// Pauses or resumes recording new exchanges; the proxy keeps relaying.
pub fn set_traffic_paused(
    state: State<'_, AppState>,
    paused: bool,
) -> goodgood_app::traffic::Status {
    let status = state.traffic.set_paused(paused);
    traffic_status(&state, status)
}

/// Saves the history limit and clear-on-start option and applies them.
pub fn set_traffic_capture(
    state: State<'_, AppState>,
    settings: State<'_, SettingsStore>,
    limit: u64,
    clear_on_start: bool,
) -> Result<goodgood_app::traffic::Status, String> {
    let low = goodgood_app::traffic::CAPTURE_MIN as u64;
    let high = goodgood_app::traffic::CAPTURE_MAX as u64;
    if !(low..=high).contains(&limit) {
        return Err("invalidCaptureLimit".into());
    }
    settings
        .update(|s| {
            s.traffic_capture_limit = limit;
            s.traffic_clear_on_start = clear_on_start;
        })
        .map_err(|error| error.to_string())?;
    let status = state
        .traffic
        .configure_capture(limit as usize, clear_on_start);
    Ok(traffic_status(&state, status))
}

/// Writes the captured traffic as a HAR 1.2 document chosen with the native
/// save dialog. Returns `Ok(false)` when the dialog was cancelled.
pub fn export_traffic_har(state: State<'_, AppState>) -> Result<bool, String> {
    let har = state.traffic.har();
    let count = har["log"]["entries"].as_array().map_or(0, Vec::len);
    if count == 0 {
        return Err("noTraffic".into());
    }
    let Some(path) = rfd::FileDialog::new()
        .set_title(tr!("host.exportHar"))
        .add_filter(tr!("host.harFilter"), &["har"])
        .set_file_name("goodgood-traffic.har")
        .save_file()
    else {
        return Ok(false);
    };
    let bytes = serde_json::to_vec_pretty(&har).map_err(|_| "harWriteFailed".to_owned())?;
    std::fs::write(&path, bytes).map_err(|_| "harWriteFailed".to_owned())?;
    log::info!("traffic HAR exported; entries={count}");
    Ok(true)
}

/// Writes the captured traffic as a HAR document with authorization, cookie
/// and sensitive query values masked, chosen with the native save dialog.
pub fn export_traffic_har_redacted(state: State<'_, AppState>) -> Result<bool, String> {
    let har = state.traffic.har_with(true);
    let count = har["log"]["entries"].as_array().map_or(0, Vec::len);
    if count == 0 {
        return Err("noTraffic".into());
    }
    let Some(path) = rfd::FileDialog::new()
        .set_title(tr!("host.exportHarRedacted"))
        .add_filter(tr!("host.harFilter"), &["har"])
        .set_file_name("goodgood-traffic-redacted.har")
        .save_file()
    else {
        return Ok(false);
    };
    let bytes = serde_json::to_vec_pretty(&har).map_err(|_| "harWriteFailed".to_owned())?;
    std::fs::write(&path, bytes).map_err(|_| "harWriteFailed".to_owned())?;
    log::info!("traffic redacted HAR exported; entries={count}");
    Ok(true)
}

/// Writes the traffic diagnosis and masked request metadata as JSON chosen
/// with the native save dialog. Returns `Ok(false)` when cancelled.
pub fn export_traffic_diagnosis(
    state: State<'_, AppState>,
    settings: State<'_, SettingsStore>,
) -> Result<bool, String> {
    let document = state
        .traffic
        .diagnosis_document(&traffic_options(&settings.get()), traffic_now_ms());
    let count = document["requests"].as_array().map_or(0, Vec::len);
    if count == 0 {
        return Err("noTraffic".into());
    }
    let Some(path) = rfd::FileDialog::new()
        .set_title(tr!("host.saveTrafficDiagnosis"))
        .add_filter(tr!("host.trafficJsonFilter"), &["json"])
        .set_file_name("goodgood-traffic-diagnosis.json")
        .save_file()
    else {
        return Ok(false);
    };
    let bytes =
        serde_json::to_vec_pretty(&document).map_err(|_| "diagnosisWriteFailed".to_owned())?;
    std::fs::write(&path, bytes).map_err(|_| "diagnosisWriteFailed".to_owned())?;
    log::info!("traffic diagnosis exported; requests={count}");
    Ok(true)
}

/// Saves the current capture's route baseline as JSON without bodies,
/// headers, cookies or query values.
pub fn save_traffic_baseline(state: State<'_, AppState>) -> Result<bool, String> {
    let baseline = state
        .traffic
        .baseline(traffic_now_ms())
        .map_err(str::to_owned)?;
    if baseline.capture.finished == 0 {
        return Err("noTraffic".into());
    }
    let Some(path) = rfd::FileDialog::new()
        .set_title(tr!("host.saveTrafficBaseline"))
        .add_filter(tr!("host.trafficJsonFilter"), &["json"])
        .set_file_name("goodgood-traffic-baseline.json")
        .save_file()
    else {
        return Ok(false);
    };
    let bytes =
        serde_json::to_vec_pretty(&baseline).map_err(|_| "baselineWriteFailed".to_owned())?;
    std::fs::write(&path, bytes).map_err(|_| "baselineWriteFailed".to_owned())?;
    log::info!("traffic baseline saved; routes={}", baseline.routes.len());
    Ok(true)
}

/// Loads a baseline file chosen with the native open dialog and compares it
/// with the current capture. Returns `Ok(None)` when the dialog was cancelled.
pub fn compare_traffic_baseline(
    state: State<'_, AppState>,
    settings: State<'_, SettingsStore>,
) -> Result<Option<goodgood_app::traffic::CompareReport>, String> {
    let Some(path) = rfd::FileDialog::new()
        .set_title(tr!("host.openTrafficBaseline"))
        .add_filter(tr!("host.trafficJsonFilter"), &["json"])
        .pick_file()
    else {
        return Ok(None);
    };
    let metadata = std::fs::metadata(&path).map_err(|_| "baselineReadFailed".to_owned())?;
    if metadata.len() > 8 * 1024 * 1024 {
        return Err("baselineTooLarge".into());
    }
    let text = std::fs::read_to_string(&path).map_err(|_| "baselineReadFailed".to_owned())?;
    let baseline: goodgood_app::traffic::Baseline =
        serde_json::from_str(&text).map_err(|_| "baselineInvalid".to_owned())?;
    let limits = traffic_limits(&settings.get());
    let report = state
        .traffic
        .compare_baseline(&baseline, &limits)
        .map_err(str::to_owned)?;
    log::info!(
        "traffic baseline compared; routes={}; slower={}; errors={}",
        report.routes.len(),
        report.counts.slower,
        report.counts.error_increased
    );
    Ok(Some(report))
}

/// Replaces the hosts whose findings are grouped as known services.
pub fn set_traffic_known_services(
    settings: State<'_, SettingsStore>,
    hosts: Vec<String>,
) -> Result<Vec<String>, String> {
    let mut seen = std::collections::BTreeSet::new();
    let hosts: Vec<String> = hosts
        .into_iter()
        .filter_map(|host| {
            let host = host.trim().to_ascii_lowercase();
            (!host.is_empty() && host.len() <= 253 && seen.insert(host.clone())).then_some(host)
        })
        .take(200)
        .collect();
    let saved = hosts.clone();
    settings
        .update(|s| s.traffic_known_services = hosts)
        .map_err(|e| e.to_string())?;
    Ok(saved)
}

/// Replaces the capture scope and TLS bypass hosts. The running proxy keeps
/// listening; new connections and requests use the updated lists at once.
/// Connections already tunneled keep their current handling.
pub fn set_traffic_capture_scope(
    state: State<'_, AppState>,
    settings: State<'_, SettingsStore>,
    mode: String,
    target_hosts: Vec<String>,
    bypass_hosts: Vec<String>,
) -> Result<goodgood_app::traffic::CaptureScope, String> {
    let scope = goodgood_app::traffic::CaptureScope {
        mode: goodgood_app::traffic::ScopeMode::from(mode),
        target_hosts: goodgood_app::traffic::scope::normalize_hosts(target_hosts),
        bypass_hosts: goodgood_app::traffic::scope::normalize_hosts(bypass_hosts),
    };
    let saved = scope.clone();
    settings
        .update(|s| {
            s.traffic_scope_mode = scope.mode;
            s.traffic_target_hosts = scope.target_hosts;
            s.traffic_bypass_hosts = scope.bypass_hosts;
        })
        .map_err(|e| e.to_string())?;
    state.traffic.set_scope(saved.clone());
    Ok(saved)
}

/// Stores raw user diagnosis rules after basic shape checks. Returns the
/// errors for rules that will be skipped when diagnosing.
pub fn set_traffic_rules(
    settings: State<'_, SettingsStore>,
    rules: serde_json::Value,
) -> Result<Vec<goodgood_app::traffic::RuleError>, String> {
    let array = rules.as_array().ok_or("invalidRules")?;
    let (_, errors) = goodgood_app::traffic::parse_rules(array);
    let stored: Vec<serde_json::Value> = array
        .iter()
        .filter(|value| value.is_object())
        .take(goodgood_app::traffic::MAX_RULES)
        .cloned()
        .collect();
    settings
        .update(|s| s.traffic_rules = stored)
        .map_err(|e| e.to_string())?;
    Ok(errors)
}

/// Stores the tolerances used when comparing against a baseline.
pub fn set_traffic_baseline_limits(
    settings: State<'_, SettingsStore>,
    latency_ms: u64,
    latency_percent: u64,
    error_rate_percent: u64,
) -> Result<goodgood_app::traffic::CompareLimits, String> {
    let latency_ms = latency_ms.min(600_000);
    let latency_percent = latency_percent.min(10_000);
    let error_rate_percent = error_rate_percent.min(100);
    settings
        .update(|s| {
            s.traffic_baseline_latency_ms = latency_ms;
            s.traffic_baseline_latency_percent = latency_percent;
            s.traffic_baseline_error_rate_percent = error_rate_percent;
        })
        .map_err(|e| e.to_string())?;
    Ok(goodgood_app::traffic::CompareLimits {
        latency_ms,
        latency_percent: latency_percent as f64,
        error_rate: error_rate_percent as f64 / 100.,
    })
}

/// Reads a HAR 1.2 document chosen with the native open dialog into the
/// history for offline inspection. Returns the imported entry count, or
/// `Ok(None)` when the dialog was cancelled.
pub fn import_traffic_har(state: State<'_, AppState>) -> Result<Option<usize>, String> {
    let Some(path) = rfd::FileDialog::new()
        .set_title(tr!("host.importHar"))
        .add_filter(tr!("host.harFilter"), &["har"])
        .pick_file()
    else {
        return Ok(None);
    };
    let metadata = std::fs::metadata(&path).map_err(|_| "harReadFailed".to_owned())?;
    if metadata.len() > goodgood_app::traffic::HAR_FILE_LIMIT as u64 {
        return Err("harTooLarge".into());
    }
    let text = std::fs::read_to_string(&path).map_err(|_| "harReadFailed".to_owned())?;
    let count = state.traffic.import_har(&text).map_err(str::to_owned)?;
    log::info!("traffic HAR imported; entries={count}");
    Ok(Some(count))
}

/// Sends the selected captured request again and returns the new row's id.
pub fn replay_traffic(state: State<'_, AppState>, id: u64) -> Result<u64, String> {
    state.traffic.replay(id).map_err(str::to_owned)
}

/// Sends an edited captured request or a newly composed request and returns
/// the new row's id.
pub fn send_traffic_request(
    state: State<'_, AppState>,
    request: goodgood_app::traffic::ReplayRequest,
) -> Result<u64, String> {
    state.traffic.send_request(request).map_err(str::to_owned)
}

/// The captured request as a draft for the edit-and-replay screen.
pub fn traffic_replay_draft(
    state: State<'_, AppState>,
    id: u64,
) -> Option<goodgood_app::traffic::ReplayRequest> {
    state.traffic.replay_request(id)
}

/// Compares two captured exchanges side by side.
pub fn diff_traffic(
    state: State<'_, AppState>,
    settings: State<'_, SettingsStore>,
    a: u64,
    b: u64,
) -> Result<goodgood_app::traffic::RequestDiff, String> {
    state
        .traffic
        .diff_with(a, b, &traffic_limits(&settings.get()))
        .map_err(str::to_owned)
}

/// Writes a captured request or response body, decoded from its content
/// encoding, to a file chosen with the native save dialog. Returns `Ok(false)`
/// when the dialog was cancelled.
pub fn save_traffic_body(
    state: State<'_, AppState>,
    id: u64,
    side: String,
) -> Result<bool, String> {
    let file = state.traffic.body_file(id, &side).map_err(str::to_owned)?;
    let Some(path) = rfd::FileDialog::new()
        .set_title(tr!("host.saveTrafficBody"))
        .set_file_name(&file.filename)
        .save_file()
    else {
        return Ok(false);
    };
    let bytes = file.bytes.len();
    std::fs::write(&path, file.bytes).map_err(|_| "bodyWriteFailed".to_owned())?;
    log::info!("traffic body saved; side={side}; bytes={bytes}");
    Ok(true)
}

/// Writes one captured WebSocket frame to a file chosen with the native save
/// dialog. Returns `Ok(false)` when the dialog was cancelled.
pub fn save_traffic_frame(
    state: State<'_, AppState>,
    id: u64,
    index: usize,
) -> Result<bool, String> {
    let file = state.traffic.frame_file(id, index).map_err(str::to_owned)?;
    let Some(path) = rfd::FileDialog::new()
        .set_title(tr!("host.saveTrafficFrame"))
        .set_file_name(&file.filename)
        .save_file()
    else {
        return Ok(false);
    };
    let bytes = file.bytes.len();
    std::fs::write(&path, file.bytes).map_err(|_| "bodyWriteFailed".to_owned())?;
    log::info!("traffic frame saved; index={index}; bytes={bytes}");
    Ok(true)
}

/// Opens a separate Chrome window whose HTTP and HTTPS proxy is the running
/// capture proxy. It uses a profile of its own so the user's browser settings
/// and proxy are untouched.
pub fn open_traffic_browser(state: State<'_, AppState>) -> Result<(), String> {
    let status = state.traffic.status();
    if !status.running {
        return Err("proxyStopped".into());
    }
    launch_proxy_browser(&status.address, &state.traffic_profile)
}

fn launch_proxy_browser(address: &str, profile: &std::path::Path) -> Result<(), String> {
    let browser = chrome_path().ok_or("browserUnavailable")?;
    std::fs::create_dir_all(profile).map_err(|_| "browserUnavailable".to_owned())?;
    std::process::Command::new(browser)
        .arg(format!("--proxy-server=http://{address}"))
        .arg(format!("--user-data-dir={}", profile.display()))
        .arg("--no-first-run")
        .arg("--no-default-browser-check")
        .arg("--new-window")
        .arg("about:blank")
        .spawn()
        .map(|_| ())
        .map_err(|_| "browserUnavailable".to_owned())
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ProxyAppPlan {
    program: std::path::PathBuf,
    args: Vec<String>,
    env: Vec<(String, String)>,
    chromium: bool,
}

/// Environment and arguments for one chosen application only. No system
/// proxy, WinHTTP or registry setting is read or changed here.
fn proxy_app_plan(
    program: &std::path::Path,
    address: &str,
    ca_path: &str,
    existing_no_proxy: Option<&str>,
) -> Result<ProxyAppPlan, &'static str> {
    if !program.is_file()
        || !program
            .extension()
            .is_some_and(|extension| extension.eq_ignore_ascii_case("exe"))
    {
        return Err("notProgram");
    }
    let parent = program.parent().ok_or("notProgram")?;
    let chromium = goodgood_app::proxy_app::is_chromium_layout(parent);
    let env = goodgood_app::proxy_app::proxy_environment(address, ca_path, existing_no_proxy);
    let args = if chromium {
        goodgood_app::proxy_app::chromium_args(address)
    } else {
        Vec::new()
    };
    Ok(ProxyAppPlan {
        program: program.to_path_buf(),
        args,
        env,
        chromium,
    })
}

/// Picks one executable and starts only that process with the capture proxy
/// in its environment (and `--proxy-server` for Chromium/Electron layouts).
/// System proxy and WinHTTP settings are untouched.
pub fn open_traffic_app(state: State<'_, AppState>) -> Result<bool, String> {
    let status = state.traffic.status();
    if !status.running {
        return Err("proxyStopped".into());
    }
    let Some(program) = rfd::FileDialog::new()
        .set_title(tr!("host.pickProgram"))
        .add_filter(tr!("host.programFilter"), &["exe"])
        .pick_file()
    else {
        return Ok(false);
    };
    let plan = proxy_app_plan(
        &program,
        &status.address,
        &status.ca_path,
        std::env::var("NO_PROXY").ok().as_deref(),
    )
    .map_err(str::to_owned)?;
    let mut command = std::process::Command::new(&plan.program);
    command.args(&plan.args);
    for (key, value) in &plan.env {
        command.env(key, value);
    }
    if let Some(parent) = plan.program.parent() {
        command.current_dir(parent);
    }
    command.spawn().map_err(|_| "launchFailed".to_owned())?;
    log::info!("traffic app launched; chromium={}", plan.chromium);
    Ok(true)
}

fn chrome_path() -> Option<std::path::PathBuf> {
    let mut roots = Vec::new();
    for key in ["ProgramFiles", "ProgramFiles(x86)", "LOCALAPPDATA"] {
        if let Some(value) = std::env::var_os(key) {
            roots.push(std::path::PathBuf::from(value));
        }
    }
    for root in roots {
        let path = root
            .join("Google")
            .join("Chrome")
            .join("Application")
            .join("chrome.exe");
        if path.is_file() {
            return Some(path);
        }
    }
    chrome_from_app_paths()
}

fn chrome_from_app_paths() -> Option<std::path::PathBuf> {
    use windows::Win32::System::Registry::{
        HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ, RegGetValueW,
    };
    const KEY: windows::core::PCWSTR =
        windows::core::w!(r"SOFTWARE\Microsoft\Windows\CurrentVersion\App Paths\chrome.exe");
    for root in [HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE] {
        let mut buffer = [0u16; 1024];
        let mut size = size_of_val(&buffer) as u32;
        let read = unsafe {
            RegGetValueW(
                root,
                KEY,
                None,
                RRF_RT_REG_SZ,
                None,
                Some(buffer.as_mut_ptr().cast()),
                Some(&mut size),
            )
        };
        if read.is_err() {
            continue;
        }
        let text = String::from_utf16_lossy(
            &buffer[..(size as usize / 2).saturating_sub(1).min(buffer.len())],
        );
        let path = std::path::PathBuf::from(text);
        if path.is_file() {
            return Some(path);
        }
    }
    None
}

/// Adds the local CA to the current user's trusted root store. The user asks
/// for this from the connections page; no store is changed automatically.
pub fn install_traffic_ca(
    state: State<'_, AppState>,
) -> Result<goodgood_app::traffic::Status, String> {
    let der = state
        .traffic
        .certificate_der()
        .ok_or_else(|| "caUnavailable".to_owned())?;
    install_certificate(&der)?;
    let status = state.traffic.status();
    Ok(traffic_status(&state, status))
}

/// Re-reads the current user's trusted root store and returns the current CA
/// trust state. No store is changed.
pub fn check_traffic_ca(state: State<'_, AppState>) -> goodgood_app::traffic::Status {
    let status = state.traffic.status();
    traffic_status(&state, status)
}

/// Saves only the public CA certificate to a file chosen with the native save
/// dialog. Returns `Ok(false)` when the dialog was cancelled.
pub fn export_traffic_ca(state: State<'_, AppState>) -> Result<bool, String> {
    let pem = state
        .traffic
        .certificate_pem()
        .ok_or_else(|| "caUnavailable".to_owned())?;
    let Some(path) = rfd::FileDialog::new()
        .set_title(tr!("host.exportCa"))
        .add_filter(tr!("host.caFilter"), &["crt", "pem", "cer"])
        .set_file_name("goodgood-ca.crt")
        .save_file()
    else {
        return Ok(false);
    };
    std::fs::write(&path, pem.as_bytes()).map_err(|_| "exportFailed".to_owned())?;
    log::info!("traffic CA exported; bytes={}", pem.len());
    Ok(true)
}

/// Reveals the public CA certificate in Explorer; the CA private key is not
/// opened or shown.
pub fn open_traffic_ca_folder(state: State<'_, AppState>) -> Result<(), String> {
    let status = state.traffic.status();
    if status.ca_path.is_empty() || !std::path::Path::new(&status.ca_path).is_file() {
        return Err("caUnavailable".into());
    }
    reveal_in_explorer(status.ca_path).map_err(|_| "folderFailed".to_owned())
}

#[cfg(windows)]
fn install_certificate(der: &[u8]) -> Result<(), String> {
    use windows::Win32::Security::Cryptography::{
        CERT_QUERY_ENCODING_TYPE, CERT_STORE_ADD_REPLACE_EXISTING,
        CertAddEncodedCertificateToStore, CertCloseStore, PKCS_7_ASN_ENCODING, X509_ASN_ENCODING,
    };
    let store = certificate_store().ok_or_else(|| "storeUnavailable".to_owned())?;
    let encoding = CERT_QUERY_ENCODING_TYPE(X509_ASN_ENCODING.0 | PKCS_7_ASN_ENCODING.0);
    let result = unsafe {
        CertAddEncodedCertificateToStore(
            Some(store),
            encoding,
            der,
            CERT_STORE_ADD_REPLACE_EXISTING,
            None,
        )
    };
    let _ = unsafe { CertCloseStore(Some(store), 0) };
    result.map_err(|_| "installFailed".to_owned())
}

#[cfg(not(windows))]
fn install_certificate(_: &[u8]) -> Result<(), String> {
    Err("installFailed".into())
}

pub fn close_connection(
    state: State<'_, AppState>,
    local_address: String,
    local_port: u16,
    remote_address: String,
    remote_port: u16,
) -> Result<(), ActionError> {
    privileged(
        &state,
        Operation::CloseConnection {
            local_address: local_address.clone(),
            local_port,
            remote_address: remote_address.clone(),
            remote_port,
        },
        done,
        || connections::close_tcp(&local_address, local_port, &remote_address, remote_port),
    )
}

/// One IPv4 TCP connection to close. The UI sends only established IPv4 TCP
/// connections; the host validates them again.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CloseTarget {
    pub local_address: String,
    pub local_port: u16,
    pub remote_address: String,
    pub remote_port: u16,
}

/// What a group or bulk close came to. Each connection is attempted on its
/// own: one failure does not stop the rest.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CloseReport {
    pub attempted: usize,
    pub closed: usize,
    pub failed: usize,
}

/// Closes several IPv4 TCP connections, each through the same privileged
/// route as a single close. Only connection counts are logged, never
/// endpoints.
pub fn close_connections(
    state: State<'_, AppState>,
    targets: Vec<CloseTarget>,
) -> Result<CloseReport, ActionError> {
    let mut attempted = 0;
    let mut closed = 0;
    let mut failed = 0;
    for target in targets.into_iter().take(500) {
        attempted += 1;
        if target.local_address.parse::<std::net::Ipv4Addr>().is_err()
            || target.remote_address.parse::<std::net::Ipv4Addr>().is_err()
        {
            failed += 1;
            continue;
        }
        let local_address = target.local_address.clone();
        let remote_address = target.remote_address.clone();
        let result = privileged(
            &state,
            Operation::CloseConnection {
                local_address: local_address.clone(),
                local_port: target.local_port,
                remote_address: remote_address.clone(),
                remote_port: target.remote_port,
            },
            done,
            || {
                connections::close_tcp(
                    &local_address,
                    target.local_port,
                    &remote_address,
                    target.remote_port,
                )
            },
        );
        match result {
            Ok(()) => closed += 1,
            Err(_) => failed += 1,
        }
    }
    log::info!("connections closed; attempted={attempted}; closed={closed}; failed={failed}");
    Ok(CloseReport {
        attempted,
        closed,
        failed,
    })
}

// ---- File locks -----------------------------------------------------------------

pub fn find_lockers(paths: Vec<String>) -> Result<LockReport, ActionError> {
    let base = filelock::find_lockers(&paths);
    action_result(
        "find file locks",
        "Restart Manager and handle scan",
        LockReport::combine(base, goodgood_service::find_handle_lockers(paths)),
    )
}

/// Native file or folder picker.
pub fn pick_path(
    _app: crate::native_runtime::Host,
    folder: bool,
    task: Option<bool>,
) -> Option<String> {
    let dialog = rfd::FileDialog::new().set_title(if folder {
        tr!("host.pickFolder")
    } else if task.unwrap_or(false) {
        tr!("host.pickTask")
    } else {
        tr!("host.pickFile")
    });
    let picked = if folder {
        dialog.pick_folder()
    } else {
        dialog.pick_file()
    };
    picked.map(|p| p.to_string_lossy().into_owned())
}

// ---- Programs for rules -----------------------------------------------------------

/// The installed programs a rule can name (`installed_apps`). Reads the
/// registry, shortcuts and install folders: not for the interface thread.
pub fn list_installed_apps() -> InstalledApps {
    installed_apps::list_installed()
}

/// What a browse button of the rule box found.
#[derive(Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum ProgramPick {
    /// A program file, or a shortcut to one, and its file name.
    File { exe: String },
    /// A file that is not a program (a shortcut to a document, say).
    NotProgram,
    /// The programs inside a folder.
    Folder(FolderApps),
}

/// A file or folder picker for the rule box. None when it is cancelled. Only
/// the file name or the programs found leave this function: the chosen path
/// is neither kept nor logged.
pub fn browse_program(_app: crate::native_runtime::Host, folder: bool) -> Option<ProgramPick> {
    if folder {
        let picked = rfd::FileDialog::new()
            .set_title(tr!("host.pickProgramFolder"))
            .pick_folder()?;
        return Some(ProgramPick::Folder(installed_apps::list_in_folder(&picked)));
    }
    let picked = rfd::FileDialog::new()
        .set_title(tr!("host.pickProgram"))
        .add_filter(tr!("host.programFilter"), &["exe", "lnk"])
        .pick_file()?;
    Some(match installed_apps::executable_of_file(&picked) {
        Some(exe) => ProgramPick::File { exe },
        None => ProgramPick::NotProgram,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saved_evidence_files_are_quoted_as_one_task_argument() {
        let command = evidence_file_command(std::path::Path::new(r"C:\Reports\a b\report.html"));
        assert_eq!(command, r#""C:\Reports\a b\report.html""#);
    }

    fn denied() -> Result<(), ActionError> {
        Err(ActionError::AccessDenied)
    }

    #[test]
    fn a_denial_while_the_service_is_outdated_asks_for_its_update() {
        for reason in [OutdatedReason::Protocol, OutdatedReason::ClientImage] {
            assert!(matches!(
                settle(Routed::Outdated(reason), done, denied),
                Err(ActionError::ServiceOutdated)
            ));
            // Other failures and success are what they are.
            assert!(matches!(
                settle(Routed::Outdated(reason), done, || Err(
                    ActionError::NotFound
                )),
                Err(ActionError::NotFound)
            ));
            assert!(matches!(
                settle(Routed::Outdated(reason), done, || Ok(())),
                Ok(())
            ));
            assert_ne!(
                route_source(&Routed::Outdated(reason)),
                "privileged service"
            );
        }
        assert_ne!(
            route_source(&Routed::Outdated(OutdatedReason::Protocol)),
            route_source(&Routed::Outdated(OutdatedReason::ClientImage))
        );
        assert_eq!(
            route_source(&Routed::Outdated(OutdatedReason::Protocol)),
            "local fallback (incompatible protocol)"
        );
        assert_eq!(
            route_source(&Routed::Outdated(OutdatedReason::ClientImage)),
            "local fallback (client image mismatch)"
        );
    }

    #[test]
    fn other_denials_stay_plain() {
        // Without a service, updating one would not help.
        assert!(matches!(
            settle(Routed::Absent, done, denied),
            Err(ActionError::AccessDenied)
        ));
        // The service itself was denied (a protected process, say).
        let replied = Routed::Replied(Box::new(Reply::Error(ActionError::AccessDenied)));
        assert!(matches!(
            settle(replied, done, || unreachable!("acted locally")),
            Err(ActionError::AccessDenied)
        ));
    }

    #[test]
    fn drivers_are_refused_before_privileged_service_control() {
        for driver in ["kernelDriver", "fileSystemDriver"] {
            assert!(matches!(
                mutable_service_kind(Some(driver)),
                Err(ActionError::Refused)
            ));
        }
        assert!(mutable_service_kind(Some("service")).is_ok());
        assert!(mutable_service_kind(None).is_ok());
    }

    #[test]
    fn advanced_startup_commands_refuse_toggling_and_deleting() {
        assert!(matches!(
            set_startup_enabled("hklmWinlogon|Shell".into(), false),
            Err(ActionError::Refused)
        ));
        assert!(matches!(
            set_startup_enabled("hkcuRunOnce|Updater".into(), true),
            Err(ActionError::Refused)
        ));
        assert!(matches!(
            delete_startup_item("ifeoDebugger|taskmgr.exe".into()),
            Err(ActionError::Refused)
        ));
        assert!(matches!(
            delete_startup_item("bootExecute|BootExecute".into()),
            Err(ActionError::Refused)
        ));
    }

    #[test]
    fn the_link_cards_open_only_their_own_pages() {
        use goodgood_core::i18n::Locale;
        let page = |locale, name| project_page(locale, name);
        let repository = updater::REPO;
        let expected = format!("{repository}/blob/main/changelog/en-US.md");
        assert_eq!(
            page(Locale::EnUs, "changelog").as_deref(),
            Some(expected.as_str())
        );
        // Every interface language has its own translated changelog file.
        let changelogs = Locale::ALL
            .iter()
            .map(|locale| page(*locale, "changelog").expect("changelog"))
            .collect::<std::collections::HashSet<_>>();
        assert_eq!(changelogs.len(), Locale::ALL.len());
        assert_eq!(
            page(Locale::KoKr, "download").as_deref(),
            Some(format!("{repository}/releases/latest").as_str())
        );
        // The guide has one language: every interface opens the same page.
        assert_eq!(page(Locale::JaJp, "guide"), page(Locale::KoKr, "guide"));
        assert_eq!(
            page(Locale::KoKr, "guide").as_deref(),
            Some(format!("{repository}/blob/main/docs/guide/README.md").as_str())
        );
        for name in ["issues", "discussions"] {
            let address = page(Locale::DeDe, name).expect("repository page");
            assert!(address.starts_with(&format!("{repository}/")), "{address}");
        }
        // Nothing else, so a request cannot name an address of its own.
        assert_eq!(page(Locale::KoKr, "https://example.com"), None);
        assert_eq!(page(Locale::KoKr, ""), None);
    }

    #[test]
    fn applying_a_settings_import_uses_the_previewed_content_after_the_file_changes() {
        let directory = std::env::temp_dir().join(format!(
            "goodgood-import-stage-{}-{}",
            std::process::id(),
            goodgood_app::settings::transfer::now_unix_secs()
        ));
        std::fs::create_dir_all(&directory).unwrap();
        let path = directory.join("settings.json");
        let write = |theme: &str| {
            let file = format!(
                r#"{{"format":"goodgood-settings","formatVersion":1,"settings":{{"theme":"{theme}"}},"preferences":{{}}}}"#
            );
            std::fs::write(&path, file).unwrap();
        };
        write("dark");
        let mut slot = None;
        let previewed = stage_import(&mut slot, &path).unwrap();
        assert_eq!(previewed.settings.theme, crate::settings::Theme::Dark);

        // The file changes while the confirmation box is open: the content
        // read and validated by the preview is what gets applied.
        write("light");
        let staged = take_pending_import(&mut slot).unwrap();
        let plan = goodgood_app::settings::transfer::plan(
            &staged,
            &goodgood_app::settings::Settings::default(),
            &goodgood_app::preferences::Preferences::new(),
        );
        assert_eq!(plan.settings.theme, crate::settings::Theme::Dark);
        assert!(take_pending_import(&mut slot).is_none());

        // Choosing another file replaces the pending one; cancelling or
        // failing the picker leaves nothing pending.
        stage_import(&mut slot, &path).unwrap();
        write("light");
        stage_import(&mut slot, &path).unwrap();
        assert_eq!(
            take_pending_import(&mut slot).unwrap().settings.theme,
            crate::settings::Theme::Light
        );
        stage_import(&mut slot, &path).unwrap();
        let bad = directory.join("bad.json");
        std::fs::write(&bad, b"{not json").unwrap();
        assert!(stage_import(&mut slot, &bad).is_err());
        assert!(take_pending_import(&mut slot).is_none());
        std::fs::remove_dir_all(directory).unwrap();
    }
}

#[cfg(test)]
mod guard_tests {
    use super::*;
    use goodgood_core::hardware::disk_details::guard::MARKER_FILE;
    use std::cell::Cell;
    use std::path::PathBuf;

    struct Scratch(PathBuf);
    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn scratch(label: &str) -> Scratch {
        let root = std::env::temp_dir().join(format!(
            "goodgood-guard-{label}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&root).unwrap();
        Scratch(root)
    }

    fn details(service: Option<DiskQueryState>) -> DiskDetails {
        let queries: Vec<_> = service
            .into_iter()
            .map(|state| serde_json::json!({ "query": "service", "state": state }))
            .collect();
        serde_json::from_value(serde_json::json!({
            "index": 0,
            "queriedAt": 0,
            "volumes": [],
            "viaService": false,
            "queries": queries,
        }))
        .unwrap()
    }

    fn code(error: &serde_json::Value) -> &str {
        error["code"].as_str().unwrap()
    }

    #[test]
    fn an_automatic_read_with_a_marker_is_paused_without_querying() {
        let dir = scratch("paused");
        let marker = dir.0.join(MARKER_FILE);
        std::fs::write(&marker, b"x").unwrap();
        let guard = Guard::new(marker);
        let called = Cell::new(false);
        let result = guarded(&guard, 0, false, |_| {
            called.set(true);
            details(None)
        });
        assert_eq!(code(&result.unwrap_err()), "readPaused");
        assert!(!called.get());
    }

    #[test]
    fn a_manual_read_with_a_marker_proceeds() {
        let dir = scratch("manual");
        let marker = dir.0.join(MARKER_FILE);
        std::fs::write(&marker, b"x").unwrap();
        let guard = Guard::new(marker.clone());
        let called = Cell::new(false);
        let result = guarded(&guard, 0, true, |_| {
            called.set(true);
            details(Some(DiskQueryState::Unavailable))
        });
        assert!(result.is_ok());
        assert!(called.get());
        assert!(marker.exists());
    }

    #[test]
    fn an_automatic_read_without_a_marker_writes_it_before_querying() {
        let dir = scratch("normal");
        let marker = dir.0.join(MARKER_FILE);
        let guard = Guard::new(marker.clone());
        let seen = Cell::new(false);
        let result = guarded(&guard, 3, false, |index| {
            seen.set(marker.exists());
            assert_eq!(index, 3);
            details(None)
        });
        assert!(result.is_ok());
        assert!(seen.get(), "marker must exist while the read runs");
    }

    #[test]
    fn an_unwritable_marker_blocks_automatic_and_manual_reads() {
        let dir = scratch("unwritable");
        // A regular file as the parent directory makes the marker unwritable.
        let blocker = dir.0.join("file");
        std::fs::write(&blocker, b"x").unwrap();
        let guard = Guard::new(blocker.join(MARKER_FILE));
        for manual in [false, true] {
            let called = Cell::new(false);
            let result = guarded(&guard, 0, manual, |_| {
                called.set(true);
                details(None)
            });
            assert_eq!(code(&result.unwrap_err()), "guardUnwritable");
            assert!(!called.get());
        }
    }

    #[test]
    fn an_indefinite_result_keeps_the_marker() {
        let dir = scratch("indefinite");
        let marker = dir.0.join(MARKER_FILE);
        let guard = Guard::new(marker.clone());
        let result = guarded(&guard, 0, false, |_| {
            details(Some(DiskQueryState::Unavailable))
        });
        assert!(result.is_ok());
        assert!(marker.exists());
        assert!(!definitive(&details(Some(DiskQueryState::Unavailable))));
        assert!(definitive(&details(Some(
            DiskQueryState::ServiceUnavailable
        ))));
        assert!(definitive(&details(None)));
    }

    #[test]
    fn a_panicking_read_keeps_the_marker() {
        let dir = scratch("panic");
        let marker = dir.0.join(MARKER_FILE);
        let guard = Guard::new(marker.clone());
        let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _ = guarded(&guard, 0, false, |_| panic!("read crashed"));
        }));
        assert!(outcome.is_err());
        assert!(marker.exists());
    }
}

#[cfg(test)]
mod dump_tests {
    use super::DumpCancel;
    use std::sync::Arc;
    use std::sync::atomic::Ordering;
    use std::thread;
    use std::time::{Duration, Instant};

    #[test]
    fn a_cancel_before_the_dump_worker_starts_is_kept() {
        let control = DumpCancel::default();
        let started = control.begin();
        // The interface presses cancel before the worker has read the flag.
        control.cancel();
        // The worker takes the same flag without clearing it.
        let worker = control.flag();
        assert!(Arc::ptr_eq(&started, &worker));
        assert!(worker.load(Ordering::Acquire));
    }

    #[test]
    fn a_new_dump_does_not_inherit_the_previous_cancel() {
        let control = DumpCancel::default();
        let first = control.begin();
        control.cancel();
        assert!(first.load(Ordering::Acquire));
        let second = control.begin();
        assert!(!Arc::ptr_eq(&first, &second));
        assert!(!second.load(Ordering::Acquire));
    }

    #[test]
    fn shutdown_cancels_a_running_dump_and_waits_for_it() {
        let control = Arc::new(DumpCancel::default());
        let flag = control.begin();
        let seen = flag.clone();
        let worker = control.clone();
        let handle = thread::spawn(move || {
            while !seen.load(Ordering::Acquire) {
                thread::sleep(Duration::from_millis(5));
            }
            thread::sleep(Duration::from_millis(20));
            worker.finish();
        });
        let started = Instant::now();
        control.shutdown(Duration::from_secs(2));
        let elapsed = started.elapsed();
        handle.join().unwrap();
        assert!(flag.load(Ordering::Acquire));
        assert!(elapsed < Duration::from_secs(1), "{elapsed:?}");
    }

    #[test]
    fn shutdown_waits_no_longer_than_its_timeout() {
        let control = DumpCancel::default();
        control.begin();
        let started = Instant::now();
        control.shutdown(Duration::from_millis(50));
        assert!(started.elapsed() < Duration::from_secs(1));
        // The next exit path does not wait again.
        let started = Instant::now();
        control.shutdown(Duration::from_secs(5));
        assert!(started.elapsed() < Duration::from_secs(1));
    }
}

#[cfg(test)]
mod folder_usage_tests {
    use super::FolderUsage;
    use super::proxy_app_plan;
    use std::fs;
    use std::sync::atomic::{AtomicBool, Ordering};

    #[test]
    fn a_scan_token_controls_cancel_finish_and_close() {
        let dir = std::env::temp_dir().join(format!(
            "goodgood-folder-usage-command-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("alpha")).unwrap();
        fs::write(dir.join("alpha").join("one.bin"), [1u8; 12]).unwrap();
        let tree = goodgood_core::disk_usage::scan_root(
            &dir,
            "root",
            &AtomicBool::new(false),
            &mut |_| {},
        )
        .unwrap();

        let usage = FolderUsage::default();
        let cancel = usage.begin(7);
        assert!(!cancel.load(Ordering::Acquire));
        usage.cancel(7);
        assert!(cancel.load(Ordering::Acquire));
        assert_eq!(usage.children(7, 0).unwrap_err(), "scanNotReady");
        // A scan superseded before it finishes does not replace the newer one.
        let newer = usage.begin(9);
        assert!(!usage.finish(7, Some(tree)));
        assert!(!newer.load(Ordering::Acquire));
        assert_eq!(usage.children(7, 0).unwrap_err(), "staleScan");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_finished_tree_serves_children_until_closed() {
        let dir = std::env::temp_dir().join(format!(
            "goodgood-folder-usage-listing-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("alpha")).unwrap();
        fs::write(dir.join("alpha").join("one.bin"), [1u8; 12]).unwrap();
        fs::write(dir.join("empty.txt"), []).unwrap();
        let tree = goodgood_core::disk_usage::scan_root(
            &dir,
            "root",
            &AtomicBool::new(false),
            &mut |_| {},
        )
        .unwrap();

        let usage = FolderUsage::default();
        let _ = usage.begin(3);
        assert!(usage.finish(3, Some(tree)));
        let root = usage.children(3, 0).unwrap();
        assert_eq!(root.dirs[0].name, "alpha");
        assert_eq!(root.dirs[0].size, 12);
        assert_eq!(root.files[0].name, "empty.txt");
        assert_eq!(root.files[0].size, 0);
        usage.close(3);
        assert_eq!(usage.children(3, 0).unwrap_err(), "staleScan");
        let _ = fs::remove_dir_all(&dir);
    }
    #[test]
    fn proxy_app_plan_applies_only_to_the_chosen_application() {
        let dir = std::env::temp_dir().join(format!(
            "goodgood-proxy-app-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let app = dir.join("tool.exe");
        std::fs::write(&app, b"").unwrap();
        let ca = dir.join("ca.crt");
        std::fs::write(&ca, b"").unwrap();
        let plain = proxy_app_plan(
            &app,
            "127.0.0.1:4663",
            ca.to_str().unwrap(),
            Some("corp.local"),
        )
        .unwrap();
        assert!(!plain.chromium);
        assert!(plain.args.is_empty());
        assert!(
            plain
                .env
                .contains(&("HTTP_PROXY".to_owned(), "http://127.0.0.1:4663".to_owned()))
        );
        assert!(
            plain
                .env
                .contains(&("HTTPS_PROXY".to_owned(), "http://127.0.0.1:4663".to_owned()))
        );
        assert!(plain.env.contains(&(
            "NO_PROXY".to_owned(),
            "corp.local,localhost,127.0.0.1,::1".to_owned()
        )));
        assert!(plain.env.contains(&(
            "SSL_CERT_FILE".to_owned(),
            ca.to_string_lossy().into_owned()
        )));
        assert!(plain.env.contains(&(
            "NODE_EXTRA_CA_CERTS".to_owned(),
            ca.to_string_lossy().into_owned()
        )));
        std::fs::write(dir.join("icudtl.dat"), b"").unwrap();
        let chromium = proxy_app_plan(&app, "127.0.0.1:4663", "", None).unwrap();
        assert!(chromium.chromium);
        assert_eq!(
            chromium.args,
            vec!["--proxy-server=http://127.0.0.1:4663".to_owned()]
        );
        assert!(chromium.env.iter().all(|(key, _)| !key.contains("CA")));
        assert_eq!(
            chromium
                .env
                .iter()
                .find(|(key, _)| key == "NO_PROXY")
                .map(|(_, value)| value.as_str()),
            Some("localhost,127.0.0.1,::1")
        );
        let not_program = dir.join("notes.txt");
        std::fs::write(&not_program, b"").unwrap();
        assert_eq!(
            proxy_app_plan(&not_program, "127.0.0.1:4663", "", None),
            Err("notProgram")
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
