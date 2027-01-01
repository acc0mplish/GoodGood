//! Host side of the environment variable and hosts editors: reads run with
//! the current token, while system-scope and hosts writes run in a hidden
//! elevated helper started through the Windows UAC prompt.

use crate::native_runtime::Host;
use goodgood_core::editors::env::{self, Scope, Variable};
use goodgood_core::editors::hosts::{self, HostsDocument};
use goodgood_core::editors::protocol::{self, EditorAction, EditorRequest, EditorResponse};
use goodgood_core::editors::{EditorError, SaveOutcome, decode_hex};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use windows::Win32::Foundation::{ERROR_CANCELLED, GetLastError, WAIT_OBJECT_0, WAIT_TIMEOUT};
use windows::Win32::System::Threading::{GetExitCodeProcess, WaitForSingleObject};
use windows::Win32::UI::Shell::{
    SEE_MASK_FLAG_NO_UI, SEE_MASK_NOASYNC, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW,
    ShellExecuteExW,
};
use windows::Win32::UI::WindowsAndMessaging::SW_HIDE;
use windows::core::{PCWSTR, w};

const APPLY_ARG: &str = "--goodgood-editor-apply";
const HELPERS_TIMEOUT_MS: u32 = 120_000;

fn backup_root(host: &Host) -> Result<PathBuf, EditorError> {
    host.path()
        .app_local_data_dir()
        .map(|directory| directory.join("editors"))
        .map_err(|_| EditorError::new("pathUnavailable"))
}

fn parse_scope(scope: &str) -> Result<Scope, EditorError> {
    match scope {
        "user" => Ok(Scope::User),
        "system" => Ok(Scope::System),
        _ => Err(EditorError::new("invalidRequest")),
    }
}

fn parse_variables(value: Value) -> Result<Vec<Variable>, EditorError> {
    serde_json::from_value(value).map_err(|_| EditorError::new("invalidRequest"))
}

fn expected_bytes(expected_raw_hex: Option<&str>) -> Result<Option<Vec<u8>>, EditorError> {
    match expected_raw_hex {
        None => Ok(None),
        Some(hex) => decode_hex(hex)
            .map(Some)
            .ok_or_else(|| EditorError::new("invalidRequest")),
    }
}

fn elevated_required(scope: Scope) -> bool {
    scope == Scope::System && !goodgood_core::privilege::is_elevated()
}

fn hosts_elevated_required() -> bool {
    !goodgood_core::privilege::is_elevated()
}

fn win32_code(error: &windows::core::Error) -> u32 {
    let code = error.code().0 as u32;
    if code & 0xffff_0000 == 0x8007_0000 {
        code & 0xffff
    } else {
        code
    }
}

fn outcome_value(outcome: SaveOutcome) -> Value {
    json!({
        "changed": outcome.changed,
        "backup": outcome.backup,
    })
}

pub(super) fn env_load(host: &Host, scope: String) -> Result<Value, EditorError> {
    let scope = parse_scope(&scope)?;
    let root = backup_root(host)?;
    let variables = env::load(scope)?;
    let backup_count = env::list_backups(&root, scope).map_or(0, |list| list.len());
    Ok(json!({
        "scope": scope,
        "variables": variables,
        "backupCount": backup_count,
    }))
}

pub(super) fn env_path_issues(
    entries: Vec<String>,
    variables: Value,
) -> Result<Value, EditorError> {
    let variables = parse_variables(variables).unwrap_or_default();
    let findings = env::analyze_path_with(&entries, &variables);
    Ok(json!(findings))
}

pub(super) fn env_save(
    host: &Host,
    scope: String,
    original: Value,
    draft: Value,
) -> Result<Value, EditorError> {
    let scope = parse_scope(&scope)?;
    let original = parse_variables(original)?;
    let draft = parse_variables(draft)?;
    if !env::validate_variables(&draft).is_empty() {
        return Err(EditorError::new("invalidVariables"));
    }
    let root = backup_root(host)?;
    let outcome = if elevated_required(scope) {
        let request = EditorRequest {
            backup_root: root.to_string_lossy().into_owned(),
            action: EditorAction::EnvSave {
                scope,
                original,
                draft,
            },
        };
        run_elevated(&root, &request)?
    } else {
        env::save(scope, &original, &draft, &root)?
    };
    Ok(outcome_value(outcome))
}

