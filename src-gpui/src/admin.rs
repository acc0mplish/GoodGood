//! Host integration for the per-account administrator startup grant
//! (`goodgood_service::admin`).
use crate::native_runtime::Host;
use std::sync::{Mutex, OnceLock};

static START_ARGS: OnceLock<Vec<String>> = OnceLock::new();
static DEFERRED: Mutex<Option<bool>> = Mutex::new(None);
static FAILURE: OnceLock<String> = OnceLock::new();

/// Runs the window-station check before administrator routing: a
/// non-interactive session must fail in this process with its own exit code
/// instead of handing off to a routed copy that fails the same check.
pub fn route_after_desktop_check(
    desktop: Result<(), crate::platform::NonInteractiveSession>,
    route: impl FnOnce() -> bool,
) -> Result<bool, crate::platform::NonInteractiveSession> {
    desktop?;
    Ok(route())
}

/// Before single-instance ownership and before any window: relaunches through
/// the grant when it is enabled. Returns whether this process should end.
pub fn route(id: &str, args: &[String]) -> bool {
    let _ = START_ARGS.set(args.to_vec());
    if !goodgood_service::admin::supported() {
        return false;
    }
    if args.iter().any(|a| a == goodgood_service::admin::FALLBACK) {
        let _ = FAILURE.set(goodgood_core::tr!("admin.fallback"));
        return false;
    }
    if args
        .iter()
        .any(|a| a == goodgood_service::admin::STANDARD_ONCE)
    {
        return false;
    }
    if goodgood_core::privilege::is_elevated() || !goodgood_service::admin::enabled(id) {
        return false;
    }
    match goodgood_service::admin::prepare(id, args, true).and_then(|p| p.commit()) {
        Ok(()) => true,
        Err(error) => {
            let _ = FAILURE.set(error);
            false
        }
    }
}

/// The interface shows its first data: the start that got here succeeded.
pub fn painted() {
    if let Some(args) = START_ARGS.get() {
        goodgood_service::admin::acknowledge(args);
    }
}

pub fn status(app: &Host) -> goodgood_service::admin::Status {
    let mut status = goodgood_service::admin::status(&app.config().identifier);
    if status.enabled && status.error.is_none() {
        status.error = FAILURE.get().cloned();
    }
    status
}

/// Turns the administrator start on or off. Unless `defer`red to the next
/// `apply_mode`, the switch restarts GoodGood at once with the new privileges.
pub fn set_mode(
    app: &Host,
    enabled: bool,
    defer: bool,
    repair: Option<bool>,
) -> Result<goodgood_service::admin::Status, String> {
    let id = &app.config().identifier;
    let old_source = goodgood_service::admin::source(id);
    let restart = enabled || goodgood_service::admin::can_drop_elevation()?;
    let pending = if !enabled && restart && !defer {
        Some(goodgood_service::admin::prepare(
            id,
            &restart_args(app),
            false,
        ))
    } else {
        None
    };
    let current = goodgood_service::admin::status(id);
    let mut status = if enabled && current.ready && !repair.unwrap_or(false) {
        current
    } else {
        goodgood_service::admin::manage(id, enabled)?
    };
    if status.enabled != enabled || (enabled && !status.ready) {
        return Err(status
            .error
            .unwrap_or_else(|| goodgood_core::tr!("admin.notReady")));
    }
    // Keep the existing Startup Apps toggle; only its target follows the policy.
    crate::commands::autostart::follow_admin(app, old_source.as_deref());
    if defer {
        *DEFERRED.lock().unwrap() = Some(enabled);
    } else if restart {
        let prepared = match pending {
            Some(prepared) => prepared,
            None => goodgood_service::admin::prepare(id, &restart_args(app), enabled),
        };
        if let Err(error) = prepared.and_then(|prepared| prepared.commit()) {
            if enabled {
                return Err(error);
            }
            // Revocation remains effective when a damaged runtime prevents
            // preparing a standard-user window. Keep this window available.
            status.error = Some(goodgood_core::tr!("admin.revokedRestartFailed"));
            goodgood_core::diagnostics::warn(
                "administrator grant revoked; standard restart failed",
                goodgood_core::diagnostics::failure(&error),
            );
            return Ok(status);
        }
        app.exit(0);
    }
    Ok(status)
}

/// A restart keeps a hidden window hidden.
fn restart_args(app: &Host) -> Vec<String> {
    let hidden = app
        .get_window("main")
        .is_some_and(|w| !w.is_visible().unwrap_or(false));
    if hidden {
        vec!["--hidden".into()]
    } else {
        Vec::new()
    }
}