pub(super) fn env_restore(host: &Host, scope: String, file: String) -> Result<Value, EditorError> {
    let scope = parse_scope(&scope)?;
    let root = backup_root(host)?;
    let outcome = if elevated_required(scope) {
        let request = EditorRequest {
            backup_root: root.to_string_lossy().into_owned(),
            action: EditorAction::EnvRestore { scope, file },
        };
        run_elevated(&root, &request)?
    } else {
        env::restore(scope, &root, &file)?
    };
    Ok(outcome_value(outcome))
}

pub(super) fn env_backups(host: &Host, scope: String) -> Result<Value, EditorError> {
    let scope = parse_scope(&scope)?;
    let root = backup_root(host)?;
    let entries = env::list_backups(&root, scope)?;
    let list: Vec<Value> = entries
        .into_iter()
        .map(|entry| {
            json!({
                "file": entry.file,
                "createdAt": entry.created_at,
                "count": entry.data.variables.len(),
            })
        })
        .collect();
    Ok(json!(list))
}

pub(super) fn env_backup(host: &Host, scope: String, file: String) -> Result<Value, EditorError> {
    let scope = parse_scope(&scope)?;
    let root = backup_root(host)?;
    let entry = env::read_backup_entry(&root, scope, &file)?;
    Ok(json!({
        "file": entry.file,
        "createdAt": entry.created_at,
        "scope": entry.data.scope,
        "variables": entry.data.variables,
    }))
}

pub(super) fn hosts_load(host: &Host) -> Result<Value, EditorError> {
    let root = backup_root(host)?;
    let loaded = hosts::load()?;
    let backup_count = hosts::list_backups(&root).map_or(0, |list| list.len());
    Ok(json!({
        "document": loaded.document,
        "rawHex": loaded.raw_hex,
        "backupCount": backup_count,
    }))
}

pub(super) fn hosts_save(
    host: &Host,
    document: Value,
    expected_raw_hex: Option<String>,
    overwrite: bool,
) -> Result<Value, EditorError> {
    let document: HostsDocument =
        serde_json::from_value(document).map_err(|_| EditorError::new("invalidRequest"))?;
    let expected = expected_bytes(expected_raw_hex.as_deref())?;
    let issues = hosts::validate(&document.lines);
    if hosts::has_errors(&issues) {
        return Err(EditorError::new("invalidLines"));
    }
    let encoded = hosts::encode(&document)?;
    if encoded.len() > hosts::MAX_FILE_BYTES {
        return Err(EditorError::new("tooLarge"));
    }
    let root = backup_root(host)?;
    let outcome = if hosts_elevated_required() {
        // Refuse a stale draft before the UAC prompt appears; the helper checks
        // again right before replacing the file.
        if !overwrite && hosts::current_bytes()? != expected {
            return Err(EditorError::new("conflict"));
        }
        let request = EditorRequest {
            backup_root: root.to_string_lossy().into_owned(),
            action: EditorAction::HostsSave {
                document,
                expected_raw_hex: expected.map(|bytes| goodgood_core::editors::encode_hex(&bytes)),
                overwrite,
            },
        };
        run_elevated(&root, &request)?
    } else {
        hosts::save(&document, expected.as_deref(), overwrite, &root)?
    };
    Ok(outcome_value(outcome))
}

pub(super) fn hosts_restore(host: &Host, file: String) -> Result<Value, EditorError> {
    let root = backup_root(host)?;
    let outcome = if hosts_elevated_required() {
        let request = EditorRequest {
            backup_root: root.to_string_lossy().into_owned(),
            action: EditorAction::HostsRestore { file },
        };
        run_elevated(&root, &request)?
    } else {
        hosts::restore(&root, &file)?
    };
    Ok(outcome_value(outcome))
}

pub(super) fn hosts_backups(host: &Host) -> Result<Value, EditorError> {
    let root = backup_root(host)?;
    let entries = hosts::list_backups(&root)?;
    let mut list = Vec::new();
    for entry in entries {
        let Ok(bytes) = hosts::backup_bytes(&entry.data) else {
            continue;
        };
        let (size, lines) = match &bytes {
            Some(bytes) => {
                let count = hosts::decode_bytes(bytes)
                    .map(|(text, _)| hosts::split_lines(&text).len())
                    .unwrap_or(0);
                (bytes.len(), count)
            }
            None => (0, 0),
        };
        list.push(json!({
            "file": entry.file,
            "createdAt": entry.created_at,
            "existed": entry.data.existed,
            "size": size,
            "lines": lines,
        }));
    }
    Ok(json!(list))
}