/// Applies a change `set_mode` deferred (onboarding finishes first).
pub fn apply_mode(app: &Host) -> Result<(), String> {
    let desired = DEFERRED.lock().unwrap().take();
    if let Some(enabled) = desired
        && (enabled || goodgood_service::admin::can_drop_elevation()?)
    {
        goodgood_service::admin::prepare(&app.config().identifier, &restart_args(app), enabled)?
            .commit()?;
        app.exit(0);
    }
    Ok(())
}

/// Starts GoodGood again with administrator rights for the audit page.
const AUDIT: &str = "--audit-continue";
const AFTER: &str = "--after-process";

/// What a start asked for by `reopen_elevated` goes on with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Continue {
    Check,
    /// The check, then the pictures of the Windows windows.
    Capture,
    /// The logs page, on one of its periods.
    Logs(LogPeriod),
}

/// How much of the logs the page shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LogPeriod {
    Day,
    Week,
    Month,
    All,
    KeyDay,
    KeyWeek,
    KeyMonth,
    KeyAll,
}

impl LogPeriod {
    const ALL: [Self; 8] = [
        Self::Day,
        Self::Week,
        Self::Month,
        Self::All,
        Self::KeyDay,
        Self::KeyWeek,
        Self::KeyMonth,
        Self::KeyAll,
    ];

    pub fn token(self) -> &'static str {
        match self {
            Self::Day => "logs-day",
            Self::Week => "logs-week",
            Self::Month => "logs-month",
            Self::All => "logs-all",
            Self::KeyDay => "logs-key-day",
            Self::KeyWeek => "logs-key-week",
            Self::KeyMonth => "logs-key-month",
            Self::KeyAll => "logs-key-all",
        }
    }

    fn parse(token: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|period| period.token() == token)
    }

    pub fn is_key(self) -> bool {
        matches!(
            self,
            Self::KeyDay | Self::KeyWeek | Self::KeyMonth | Self::KeyAll
        )
    }

    pub fn keyed(self) -> Self {
        match self {
            Self::Day => Self::KeyDay,
            Self::Week => Self::KeyWeek,
            Self::Month => Self::KeyMonth,
            Self::All => Self::KeyAll,
            other => other,
        }
    }
}

/// Asks for administrator rights (the Windows prompt), starts GoodGood with
/// them on the page `next` asks for and ends this one. Nothing ends when it is
/// refused.
pub fn reopen_elevated(app: &Host, next: Continue) -> Result<(), String> {
    use goodgood_app::tasks::wide;
    use windows::Win32::Foundation::ERROR_CANCELLED;
    use windows::Win32::UI::Shell::{
        SEE_MASK_FLAG_NO_UI, SEE_MASK_NOASYNC, SHELLEXECUTEINFOW, ShellExecuteExW,
    };
    use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
    use windows::core::{PCWSTR, w};

    let failed = |code: i32| {
        goodgood_core::diagnostics::warn(
            "administrator restart for the audit",
            format_args!("HRESULT={code:#x}"),
        );
        goodgood_core::tr!("auditPage.elevate.failed", code = format!("{code:#x}"))
    };
    let executable = std::env::current_exe()
        .map_err(|error| failed(error.raw_os_error().unwrap_or_default()))?;
    let file = wide(&executable.to_string_lossy());
    let parameters = wide(&audit_arguments(
        &app.config().identifier,
        next,
        std::process::id(),
    ));
    let mut info = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOASYNC | SEE_MASK_FLAG_NO_UI,
        lpVerb: w!("runas"),
        lpFile: PCWSTR(file.as_ptr()),
        lpParameters: PCWSTR(parameters.as_ptr()),
        nShow: SW_SHOWNORMAL.0,
        ..Default::default()
    };
    if let Err(error) = unsafe { ShellExecuteExW(&mut info) } {
        return Err(if error.code() == ERROR_CANCELLED.to_hresult() {
            goodgood_core::tr!("auditPage.elevate.cancelled")
        } else {
            failed(error.code().0)
        });
    }
    app.exit(0);
    Ok(())
}

/// The identifier has no spaces or quotes (`config::valid_identifier`).
fn audit_arguments(identifier: &str, next: Continue, process: u32) -> String {
    format!(
        "--identifier {identifier} {AUDIT} {} {AFTER} {process}",
        continue_token(next)
    )
}

fn continue_token(next: Continue) -> &'static str {
    match next {
        Continue::Check => "check",
        Continue::Capture => "capture",
        Continue::Logs(period) => period.token(),
    }
}

fn argument<'a>(args: &'a [String], name: &str) -> Option<&'a str> {
    let at = args.iter().position(|one| one == name)?;
    args.get(at + 1).map(String::as_str)
}

impl<'de> serde::Deserialize<'de> for LogPeriod {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let token = <String as serde::Deserialize>::deserialize(deserializer)?;
        Self::parse(&token).ok_or_else(|| serde::de::Error::custom("unknown log period"))
    }
}

pub fn audit_continue(args: &[String]) -> Option<Continue> {
    let token = argument(args, AUDIT)?;
    match token {
        "check" => Some(Continue::Check),
        "capture" => Some(Continue::Capture),
        _ => LogPeriod::parse(token).map(Continue::Logs),
    }
}

/// Before single-instance ownership: the GoodGood that asked for this start is
/// ending, and would otherwise be handed this one's arguments.
pub fn wait_for_previous(args: &[String]) {
    use windows::Win32::System::Threading::{
        OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject,
    };
    if audit_continue(args).is_none() {
        return;
    }
    let Some(process) = argument(args, AFTER).and_then(|id| id.parse().ok()) else {
        return;
    };
    // Gone already when it cannot be opened.
    if let Ok(process) = unsafe { OpenProcess(PROCESS_SYNCHRONIZE, false, process) } {
        let process = goodgood_app::tasks::Handle(process);
        unsafe { WaitForSingleObject(process.0, 15_000) };
    }
}

#[cfg(test)]
mod tests {
    use super::{Continue, LogPeriod, audit_arguments, audit_continue, route_after_desktop_check};
    use crate::platform::NonInteractiveSession;
    use std::cell::Cell;

    fn split(line: &str) -> Vec<String> {
        line.split(' ').map(str::to_owned).collect()
    }

    #[test]
    fn a_non_interactive_session_ends_before_administrator_routing() {
        let session = NonInteractiveSession {
            session_id: Some(0),
            station_flags: Some(0),
        };
        let routed = Cell::new(false);
        assert_eq!(
            route_after_desktop_check(Err(session.clone()), || {
                routed.set(true);
                true
            }),
            Err(session)
        );
        assert!(!routed.get());
        assert_eq!(route_after_desktop_check(Ok(()), || true), Ok(true));
        assert_eq!(route_after_desktop_check(Ok(()), || false), Ok(false));
    }

    #[test]
    fn the_new_start_reads_what_the_old_one_wrote() {
        let line = audit_arguments("dev.goodgood.example", Continue::Capture, 42);
        assert_eq!(audit_continue(&split(&line)), Some(Continue::Capture));
        assert_eq!(super::argument(&split(&line), super::AFTER), Some("42"));
        let line = audit_arguments("dev.goodgood.example", Continue::Check, 42);
        assert_eq!(audit_continue(&split(&line)), Some(Continue::Check));
        for other in ["", "--audit-continue", "--audit-continue apply"] {
            assert_eq!(audit_continue(&split(other)), None, "{other}");
        }
    }

    #[test]
    fn every_continue_survives_the_command_line() {
        for next in [
            Continue::Check,
            Continue::Capture,
            Continue::Logs(LogPeriod::Day),
            Continue::Logs(LogPeriod::Week),
            Continue::Logs(LogPeriod::Month),
            Continue::Logs(LogPeriod::All),
            Continue::Logs(LogPeriod::KeyDay),
            Continue::Logs(LogPeriod::KeyWeek),
            Continue::Logs(LogPeriod::KeyMonth),
            Continue::Logs(LogPeriod::KeyAll),
        ] {
            let line = audit_arguments("dev.goodgood.example", next, 42);
            assert_eq!(audit_continue(&split(&line)), Some(next), "{next:?}");
        }
        for other in [
            "logs",
            "logs-year",
            "logs-day;x",
            "logs-key",
            "logs-key-year",
            "logs-key-day;x",
        ] {
            let line = format!("--audit-continue {other}");
            assert_eq!(audit_continue(&split(&line)), None, "{other}");
        }
        let parsed: Result<LogPeriod, _> = serde_json::from_str("\"logs-key-week\"");
        assert_eq!(parsed.ok(), Some(LogPeriod::KeyWeek));
        assert_eq!(LogPeriod::Week.keyed(), LogPeriod::KeyWeek);
        assert!(LogPeriod::KeyMonth.is_key() && !LogPeriod::Month.is_key());
    }

    #[test]
    fn log_periods_use_prefixed_words_on_the_command_line() {
        for (period, word) in [
            (LogPeriod::Day, "logs-day"),
            (LogPeriod::Week, "logs-week"),
            (LogPeriod::Month, "logs-month"),
            (LogPeriod::All, "logs-all"),
        ] {
            assert_eq!(period.token(), word);
            let line = audit_arguments("dev.goodgood.example", Continue::Logs(period), 42);
            let line = split(&line);
            assert_eq!(super::argument(&line, super::AUDIT), Some(word));
            assert_eq!(audit_continue(&line), Some(Continue::Logs(period)));
        }
    }
}