pub(super) fn hosts_backup(host: &Host, file: String) -> Result<Value, EditorError> {
    let root = backup_root(host)?;
    let entry = hosts::read_backup(&root, &file)?;
    let bytes = hosts::backup_bytes(&entry.data)?;
    let (text, encoding) = match &bytes {
        Some(bytes) => match hosts::decode_bytes(bytes) {
            Ok((text, encoding)) => (Some(text), Some(encoding)),
            Err(_) => (None, None),
        },
        None => (None, None),
    };
    Ok(json!({
        "file": entry.file,
        "createdAt": entry.created_at,
        "existed": entry.data.existed,
        "encoding": encoding,
        "text": text,
    }))
}

fn unique_token() -> String {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    format!(
        "{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    )
}

fn run_elevated(root: &Path, request: &EditorRequest) -> Result<SaveOutcome, EditorError> {
    let pending = root.join("pending");
    std::fs::create_dir_all(&pending).map_err(|error| EditorError::io("elevatedFailed", &error))?;
    let token = unique_token();
    let request_path = pending.join(format!("request-{token}.json"));
    let response_path = pending.join(format!("response-{token}.json"));
    let body = serde_json::to_vec(request).map_err(|_| EditorError::new("invalidRequest"))?;
    std::fs::write(&request_path, body)
        .map_err(|error| EditorError::io("elevatedFailed", &error))?;
    let result = launch_helper(&request_path, &response_path);
    let _ = std::fs::remove_file(&request_path);
    let _ = std::fs::remove_file(&response_path);
    result
}

fn launch_helper(request: &Path, response: &Path) -> Result<SaveOutcome, EditorError> {
    use goodgood_app::tasks::{Handle, wide};
    let executable =
        std::env::current_exe().map_err(|error| EditorError::io("elevatedFailed", &error))?;
    let file = wide(&executable.to_string_lossy());
    let parameters = wide(&format!(
        "{APPLY_ARG} \"{}\" \"{}\"",
        request.to_string_lossy(),
        response.to_string_lossy()
    ));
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
        if error.code() == ERROR_CANCELLED.to_hresult() {
            return Err(EditorError::with_os("cancelled", ERROR_CANCELLED.0));
        }
        let code = win32_code(&error);
        goodgood_core::diagnostics::warn("editor elevation launch", format_args!("code {code}"));
        return Err(EditorError::with_os("elevationFailed", code));
    }
    if info.hProcess.is_invalid() {
        return Err(EditorError::with_os(
            "elevationFailed",
            unsafe { GetLastError() }.0,
        ));
    }
    let process = Handle(info.hProcess);
    let waited = unsafe { WaitForSingleObject(process.0, HELPERS_TIMEOUT_MS) };
    if waited == WAIT_TIMEOUT {
        return Err(EditorError::new("elevatedTimeout"));
    }
    if waited != WAIT_OBJECT_0 {
        return Err(EditorError::with_os(
            "elevationFailed",
            unsafe { GetLastError() }.0,
        ));
    }
    let mut exit = 0u32;
    let exited = unsafe { GetExitCodeProcess(process.0, &mut exit) }.is_ok();
    let raw = std::fs::read(response).ok();
    let parsed = raw.and_then(|bytes| serde_json::from_slice::<EditorResponse>(&bytes).ok());
    let Some(response) = parsed else {
        return Err(EditorError::new("elevatedFailed"));
    };
    if !response.ok {
        return Err(response
            .error
            .unwrap_or_else(|| EditorError::new("writeFailed")));
    }
    if exited && exit != 0 && response.outcome.is_none() {
        return Err(EditorError::new("elevatedFailed"));
    }
    response
        .outcome
        .ok_or_else(|| EditorError::new("elevatedFailed"))
}

/// Runs the hidden elevated helper. Returns the process exit code when this
/// process was started for an editor write; `None` leaves normal startup alone.
pub fn run_mode() -> Option<i32> {
    let args: Vec<String> = std::env::args().collect();
    if args.get(1).map(String::as_str) != Some(APPLY_ARG) {
        return None;
    }
    if args.len() != 4 {
        return Some(87);
    }
    let response = match std::fs::read(&args[2])
        .ok()
        .and_then(|bytes| serde_json::from_slice::<EditorRequest>(&bytes).ok())
    {
        Some(request) => protocol::apply(&request),
        None => EditorResponse {
            ok: false,
            outcome: None,
            error: Some(EditorError::new("invalidRequest")),
        },
    };
    let written = serde_json::to_vec(&response)
        .ok()
        .and_then(|bytes| std::fs::write(&args[3], bytes).ok());
    Some(if written.is_some() { 0 } else { 1 })
}
