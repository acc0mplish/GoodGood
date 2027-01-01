//! Per-application power plan and keep-awake control.
//!
//! [`PowerArbiter`] is a state machine: the rules thread hands it the rules
//! whose programs are running, and it decides when the machine-wide active
//! power plan changes, through a [`PowerBackend`]. Only [`Windows`] touches the
//! system. Every switch writes a marker first (baseline and applied plan), so a
//! plan left behind by a crash or a forced stop is restored by the next start
//! through [`recover`]. Keep-awake is per thread and needs no marker: Windows
//! releases it when the thread or the process ends.
//!
//! Only plan GUIDs and Win32 codes are logged or written; plan names are
//! user-editable text and never leave the enumeration.

use std::collections::HashSet;
use std::ffi::c_void;
use std::fs::{self, File, OpenOptions};
use std::io::{Read as _, Write as _};
use std::os::windows::fs::OpenOptionsExt as _;
use std::os::windows::io::AsRawHandle as _;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use windows::Win32::Foundation::{
    ERROR_INVALID_DATA, ERROR_MORE_DATA, ERROR_NO_MORE_ITEMS, ERROR_SUCCESS, GetLastError, HANDLE,
    HLOCAL, LocalFree,
};
use windows::Win32::Security::Authorization::{
    ConvertSidToStringSidW, GetSecurityInfo, SE_FILE_OBJECT,
};
use windows::Win32::Security::Cryptography::{BCRYPT_USE_SYSTEM_PREFERRED_RNG, BCryptGenRandom};
use windows::Win32::Security::{
    ACCESS_ALLOWED_ACE, ACE_HEADER, ACL, DACL_SECURITY_INFORMATION, GetAce, GetTokenInformation,
    OWNER_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, PSID, TOKEN_QUERY, TOKEN_USER, TokenUser,
};
use windows::Win32::Storage::FileSystem::{
    BY_HANDLE_FILE_INFORMATION, FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_REPARSE_POINT,
    FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, GetFileInformationByHandle,
};
use windows::Win32::System::Power::{
    ACCESS_SCHEME, ES_CONTINUOUS, ES_DISPLAY_REQUIRED, ES_SYSTEM_REQUIRED, EXECUTION_STATE,
    PowerEnumerate, PowerGetActiveScheme, PowerReadFriendlyName, PowerSetActiveScheme,
    SetThreadExecutionState,
};
use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
use windows::core::{GUID, PWSTR};

use crate::diagnostics;

/// File name callers should use for the marker (inside the application's local data).
pub const MARKER_FILE: &str = "power-rules-guard.json";
const MARKER_VERSION: u32 = 1;
/// A matching program must be unseen for this long, in this many rounds, before its plan ends.
const UNSEEN_ROUNDS: u32 = 2;
const UNSEEN_GRACE: Duration = Duration::from_secs(3);
/// Upper bound for the plan enumeration, so a misbehaving driver cannot loop forever.
const MAX_PLANS: u32 = 1024;
/// Delay before a refused plan switch is tried again. It doubles with each
/// refusal of the same plan, up to `REFUSAL_CAP`, so a policy that keeps
/// refusing costs a marker write now and then, not one per sample.
const REFUSAL_DELAY: Duration = Duration::from_secs(5);
const REFUSAL_CAP: Duration = Duration::from_secs(600);

/// A power plan GUID.
pub type PlanId = GUID;

/// What a rule asks Windows to keep awake while its program runs. `Display`
/// includes `System`, so the derived order puts the stronger request last.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum KeepAwake {
    /// Prevents idle sleep.
    System,
    /// Prevents idle sleep and turning the display off.
    Display,
}

/// The Windows calls the arbiter needs. Tests substitute a fake; production uses [`Windows`].
pub trait PowerBackend {
    /// The machine-wide active plan.
    fn active(&self) -> Result<PlanId, u32>;
    /// Make `plan` the machine-wide active plan.
    fn set_active(&self, plan: PlanId) -> Result<(), u32>;
    /// Every plan the user can select.
    fn plans(&self) -> Result<Vec<PlanId>, u32>;
    /// Keep the calling thread's machine awake; `None` releases the request.
    /// Must be called on the thread that owns the request.
    fn set_keep_awake(&self, keep: Option<KeepAwake>) -> Result<(), u32>;
}

/// The real backend: documented power and execution-state calls only.
#[derive(Debug, Clone, Copy)]
pub struct Windows;

impl PowerBackend for Windows {
    fn active(&self) -> Result<PlanId, u32> {
        let mut out: *mut GUID = std::ptr::null_mut();
        // SAFETY: on success Windows allocates one GUID and returns its pointer
        // through `out`; it is read once and released with LocalFree below.
        let status = unsafe { PowerGetActiveScheme(None, &mut out) };
        if status.0 != 0 {
            return Err(status.0);
        }
        if out.is_null() {
            return Err(ERROR_INVALID_DATA.0);
        }
        let plan = unsafe { *out };
        unsafe { LocalFree(Some(HLOCAL(out.cast()))) };
        Ok(plan)
    }

    fn set_active(&self, plan: PlanId) -> Result<(), u32> {
        let pointer: *const GUID = &plan;
        // SAFETY: `pointer` refers to a live GUID for the duration of the call.
        let status = unsafe { PowerSetActiveScheme(None, Some(pointer)) };
        if status.0 == 0 { Ok(()) } else { Err(status.0) }
    }

    fn plans(&self) -> Result<Vec<PlanId>, u32> {
        let mut plans = Vec::new();
        for index in 0..MAX_PLANS {
            let mut plan = PlanId::default();
            let mut size = std::mem::size_of::<PlanId>() as u32;
            // SAFETY: the buffer is one GUID and `size` names its length.
            let status = unsafe {
                PowerEnumerate(
                    None,
                    None,
                    None,
                    ACCESS_SCHEME,
                    index,
                    Some((&mut plan as *mut PlanId).cast()),
                    &mut size,
                )
            };
            if status == ERROR_NO_MORE_ITEMS {
                return Ok(plans);
            }
            if status.0 != 0 {
                return Err(status.0);
            }
            plans.push(plan);
        }
        Err(ERROR_MORE_DATA.0)
    }

    fn set_keep_awake(&self, keep: Option<KeepAwake>) -> Result<(), u32> {
        let mut flags = ES_CONTINUOUS.0;
        if keep.is_some() {
            flags |= ES_SYSTEM_REQUIRED.0;
        }
        if keep == Some(KeepAwake::Display) {
            flags |= ES_DISPLAY_REQUIRED.0;
        }
        // SAFETY: no pointers; the call only updates this thread's state.
        let previous = unsafe { SetThreadExecutionState(EXECUTION_STATE(flags)) };
        if previous.0 == 0 {
            // SAFETY: reads the calling thread's last error code.
            return Err(unsafe { GetLastError() }.0);
        }
        Ok(())
    }
}

/// The friendly name Windows shows for `plan`. This is OS text, not a GoodGood
/// string, and it is for display only.
pub fn plan_name(plan: &PlanId) -> Result<String, u32> {
    let pointer: *const GUID = plan;
    let mut size = 0u32;
    // SAFETY: a null buffer asks only for the required size.
    let status = unsafe { PowerReadFriendlyName(None, Some(pointer), None, None, None, &mut size) };
    if status.0 != 0 && status.0 != ERROR_MORE_DATA.0 {
        return Err(status.0);
    }
    if size == 0 {
        return Ok(String::new());
    }
    let mut buffer = vec![0u16; (size as usize).div_ceil(2)];
    // SAFETY: `buffer` holds `size` bytes, and `size` is updated to the bytes written.
    let status = unsafe {
        PowerReadFriendlyName(
            None,
            Some(pointer),
            None,
            None,
            Some(buffer.as_mut_ptr().cast()),
            &mut size,
        )
    };
    if status.0 != 0 {
        return Err(status.0);
    }
    let units = (size as usize / 2).min(buffer.len());
    let end = buffer[..units]
        .iter()
        .position(|&c| c == 0)
        .unwrap_or(units);
    Ok(String::from_utf16_lossy(&buffer[..end]))
}

/// Canonical lowercase text form, `xxxxxxxx-xxxx-xxxx-xxxx-xxxxxxxxxxxx`.
pub fn format_guid(guid: &PlanId) -> String {
    let d = guid.data4;
    format!(
        "{:08x}-{:04x}-{:04x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
        guid.data1, guid.data2, guid.data3, d[0], d[1], d[2], d[3], d[4], d[5], d[6], d[7]
    )
}

/// Parses the canonical form written by [`format_guid`] (either case). Anything else is `None`.
pub fn parse_guid(text: &str) -> Option<PlanId> {
    let bytes = text.as_bytes();
    if bytes.len() != 36 {
        return None;
    }
    for (i, &b) in bytes.iter().enumerate() {
        let dash = matches!(i, 8 | 13 | 18 | 23);
        if dash != (b == b'-') {
            return None;
        }
        if !dash && !b.is_ascii_hexdigit() {
            return None;
        }
    }
    let hex = |range: std::ops::Range<usize>| u64::from_str_radix(&text[range], 16).ok();
    let data1 = u32::try_from(hex(0..8)?).ok()?;
    let data2 = u16::try_from(hex(9..13)?).ok()?;
    let data3 = u16::try_from(hex(14..18)?).ok()?;
    let mut data4 = [0u8; 8];
    data4[0] = hex(19..21)? as u8;
    data4[1] = hex(21..23)? as u8;
    for (i, slot) in data4.iter_mut().enumerate().skip(2) {
        let start = 24 + (i - 2) * 2;
        *slot = hex(start..start + 2)? as u8;
    }
    Some(GUID {
        data1,
        data2,
        data3,
        data4,
    })
}

/// One rule whose program is running this round.
#[derive(Debug, Clone, PartialEq)]
pub struct Wanted {
    pub id: String,
    pub plan: Option<PlanId>,
    pub keep: Option<KeepAwake>,
}

#[derive(Debug, Clone)]
struct Tracked {
    id: String,
    plan: Option<PlanId>,
    keep: Option<KeepAwake>,
    last_seen: Instant,
    missed: u32,
}

/// One managed stretch: from the first plan switch until the baseline is back.
#[derive(Debug, Clone, Copy)]
struct Episode {
    baseline: PlanId,
    applied: PlanId,
    /// The plan changed outside GoodGood; the user's choice stands until the episode ends.
    user_changed: bool,
}

/// A plan switch that Windows refused or failed, and when it may be tried again.
#[derive(Debug, Clone, Copy)]
struct Refusal {
    plan: PlanId,
    refusals: u32,
    retry_at: Instant,
}

/// What a power rule's request is doing, for the rules page.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum PowerState {
    /// Its plan is the machine's active plan.
    Applied,
    /// It asks only for keep-awake, and that request is in effect.
    KeepAwakeOnly,
    /// Its plan should be active but is not, or its keep-awake request failed.
    Failed,
    /// The user chose another plan while GoodGood managed the stretch, so
    /// GoodGood stopped managing it and did not restore the baseline.
    UserChanged,
    /// Another running rule's plan is the one in effect.
    Superseded,
}

/// Marker body. Holds GUIDs only; the plan name is never written.
#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Marker {
    version: u32,
    baseline: String,
    applied: String,
    pid: u32,
    written_at_ms: u64,
}

/// State machine for power rules. Keep it behind one lock; never hold the lock across a service RPC.
#[derive(Debug)]
pub struct PowerArbiter {
    marker: PathBuf,
    /// Oldest first. The last entry that names a plan wins (most recent start).
    tracked: Vec<Tracked>,
    episode: Option<Episode>,
    keep: Option<KeepAwake>,
    /// A manual timer's keep-awake request, beside the running rules'.
    manual_keep: Option<KeepAwake>,
    /// The keep-awake call failed and has not succeeded since.
    keep_failed: bool,
    refusal: Option<Refusal>,
    /// Startup recovery could not read the marker's state; no new switch starts.
    blocked: bool,
    released: bool,
    failures: u32,
}

/// What startup recovery left of a marker from an earlier run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Recovery {
    /// No marker remains: none existed, or it was resolved.
    Clear,
    /// The switch is not undone yet. `applied` is still the active plan and
    /// `baseline` is the plan to return to; the arbiter continues that stretch.
    Pending { baseline: PlanId, applied: PlanId },
    /// The marker exists but cannot be read, so its baseline is unknown. No
    /// switch starts until the next start, when recovery runs again.
    Unknown,
}

impl PowerArbiter {
    pub fn new(marker: PathBuf) -> Self {
        Self {
            marker,
            tracked: Vec::new(),
            episode: None,
            keep: None,
            manual_keep: None,
            keep_failed: false,
            refusal: None,
            blocked: false,
            released: false,
            failures: 0,
        }
    }

    /// Takes over what startup recovery left, before the first round. A
    /// pending switch becomes the current stretch, so its baseline is restored
    /// instead of the plan active at this start.
    pub fn resume(&mut self, recovery: Recovery) {
        match recovery {
            Recovery::Clear => {}
            Recovery::Pending { baseline, applied } => {
                self.episode = Some(Episode {
                    baseline,
                    applied,
                    user_changed: false,
                });
            }
            Recovery::Unknown => self.blocked = true,
        }
    }

    /// One round: `wanted` lists the enabled rules whose programs are running.
    pub fn observe(&mut self, backend: &dyn PowerBackend, now: Instant, wanted: &[Wanted]) {
        if self.released {
            return;
        }
        for tracked in &mut self.tracked {
            match wanted.iter().find(|w| w.id == tracked.id) {
                Some(w) => {
                    tracked.plan = w.plan;
                    tracked.keep = w.keep;
                    tracked.last_seen = now;
                    tracked.missed = 0;
                }
                None => tracked.missed = tracked.missed.saturating_add(1),
            }
        }
        for w in wanted {
            if !self.tracked.iter().any(|t| t.id == w.id) {
                self.tracked.push(Tracked {
                    id: w.id.clone(),
                    plan: w.plan,
                    keep: w.keep,
                    last_seen: now,
                    missed: 0,
                });
            }
        }
        // A program that blinks out for one sample keeps its plan (sampling gaps).
        self.tracked.retain(|t| {
            t.missed < UNSEEN_ROUNDS || now.saturating_duration_since(t.last_seen) < UNSEEN_GRACE
        });
        self.settle(backend, now);
    }

    /// Drops rules that are no longer enabled at once, without the unseen grace.
    pub fn retire(&mut self, backend: &dyn PowerBackend, enabled: &HashSet<String>, now: Instant) {
        if self.released {
            return;
        }
        self.tracked.retain(|t| enabled.contains(&t.id));
        self.settle(backend, now);
    }

    /// Whether `id` is currently matched by a running program.
    pub fn is_active(&self, id: &str) -> bool {
        self.tracked.iter().any(|t| t.id == id)
    }

    /// What the power request of `id` is doing now; None when no running
    /// program matches the rule.
    pub fn state_of(&self, id: &str) -> Option<PowerState> {
        let tracked = self.tracked.iter().find(|t| t.id == id)?;
        let Some(plan) = tracked.plan else {
            return Some(if self.keep_failed {
                PowerState::Failed
            } else {
                PowerState::KeepAwakeOnly
            });
        };
        if self.episode.is_some_and(|e| e.user_changed) {
            return Some(PowerState::UserChanged);
        }
        Some(match self.winning_plan() {
            Some(winner) if winner == plan => match self.episode {
                Some(episode) if episode.applied == plan => PowerState::Applied,
                _ => PowerState::Failed,
            },
            _ => PowerState::Superseded,
        })
    }

    /// Failed attempts since start (saturating).
    pub fn failures(&self) -> u32 {
        self.failures
    }

    /// Restores the baseline plan and stops managing. Idempotent. Does not
    /// wait for the observing thread, so it can run during shutdown.
    pub fn release(&mut self, backend: &dyn PowerBackend) {
        if self.released {
            return;
        }
        self.released = true;
        self.tracked.clear();
        self.manual_keep = None;
        let Some(episode) = self.episode.take() else {
            return;
        };
        if episode.user_changed {
            self.remove_marker();
            return;
        }
        match backend.active() {
            Ok(current) if current == episode.applied => {
                self.restore(backend, episode);
            }
            Ok(_) => self.remove_marker(),
            Err(code) => {
                self.fail("power.read_failed", code);
                self.episode = Some(episode);
            }
        }
    }

    /// The plan of the most recent rule that names one.
    fn winning_plan(&self) -> Option<PlanId> {
        self.tracked.iter().rev().find_map(|t| t.plan)
    }

    fn settle(&mut self, backend: &dyn PowerBackend, now: Instant) {
        let want_keep = self.keep_request();
        if want_keep != self.keep {
            match backend.set_keep_awake(want_keep) {
                Ok(()) => {
                    self.keep = want_keep;
                    self.keep_failed = false;
                }
                Err(code) => {
                    self.keep_failed = true;
                    self.fail("power.keep_awake_failed", code);
                }
            }
        }
        let want_plan = self.winning_plan();
        self.apply_plan(backend, want_plan, now);
    }

    /// The strongest keep-awake request of the running rules and the manual
    /// timer.
    fn keep_request(&self) -> Option<KeepAwake> {
        self.tracked
            .iter()
            .filter_map(|t| t.keep)
            .chain(self.manual_keep)
            .max()
    }

    /// Holds or releases the manual keep-awake request without touching the
    /// rules' own requests: whichever asks for the stronger state wins.
    pub fn set_manual_keep_awake(
        &mut self,
        backend: &dyn PowerBackend,
        keep: Option<KeepAwake>,
    ) -> Result<(), u32> {
        if self.released {
            return Ok(());
        }
        self.manual_keep = keep;
        let want_keep = self.keep_request();
        if want_keep != self.keep {
            match backend.set_keep_awake(want_keep) {
                Ok(()) => {
                    self.keep = want_keep;
                    self.keep_failed = false;
                }
                Err(code) => {
                    self.keep_failed = true;
                    self.fail("power.keep_awake_failed", code);
                    return Err(code);
                }
            }
        }
        if self.keep_failed { Err(0) } else { Ok(()) }
    }

    fn apply_plan(&mut self, backend: &dyn PowerBackend, want: Option<PlanId>, now: Instant) {
        if self.episode.is_none() {
            if want.is_none() || self.blocked {
                return;
            }
            match backend.active() {
                Ok(baseline) => {
                    self.episode = Some(Episode {
                        baseline,
                        applied: baseline,
                        user_changed: false,
                    });
                }
                Err(code) => {
                    self.fail("power.read_failed", code);
                    return;
                }
            }
        }
        let Some(mut episode) = self.episode else {
            return;
        };
        if episode.user_changed {
            if want.is_none() {
                self.episode = None;
            }
            return;
        }
        let current = match backend.active() {
            Ok(current) => current,
            Err(code) => {
                self.fail("power.read_failed", code);
                return;
            }
        };
        if current != episode.applied {
            // The user (or another program) chose a plan: keep it, stop managing.
            diagnostics::warn("power.user_changed", "plan changed outside GoodGood");
            self.remove_marker();
            episode.user_changed = true;
            self.episode = if want.is_none() { None } else { Some(episode) };
            return;
        }
        match want {
            Some(plan) if plan != episode.applied => self.switch(backend, episode, plan, now),
            Some(_) => {}
            None => self.restore(backend, episode),
        }
    }

    fn switch(&mut self, backend: &dyn PowerBackend, episode: Episode, plan: PlanId, now: Instant) {
        // A plan refused recently is not tried again until its delay has passed.
        if let Some(refusal) = self.refusal
            && refusal.plan == plan
            && now < refusal.retry_at
        {
            return;
        }
        match backend.plans() {
            Ok(list) if list.contains(&plan) => {}
            Ok(_) => {
                self.refuse(plan, now);
                self.fail("power.plan_missing", 0);
                return;
            }
            Err(code) => {
                self.refuse(plan, now);
                self.fail("power.read_failed", code);
                return;
            }
        }
        // The marker must name the plan before the switch; no marker, no switch.
        if let Err(error) = write_marker(&self.marker, episode.baseline, plan) {
            diagnostics::file_failure("power.marker_unwritable", &self.marker, &error);
            self.refuse(plan, now);
            self.failures = self.failures.saturating_add(1);
            return;
        }
        match backend.set_active(plan) {
            Ok(()) => {
                self.refusal = None;
                self.episode = Some(Episode {
                    applied: plan,
                    ..episode
                });
            }
            Err(code) => {
                // Put the marker back to the plan that is really active.
                if let Err(error) = write_marker(&self.marker, episode.baseline, episode.applied) {
                    diagnostics::file_failure("power.marker_unwritable", &self.marker, &error);
                }
                self.refuse(plan, now);
                self.fail("power.switch_failed", code);
            }
        }
    }

    /// Records a refused switch to `plan` and when it may be tried again.
    fn refuse(&mut self, plan: PlanId, now: Instant) {
        let refusals = match self.refusal {
            Some(previous) if previous.plan == plan => previous.refusals.saturating_add(1),
            _ => 1,
        };
        // 5 s, 10 s, 20 s, ... capped; the shift stays well inside u32.
        let shift = (refusals - 1).min(10);
        let delay = (REFUSAL_DELAY * (1u32 << shift)).min(REFUSAL_CAP);
        self.refusal = Some(Refusal {
            plan,
            refusals,
            retry_at: now + delay,
        });
    }

    fn restore(&mut self, backend: &dyn PowerBackend, episode: Episode) {
        if episode.applied != episode.baseline
            && let Err(code) = backend.set_active(episode.baseline)
        {
            // The marker stays so the next round or the next start retries.
            self.fail("power.restore_failed", code);
            self.episode = Some(episode);
            return;
        }
        self.remove_marker();
        self.episode = None;
    }

    fn remove_marker(&mut self) {
        remove_marker_file(&self.marker);
    }

    fn fail(&mut self, event: &'static str, code: u32) {
        self.failures = self.failures.saturating_add(1);
        diagnostics::warn(event, diagnostics::code(code));
    }
}

/// One selectable plan as the rule editor shows it.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PlanEntry {
    pub guid: String,
    /// Windows' own name for the plan; empty when Windows does not give one.
    pub name: String,
}

/// Every selectable plan and the active one, for the rule editor.
#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PlanList {
    pub plans: Vec<PlanEntry>,
    /// GUID of the active plan, when it can be read.
    pub active: Option<String>,
}

/// Lists the plans with their names. A failed enumeration gives an empty list
/// and logs only the Win32 code, never a name.
pub fn plan_list() -> PlanList {
    let active = Windows.active().ok().map(|guid| format_guid(&guid));
    let plans = match Windows.plans() {
        Ok(plans) => plans
            .iter()
            .map(|plan| PlanEntry {
                guid: format_guid(plan),
                name: plan_name(plan).unwrap_or_default(),
            })
            .collect(),
        Err(code) => {
            diagnostics::warn("power.list_failed", diagnostics::code(code));
            Vec::new()
        }
    };
    PlanList { plans, active }
}

/// Startup recovery: undoes a switch that a previous run never restored, and
/// reports what is left for [`PowerArbiter::resume`]. Runs before any rule and
/// regardless of rules, outside `--test` runs.
pub fn recover(marker: &Path, backend: &dyn PowerBackend) -> Recovery {
    let bytes = match read_marker(marker) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Recovery::Clear,
        Err(error) => {
            // Unknown state: leave both the plan and the marker alone.
            diagnostics::file_failure("power.marker_unreadable", marker, &error);
            return Recovery::Unknown;
        }
    };
    let Some((baseline, applied)) = parse_marker(&bytes) else {
        // Without a readable baseline nothing can be restored safely.
        diagnostics::warn("power.marker_corrupt", "marker discarded");
        remove_marker_file(marker);
        return Recovery::Clear;
    };
    let pending = Recovery::Pending { baseline, applied };
    let current = match backend.active() {
        Ok(current) => current,
        Err(code) => {
            diagnostics::warn("power.read_failed", diagnostics::code(code));
            return pending;
        }
    };
    if current != applied {
        // Changed since the crash: that choice is the user's. Keep it.
        remove_marker_file(marker);
        return Recovery::Clear;
    }
    match backend.plans() {
        Ok(list) if list.contains(&baseline) => {}
        Ok(_) => {
            diagnostics::warn("power.plan_missing", "baseline plan no longer exists");
            remove_marker_file(marker);
            return Recovery::Clear;
        }
        Err(code) => {
            diagnostics::warn("power.read_failed", diagnostics::code(code));
            return pending;
        }
    }
    if current == baseline {
        remove_marker_file(marker);
        return Recovery::Clear;
    }
    match backend.set_active(baseline) {
        Ok(()) => {
            remove_marker_file(marker);
            Recovery::Clear
        }
        Err(code) => {
            diagnostics::warn("power.restore_failed", diagnostics::code(code));
            pending
        }
    }
}

fn parse_marker(bytes: &[u8]) -> Option<(PlanId, PlanId)> {
    let marker: Marker = serde_json::from_slice(bytes).ok()?;
    if marker.version != MARKER_VERSION {
        return None;
    }
    Some((parse_guid(&marker.baseline)?, parse_guid(&marker.applied)?))
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// A marker body is a few hundred bytes; anything larger is not ours.
const MAX_MARKER_BYTES: u64 = 64 * 1024;
/// Access bits through which another account could add, replace or delete the
/// marker inside its directory.
const WRITE_ACCESS: u32 = 0x0000_0002
    | 0x0000_0004
    | 0x0000_0010
    | 0x0000_0040
    | 0x0000_0100
    | 0x0001_0000
    | 0x0004_0000
    | 0x0008_0000
    | 0x1000_0000
    | 0x4000_0000;

fn invalid_marker(message: &'static str) -> std::io::Error {
    std::io::Error::new(std::io::ErrorKind::InvalidData, message)
}

fn windows_error(error: windows::core::Error) -> std::io::Error {
    let code = error.code().0 as u32;
    let code = if code & 0xffff_0000 == 0x8007_0000 {
        code & 0xffff
    } else {
        code
    };
    std::io::Error::from_raw_os_error(code as i32)
}

fn sid_string(sid: PSID) -> Option<String> {
    let mut text = PWSTR::null();
    unsafe { ConvertSidToStringSidW(sid, &mut text) }.ok()?;
    let value = unsafe { text.to_string() }.ok();
    unsafe {
        let _ = LocalFree(Some(HLOCAL(text.0.cast())));
    }
    value
}

fn trusted_sid(sid: &str) -> bool {
    matches!(sid, "S-1-5-18" | "S-1-5-32-544")
}

fn current_user_sid() -> std::io::Result<String> {
    let mut token = HANDLE::default();
    unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) }
        .map_err(windows_error)?;
    let token = crate::util::OwnedHandle(token);
    let mut buffer = [0u64; 32];
    let mut size = 0u32;
    unsafe {
        GetTokenInformation(
            token.0,
            TokenUser,
            Some(buffer.as_mut_ptr().cast()),
            size_of_val(&buffer) as u32,
            &mut size,
        )
    }
    .map_err(windows_error)?;
    let user = unsafe { &*buffer.as_ptr().cast::<TOKEN_USER>() };
    sid_string(user.User.Sid).ok_or_else(|| invalid_marker("current user SID unavailable"))
}

fn marker_directory(path: &Path) -> &Path {
    match path.parent() {
        Some(dir) if !dir.as_os_str().is_empty() => dir,
        _ => Path::new("."),
    }
}

fn check_marker_directory_security(
    owner: PSID,
    dacl: *const ACL,
    user: &str,
) -> std::io::Result<()> {
    let owner = sid_string(owner).ok_or_else(|| invalid_marker("marker directory owner"))?;
    if owner != user && !trusted_sid(&owner) {
        return Err(invalid_marker(
            "marker directory owner is not the current user",
        ));
    }
    let count = unsafe { (*dacl).AceCount };
    for index in 0..u32::from(count) {
        let mut ace = std::ptr::null_mut::<c_void>();
        unsafe { GetAce(dacl, index, &mut ace) }.map_err(windows_error)?;
        let header = unsafe { &*ace.cast::<ACE_HEADER>() };
        match header.AceType {
            0 | 9 if usize::from(header.AceSize) >= size_of::<ACCESS_ALLOWED_ACE>() => {
                let allow = unsafe { &*ace.cast::<ACCESS_ALLOWED_ACE>() };
                if allow.Mask & WRITE_ACCESS == 0 {
                    continue;
                }
                let sid = PSID((&raw const allow.SidStart).cast_mut().cast());
                let sid =
                    sid_string(sid).ok_or_else(|| invalid_marker("marker directory ACL SID"))?;
                // CREATOR OWNER applies to children created by trusted writers.
                if sid != user && !trusted_sid(&sid) && sid != "S-1-3-0" {
                    return Err(invalid_marker(
                        "marker directory is writable by another account",
                    ));
                }
            }
            0 | 9 => return Err(invalid_marker("malformed marker directory ACL entry")),
            // Access-denied entries only narrow access; deny-object and
            // callback variants share their layouts in this position.
            1 | 6 | 10 | 12 => {}
            _ => return Err(invalid_marker("unsupported marker directory ACL entry")),
        }
    }
    Ok(())
}

/// The marker lives under the user's local data, which the same user can write.
/// Before using it, require the directory itself to be a real directory owned
/// by the current user (or a trusted system account) and not writable by any
/// other account, so a planted junction or permissive ACL is rejected.
fn verify_marker_directory(dir: &Path) -> std::io::Result<()> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags((FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT).0)
        .open(dir)?;
    let handle = HANDLE(file.as_raw_handle());
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    unsafe { GetFileInformationByHandle(handle, &mut info) }.map_err(windows_error)?;
    if info.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY.0 == 0
        || info.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0
    {
        return Err(invalid_marker("marker directory is not a plain directory"));
    }
    let user = current_user_sid()?;
    let mut owner = PSID::default();
    let mut dacl = std::ptr::null_mut::<ACL>();
    let mut descriptor = PSECURITY_DESCRIPTOR::default();
    let status = unsafe {
        GetSecurityInfo(
            handle,
            SE_FILE_OBJECT,
            OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION,
            Some(&mut owner),
            None,
            Some(&mut dacl),
            None,
            Some(&mut descriptor),
        )
    };
    let result = if status != ERROR_SUCCESS {
        Err(std::io::Error::from_raw_os_error(status.0 as i32))
    } else if owner.is_invalid() || dacl.is_null() {
        Err(invalid_marker("marker directory security is missing"))
    } else {
        check_marker_directory_security(owner, dacl, &user)
    };
    if !descriptor.0.is_null() {
        unsafe {
            let _ = LocalFree(Some(HLOCAL(descriptor.0)));
        }
    }
    result
}

fn ensure_plain_file(file: &File) -> std::io::Result<()> {
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    unsafe { GetFileInformationByHandle(HANDLE(file.as_raw_handle()), &mut info) }
        .map_err(windows_error)?;
    if info.dwFileAttributes & (FILE_ATTRIBUTE_REPARSE_POINT.0 | FILE_ATTRIBUTE_DIRECTORY.0) != 0
        || info.nNumberOfLinks != 1
    {
        return Err(invalid_marker("marker is a link or reparse point"));
    }
    Ok(())
}

fn verify_plain_or_missing(path: &Path) -> std::io::Result<()> {
    match OpenOptions::new()
        .read(true)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0)
        .open(path)
    {
        Ok(file) => ensure_plain_file(&file),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
}

fn read_marker(path: &Path) -> std::io::Result<Vec<u8>> {
    verify_marker_directory(marker_directory(path))?;
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0)
        .open(path)?;
    ensure_plain_file(&file)?;
    let mut reader = file.take(MAX_MARKER_BYTES + 1);
    let mut bytes = Vec::new();
    reader.read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_MARKER_BYTES {
        return Err(invalid_marker("marker is too large"));
    }
    Ok(bytes)
}

fn temporary_marker_path(dir: &Path, path: &Path) -> std::io::Result<PathBuf> {
    let mut random = [0u8; 16];
    let status = unsafe { BCryptGenRandom(None, &mut random, BCRYPT_USE_SYSTEM_PREFERRED_RNG) };
    if status.is_err() {
        return Err(std::io::Error::other("random marker name unavailable"));
    }
    let token: String = random.iter().map(|byte| format!("{byte:02x}")).collect();
    let stem = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| "power-marker".into());
    Ok(dir.join(format!(".{stem}.{token}.tmp")))
}

fn create_temporary_marker(dir: &Path, path: &Path) -> std::io::Result<(PathBuf, File)> {
    for _ in 0..8 {
        let temporary = temporary_marker_path(dir, path)?;
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0)
            .open(&temporary)
        {
            Ok(file) => return Ok((temporary, file)),
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        }
    }
    Err(std::io::Error::new(
        std::io::ErrorKind::AlreadyExists,
        "temporary marker name is in use",
    ))
}

/// Writes the marker atomically (new temporary file, flush, rename).
fn write_marker(path: &Path, baseline: PlanId, applied: PlanId) -> std::io::Result<()> {
    let body = Marker {
        version: MARKER_VERSION,
        baseline: format_guid(&baseline),
        applied: format_guid(&applied),
        pid: std::process::id(),
        written_at_ms: now_ms(),
    };
    let bytes = serde_json::to_vec(&body).map_err(std::io::Error::other)?;
    let dir = marker_directory(path);
    fs::create_dir_all(dir)?;
    verify_marker_directory(dir)?;
    let (temp, mut file) = create_temporary_marker(dir, path)?;
    let written = (|| {
        ensure_plain_file(&file)?;
        file.write_all(&bytes)?;
        file.sync_all()
    })();
    drop(file);
    let result = written.and_then(|()| {
        verify_plain_or_missing(path)?;
        fs::rename(&temp, path)
    });
    if result.is_err() {
        let _ = fs::remove_file(&temp);
    }
    result
}

fn remove_marker_file(path: &Path) {
    match verify_marker_directory(marker_directory(path)) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return,
        Err(error) => {
            diagnostics::file_failure("power.marker_remove_failed", path, &error);
            return;
        }
    }
    match fs::remove_file(path) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => diagnostics::file_failure("power.marker_remove_failed", path, &error),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    #[derive(Default)]
    struct State {
        active: PlanId,
        plans: Vec<PlanId>,
        keep: Option<KeepAwake>,
        set_calls: Vec<PlanId>,
        keep_calls: u32,
        fail_set: bool,
        fail_active: bool,
        fail_plans: bool,
        fail_keep: bool,
    }

    #[derive(Default)]
    struct Fake(RefCell<State>);

    impl Fake {
        fn with(active: PlanId, plans: &[PlanId]) -> Self {
            Self(RefCell::new(State {
                active,
                plans: plans.to_vec(),
                ..State::default()
            }))
        }
        fn state(&self) -> std::cell::RefMut<'_, State> {
            self.0.borrow_mut()
        }
    }

    impl PowerBackend for Fake {
        fn active(&self) -> Result<PlanId, u32> {
            let state = self.state();
            if state.fail_active {
                Err(5)
            } else {
                Ok(state.active)
            }
        }
        fn set_active(&self, plan: PlanId) -> Result<(), u32> {
            let mut state = self.state();
            state.set_calls.push(plan);
            if state.fail_set {
                return Err(5);
            }
            state.active = plan;
            Ok(())
        }
        fn plans(&self) -> Result<Vec<PlanId>, u32> {
            let state = self.state();
            if state.fail_plans {
                Err(5)
            } else {
                Ok(state.plans.clone())
            }
        }
        fn set_keep_awake(&self, keep: Option<KeepAwake>) -> Result<(), u32> {
            let mut state = self.state();
            state.keep_calls += 1;
            if state.fail_keep {
                return Err(5);
            }
            state.keep = keep;
            Ok(())
        }
    }

    struct Scratch(PathBuf);
    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    /// Each test passes a unique label, so parallel tests never share a directory.
    fn scratch(label: &str) -> Scratch {
        let root =
            std::env::temp_dir().join(format!("goodgood-power-{label}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        // The machine's temp folder may grant another account access; give the
        // scratch folder the current user's private folder ACL instead.
        let user = current_user_sid().unwrap();
        set_directory_dacl(
            &root,
            &format!("D:P(A;;GA;;;SY)(A;;GA;;;BA)(A;;GA;;;{user})"),
        );
        Scratch(root)
    }

    fn plan(n: u32) -> PlanId {
        GUID {
            data1: n,
            data2: 0,
            data3: 0,
            data4: [0; 8],
        }
    }
    fn want(id: &str, plan: Option<PlanId>, keep: Option<KeepAwake>) -> Wanted {
        Wanted {
            id: id.to_string(),
            plan,
            keep,
        }
    }
    fn marker_path(dir: &Scratch) -> PathBuf {
        dir.0.join(MARKER_FILE)
    }

    #[test]
    fn guid_text_round_trips_and_rejects_bad_text() {
        let guid = GUID {
            data1: 0x381b4222,
            data2: 0xf694,
            data3: 0x41f0,
            data4: [0x96, 0x85, 0xff, 0x5b, 0xb2, 0x60, 0xdf, 0x2e],
        };
        let text = format_guid(&guid);
        assert_eq!(text, "381b4222-f694-41f0-9685-ff5bb260df2e");
        assert_eq!(parse_guid(&text), Some(guid));
        assert_eq!(parse_guid(&text.to_uppercase()), Some(guid));
        assert_eq!(parse_guid("381b4222f694-41f0-9685-ff5bb260df2e"), None);
        assert_eq!(parse_guid("381b4222-f694-41f0-9685-ff5bb260df2g"), None);
        assert_eq!(parse_guid(""), None);
        assert_eq!(parse_guid(&format!("{text}0")), None);
    }

    #[test]
    fn keep_awake_orders_display_above_system() {
        let keeps = [Some(KeepAwake::System), Some(KeepAwake::Display), None];
        assert_eq!(
            keeps.iter().filter_map(|k| *k).max(),
            Some(KeepAwake::Display)
        );
    }

    #[test]
    fn manual_keep_awake_combines_with_rule_requests() {
        let dir = scratch("manual-keep");
        let fake = Fake::with(plan(1), &[plan(1), plan(2)]);
        let mut arbiter = PowerArbiter::new(marker_path(&dir));
        // Manual alone asks Windows and releases cleanly, leaving the plan alone.
        arbiter
            .set_manual_keep_awake(&fake, Some(KeepAwake::System))
            .unwrap();
        assert_eq!(fake.state().keep, Some(KeepAwake::System));
        assert!(fake.state().set_calls.is_empty());
        arbiter.set_manual_keep_awake(&fake, None).unwrap();
        assert_eq!(fake.state().keep, None);

        // A rule asking for the display keeps the display request even when the
        // manual timer asks for system only; releasing the timer keeps it too.
        let t0 = Instant::now();
        arbiter.observe(&fake, t0, &[want("a", None, Some(KeepAwake::Display))]);
        assert_eq!(fake.state().keep, Some(KeepAwake::Display));
        arbiter
            .set_manual_keep_awake(&fake, Some(KeepAwake::System))
            .unwrap();
        assert_eq!(fake.state().keep, Some(KeepAwake::Display));
        arbiter.set_manual_keep_awake(&fake, None).unwrap();
        assert_eq!(fake.state().keep, Some(KeepAwake::Display));

        // Without a rule, the manual display request remains stronger.
        arbiter.retire(&fake, &HashSet::new(), t0);
        assert_eq!(fake.state().keep, None);
        arbiter
            .set_manual_keep_awake(&fake, Some(KeepAwake::Display))
            .unwrap();
        assert_eq!(fake.state().keep, Some(KeepAwake::Display));
        arbiter.set_manual_keep_awake(&fake, None).unwrap();
        assert_eq!(fake.state().keep, None);
    }

    #[test]
    fn stacked_rules_follow_the_most_recent_start() {
        let (base, x, y) = (plan(1), plan(2), plan(3));
        let dir = scratch("lifo");
        let fake = Fake::with(base, &[base, x, y]);
        let mut arbiter = PowerArbiter::new(marker_path(&dir));
        let t0 = Instant::now();
        arbiter.observe(&fake, t0, &[want("a", Some(x), None)]);
        assert_eq!(fake.state().active, x);
        arbiter.observe(
            &fake,
            t0,
            &[want("a", Some(x), None), want("b", Some(y), None)],
        );
        assert_eq!(fake.state().active, y);
        // b ends (seen only once more than the grace allows): a's plan returns.
        arbiter.observe(
            &fake,
            t0 + Duration::from_secs(5),
            &[want("a", Some(x), None)],
        );
        arbiter.observe(
            &fake,
            t0 + Duration::from_secs(6),
            &[want("a", Some(x), None)],
        );
        assert_eq!(fake.state().active, x);
        arbiter.observe(&fake, t0 + Duration::from_secs(7), &[]);
        arbiter.observe(&fake, t0 + Duration::from_secs(9), &[]);
        assert_eq!(fake.state().active, base);
        assert!(!marker_path(&dir).exists());
    }

    #[test]
    fn one_missed_sample_or_a_short_gap_keeps_the_plan() {
        let (base, x) = (plan(1), plan(2));
        let dir = scratch("gap");
        let fake = Fake::with(base, &[base, x]);
        let mut arbiter = PowerArbiter::new(marker_path(&dir));
        let t0 = Instant::now();
        arbiter.observe(&fake, t0, &[want("a", Some(x), None)]);
        arbiter.observe(&fake, t0 + Duration::from_secs(1), &[]);
        arbiter.observe(&fake, t0 + Duration::from_secs(2), &[]);
        assert_eq!(fake.state().active, x, "two rounds but under 3 s");
        arbiter.observe(
            &fake,
            t0 + Duration::from_secs(3),
            &[want("a", Some(x), None)],
        );
        arbiter.observe(&fake, t0 + Duration::from_secs(4), &[]);
        assert_eq!(fake.state().active, x, "seen again resets the count");
        arbiter.observe(&fake, t0 + Duration::from_secs(5), &[]);
        arbiter.observe(&fake, t0 + Duration::from_secs(9), &[]);
        assert_eq!(fake.state().active, base);
    }

    #[test]
    fn user_choice_is_kept_and_not_restored() {
        let (base, x, z) = (plan(1), plan(2), plan(4));
        let dir = scratch("user");
        let fake = Fake::with(base, &[base, x, z]);
        let mut arbiter = PowerArbiter::new(marker_path(&dir));
        let t0 = Instant::now();
        arbiter.observe(&fake, t0, &[want("a", Some(x), None)]);
        fake.state().active = z; // the user picks another plan
        arbiter.observe(
            &fake,
            t0 + Duration::from_secs(1),
            &[want("a", Some(x), None)],
        );
        assert!(!marker_path(&dir).exists());
        let calls = fake.state().set_calls.len();
        arbiter.observe(
            &fake,
            t0 + Duration::from_secs(2),
            &[want("a", Some(x), None)],
        );
        assert_eq!(
            fake.state().set_calls.len(),
            calls,
            "no switch after a user change"
        );
        arbiter.observe(&fake, t0 + Duration::from_secs(9), &[]);
        arbiter.observe(&fake, t0 + Duration::from_secs(9), &[]);
        assert_eq!(fake.state().active, z, "the episode ends without a restore");
        assert_eq!(fake.state().set_calls.len(), calls);
    }

    #[test]
    fn unwritable_marker_blocks_the_switch() {
        let (base, x) = (plan(1), plan(2));
        let dir = scratch("unwritable");
        // A regular file where the marker's parent directory should be.
        let blocker = dir.0.join("blocker");
        fs::write(&blocker, b"x").unwrap();
        let fake = Fake::with(base, &[base, x]);
        let mut arbiter = PowerArbiter::new(blocker.join(MARKER_FILE));
        arbiter.observe(&fake, Instant::now(), &[want("a", Some(x), None)]);
        assert!(fake.state().set_calls.is_empty());
        assert_eq!(fake.state().active, base);
        assert!(arbiter.failures() >= 1);
    }

    #[test]
    fn failed_switch_keeps_the_previous_plan_in_the_marker() {
        let (base, x) = (plan(1), plan(2));
        let dir = scratch("switchfail");
        let fake = Fake::with(base, &[base, x]);
        fake.state().fail_set = true;
        let mut arbiter = PowerArbiter::new(marker_path(&dir));
        arbiter.observe(&fake, Instant::now(), &[want("a", Some(x), None)]);
        assert_eq!(fake.state().active, base);
        let (_, applied) = parse_marker(&fs::read(marker_path(&dir)).unwrap()).unwrap();
        assert_eq!(applied, base);
    }

    #[test]
    fn plan_missing_from_the_list_is_not_switched() {
        let (base, x) = (plan(1), plan(2));
        let dir = scratch("missing");
        let fake = Fake::with(base, &[base]);
        let mut arbiter = PowerArbiter::new(marker_path(&dir));
        arbiter.observe(&fake, Instant::now(), &[want("a", Some(x), None)]);
        assert!(fake.state().set_calls.is_empty());
    }

    #[test]
    fn keep_awake_is_the_strongest_active_request() {
        let (base, x) = (plan(1), plan(2));
        let dir = scratch("keep");
        let fake = Fake::with(base, &[base, x]);
        let mut arbiter = PowerArbiter::new(marker_path(&dir));
        let t0 = Instant::now();
        arbiter.observe(
            &fake,
            t0,
            &[
                want("a", None, Some(KeepAwake::System)),
                want("b", None, Some(KeepAwake::Display)),
            ],
        );
        assert_eq!(fake.state().keep, Some(KeepAwake::Display));
        // b drops after the same grace as a plan: two unseen rounds, 3 s or more.
        arbiter.observe(
            &fake,
            t0 + Duration::from_secs(9),
            &[want("a", None, Some(KeepAwake::System))],
        );
        arbiter.observe(
            &fake,
            t0 + Duration::from_secs(9),
            &[want("a", None, Some(KeepAwake::System))],
        );
        assert_eq!(fake.state().keep, Some(KeepAwake::System));
        let calls = fake.state().keep_calls;
        arbiter.observe(&fake, t0, &[want("a", None, Some(KeepAwake::System))]);
        assert_eq!(
            fake.state().keep_calls,
            calls,
            "unchanged request is not re-sent"
        );
        assert!(
            fake.state().set_calls.is_empty(),
            "keep-awake alone never changes the plan"
        );
    }

    #[test]
    fn retiring_a_disabled_rule_restores_at_once() {
        let (base, x) = (plan(1), plan(2));
        let dir = scratch("retire");
        let fake = Fake::with(base, &[base, x]);
        let mut arbiter = PowerArbiter::new(marker_path(&dir));
        arbiter.observe(&fake, Instant::now(), &[want("a", Some(x), None)]);
        assert_eq!(fake.state().active, x);
        arbiter.retire(&fake, &HashSet::new(), Instant::now());
        assert_eq!(fake.state().active, base);
    }

    #[test]
    fn release_restores_once_and_stops_managing() {
        let (base, x) = (plan(1), plan(2));
        let dir = scratch("release");
        let fake = Fake::with(base, &[base, x]);
        let mut arbiter = PowerArbiter::new(marker_path(&dir));
        arbiter.observe(&fake, Instant::now(), &[want("a", Some(x), None)]);
        arbiter.release(&fake);
        assert_eq!(fake.state().active, base);
        assert!(!marker_path(&dir).exists());
        let calls = fake.state().set_calls.len();
        arbiter.release(&fake);
        arbiter.observe(&fake, Instant::now(), &[want("a", Some(x), None)]);
        assert_eq!(fake.state().set_calls.len(), calls);
    }

    #[test]
    fn failed_restore_keeps_the_marker_for_a_retry() {
        let (base, x) = (plan(1), plan(2));
        let dir = scratch("restorefail");
        let fake = Fake::with(base, &[base, x]);
        let mut arbiter = PowerArbiter::new(marker_path(&dir));
        let t0 = Instant::now();
        arbiter.observe(&fake, t0, &[want("a", Some(x), None)]);
        fake.state().fail_set = true;
        arbiter.observe(&fake, t0 + Duration::from_secs(9), &[]);
        arbiter.observe(&fake, t0 + Duration::from_secs(9), &[]);
        assert_eq!(fake.state().active, x);
        assert!(marker_path(&dir).exists());
        fake.state().fail_set = false;
        arbiter.observe(&fake, t0 + Duration::from_secs(10), &[]);
        assert_eq!(fake.state().active, base);
        assert!(!marker_path(&dir).exists());
    }

    #[test]
    fn recovery_does_nothing_without_a_marker() {
        let dir = scratch("recover-none");
        let fake = Fake::with(plan(2), &[plan(1), plan(2)]);
        recover(&marker_path(&dir), &fake);
        assert_eq!(fake.state().active, plan(2));
        assert!(fake.state().set_calls.is_empty());
        assert!(!marker_path(&dir).exists());
    }

    #[test]
    fn recovery_restores_when_the_applied_plan_is_still_active() {
        let (base, x) = (plan(1), plan(2));
        let dir = scratch("recover-restore");
        write_marker(&marker_path(&dir), base, x).unwrap();
        let fake = Fake::with(x, &[base, x]);
        recover(&marker_path(&dir), &fake);
        assert_eq!(fake.state().active, base);
        assert!(!marker_path(&dir).exists());
    }

    #[test]
    fn recovery_leaves_a_plan_the_user_changed() {
        let (base, x, z) = (plan(1), plan(2), plan(4));
        let dir = scratch("recover-user");
        write_marker(&marker_path(&dir), base, x).unwrap();
        let fake = Fake::with(z, &[base, x, z]);
        recover(&marker_path(&dir), &fake);
        assert_eq!(fake.state().active, z);
        assert!(!marker_path(&dir).exists());
    }

    #[test]
    fn recovery_leaves_the_plan_alone_when_baseline_is_gone() {
        let (base, x) = (plan(1), plan(2));
        let dir = scratch("recover-gone");
        write_marker(&marker_path(&dir), base, x).unwrap();
        let fake = Fake::with(x, &[x]);
        recover(&marker_path(&dir), &fake);
        assert_eq!(fake.state().active, x);
        assert!(fake.state().set_calls.is_empty());
        assert!(!marker_path(&dir).exists());
    }

    #[test]
    fn recovery_discards_a_corrupt_marker_without_touching_the_plan() {
        let (base, x) = (plan(1), plan(2));
        let dir = scratch("recover-corrupt");
        fs::write(marker_path(&dir), b"{\"version\":1,\"baseline\":\"nope\"").unwrap();
        let fake = Fake::with(x, &[base, x]);
        recover(&marker_path(&dir), &fake);
        assert_eq!(fake.state().active, x);
        assert!(fake.state().set_calls.is_empty());
        assert!(!marker_path(&dir).exists());
    }

    #[test]
    fn recovery_keeps_the_marker_when_the_state_cannot_be_read() {
        let (base, x) = (plan(1), plan(2));
        let dir = scratch("recover-unknown");
        write_marker(&marker_path(&dir), base, x).unwrap();
        let fake = Fake::with(x, &[base, x]);
        fake.state().fail_active = true;
        recover(&marker_path(&dir), &fake);
        assert!(fake.state().set_calls.is_empty());
        assert!(marker_path(&dir).exists());
    }

    #[test]
    fn recovery_keeps_the_marker_when_the_marker_is_unreadable() {
        let dir = scratch("recover-unreadable");
        // A directory at the marker path cannot be read as a file.
        let path = marker_path(&dir);
        fs::create_dir_all(&path).unwrap();
        let fake = Fake::with(plan(1), &[plan(1)]);
        recover(&path, &fake);
        assert!(fake.state().set_calls.is_empty());
        assert!(path.exists());
    }

    #[test]
    fn a_failed_recovery_keeps_the_baseline_for_the_next_switch() {
        let (base, x, z) = (plan(1), plan(2), plan(4));
        let dir = scratch("recover-resume");
        write_marker(&marker_path(&dir), base, x).unwrap();
        // Restoring the baseline fails at this start; the machine stays on x.
        let fake = Fake::with(x, &[base, x, z]);
        fake.state().fail_set = true;
        let recovery = recover(&marker_path(&dir), &fake);
        assert_eq!(
            recovery,
            Recovery::Pending {
                baseline: base,
                applied: x
            }
        );
        assert!(marker_path(&dir).exists());
        let mut arbiter = PowerArbiter::new(marker_path(&dir));
        arbiter.resume(recovery);
        fake.state().fail_set = false;
        // A rule wants z: the switch keeps the old baseline in the marker, not x.
        let t0 = Instant::now();
        arbiter.observe(&fake, t0, &[want("a", Some(z), None)]);
        assert_eq!(fake.state().active, z);
        let (marked, applied) = parse_marker(&fs::read(marker_path(&dir)).unwrap()).unwrap();
        assert_eq!((marked, applied), (base, z));
        // The rule ends: the original baseline comes back, not x.
        arbiter.observe(&fake, t0 + Duration::from_secs(9), &[]);
        arbiter.observe(&fake, t0 + Duration::from_secs(9), &[]);
        assert_eq!(fake.state().active, base);
        assert!(!marker_path(&dir).exists());
    }

    #[test]
    fn a_failed_recovery_restores_the_baseline_when_the_session_ends() {
        let (base, x) = (plan(1), plan(2));
        let dir = scratch("recover-quit");
        write_marker(&marker_path(&dir), base, x).unwrap();
        // The plan list cannot be read at this start, so recovery leaves the marker.
        let fake = Fake::with(x, &[base, x]);
        fake.state().fail_plans = true;
        let recovery = recover(&marker_path(&dir), &fake);
        assert!(matches!(recovery, Recovery::Pending { .. }));
        let mut arbiter = PowerArbiter::new(marker_path(&dir));
        arbiter.resume(recovery);
        fake.state().fail_plans = false;
        arbiter.release(&fake);
        assert_eq!(fake.state().active, base);
        assert!(!marker_path(&dir).exists());
    }

    #[test]
    fn an_unreadable_marker_blocks_new_switches_until_the_next_start() {
        let (base, x) = (plan(1), plan(2));
        let dir = scratch("recover-blocked");
        let path = marker_path(&dir);
        // A directory at the marker path cannot be read as a file.
        fs::create_dir_all(&path).unwrap();
        let fake = Fake::with(base, &[base, x]);
        let recovery = recover(&path, &fake);
        assert_eq!(recovery, Recovery::Unknown);
        let mut arbiter = PowerArbiter::new(path.clone());
        arbiter.resume(recovery);
        arbiter.observe(&fake, Instant::now(), &[want("a", Some(x), None)]);
        assert!(fake.state().set_calls.is_empty());
        assert_eq!(fake.state().active, base);
        assert!(path.is_dir(), "the unreadable marker is left alone");
    }

    #[test]
    fn a_refused_switch_is_retried_with_a_growing_delay() {
        let (base, x) = (plan(1), plan(2));
        let dir = scratch("refusal-backoff");
        let fake = Fake::with(base, &[base, x]);
        fake.state().fail_set = true;
        let mut arbiter = PowerArbiter::new(marker_path(&dir));
        let t0 = Instant::now();
        // One sample a second for ten minutes while the policy refuses every switch.
        for second in 0..600 {
            arbiter.observe(
                &fake,
                t0 + Duration::from_secs(second),
                &[want("a", Some(x), None)],
            );
        }
        // Each attempt writes the marker twice; attempts are spaced 5, 10, 20... s.
        let attempts = fake.state().set_calls.len();
        assert!(attempts <= 10, "{attempts} switch attempts in 600 rounds");
        assert!(attempts >= 2, "the switch is still retried: {attempts}");
        assert_eq!(fake.state().active, base);
        // When the policy lifts, the switch goes through at the next allowed time.
        fake.state().fail_set = false;
        arbiter.observe(
            &fake,
            t0 + Duration::from_secs(700),
            &[want("a", Some(x), None)],
        );
        assert_eq!(fake.state().active, x);
    }

    #[test]
    fn a_refused_switch_shows_as_failed_until_it_succeeds() {
        let (base, x) = (plan(1), plan(2));
        let dir = scratch("state-failed");
        let fake = Fake::with(base, &[base, x]);
        fake.state().fail_set = true;
        let mut arbiter = PowerArbiter::new(marker_path(&dir));
        let t0 = Instant::now();
        arbiter.observe(&fake, t0, &[want("a", Some(x), None)]);
        assert_eq!(arbiter.state_of("a"), Some(PowerState::Failed));
        fake.state().fail_set = false;
        arbiter.observe(
            &fake,
            t0 + Duration::from_secs(60),
            &[want("a", Some(x), None)],
        );
        assert_eq!(arbiter.state_of("a"), Some(PowerState::Applied));
    }

    #[test]
    fn a_failed_keep_awake_call_shows_as_failed_until_it_succeeds() {
        let dir = scratch("state-keep");
        let fake = Fake::with(plan(1), &[plan(1)]);
        fake.state().fail_keep = true;
        let mut arbiter = PowerArbiter::new(marker_path(&dir));
        let t0 = Instant::now();
        arbiter.observe(&fake, t0, &[want("k", None, Some(KeepAwake::System))]);
        assert_eq!(arbiter.state_of("k"), Some(PowerState::Failed));
        fake.state().fail_keep = false;
        arbiter.observe(&fake, t0, &[want("k", None, Some(KeepAwake::System))]);
        assert_eq!(arbiter.state_of("k"), Some(PowerState::KeepAwakeOnly));
    }

    #[test]
    fn rule_states_follow_the_plan_in_effect_and_the_user() {
        let (base, x, z) = (plan(1), plan(2), plan(4));
        let dir = scratch("states");
        let fake = Fake::with(base, &[base, x, z]);
        let mut arbiter = PowerArbiter::new(marker_path(&dir));
        let t0 = Instant::now();
        arbiter.observe(
            &fake,
            t0,
            &[
                want("a", Some(x), Some(KeepAwake::System)),
                want("k", None, Some(KeepAwake::Display)),
            ],
        );
        assert_eq!(arbiter.state_of("a"), Some(PowerState::Applied));
        assert_eq!(arbiter.state_of("k"), Some(PowerState::KeepAwakeOnly));
        assert_eq!(arbiter.state_of("missing"), None);
        // A later rule's plan takes over; the earlier rule is superseded.
        arbiter.observe(
            &fake,
            t0 + Duration::from_secs(1),
            &[want("a", Some(x), None), want("b", Some(z), None)],
        );
        assert_eq!(arbiter.state_of("a"), Some(PowerState::Superseded));
        assert_eq!(arbiter.state_of("b"), Some(PowerState::Applied));
        // The user picks another plan: management stops and says so.
        fake.state().active = base;
        arbiter.observe(
            &fake,
            t0 + Duration::from_secs(2),
            &[want("a", Some(x), None), want("b", Some(z), None)],
        );
        assert_eq!(arbiter.state_of("b"), Some(PowerState::UserChanged));
    }

    #[test]
    fn marker_holds_guids_only() {
        let dir = scratch("marker-body");
        write_marker(&marker_path(&dir), plan(1), plan(2)).unwrap();
        let text = fs::read_to_string(marker_path(&dir)).unwrap();
        let value: serde_json::Value = serde_json::from_str(&text).unwrap();
        let keys: HashSet<&str> = value
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();
        assert_eq!(
            keys,
            HashSet::from(["version", "baseline", "applied", "pid", "writtenAtMs"])
        );
    }

    fn set_directory_dacl(dir: &Path, sddl: &str) {
        use std::os::windows::fs::OpenOptionsExt as _;
        use std::os::windows::io::AsRawHandle as _;
        use windows::Win32::Security::Authorization::{
            ConvertStringSecurityDescriptorToSecurityDescriptorW, SetSecurityInfo,
        };
        use windows::Win32::Security::{
            GetSecurityDescriptorDacl, PROTECTED_DACL_SECURITY_INFORMATION,
        };

        let file = OpenOptions::new()
            .access_mode(0x0004_0000 | 0x0002_0000)
            .custom_flags((FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT).0)
            .open(dir)
            .unwrap();
        let mut descriptor = PSECURITY_DESCRIPTOR::default();
        let text = crate::util::wide(sddl);
        unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                windows::core::PCWSTR(text.as_ptr()),
                1,
                &mut descriptor,
                None,
            )
        }
        .unwrap();
        let (mut present, mut defaulted) = (false.into(), false.into());
        let mut dacl = std::ptr::null_mut();
        unsafe { GetSecurityDescriptorDacl(descriptor, &mut present, &mut dacl, &mut defaulted) }
            .unwrap();
        unsafe {
            SetSecurityInfo(
                HANDLE(file.as_raw_handle()),
                SE_FILE_OBJECT,
                DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION,
                None,
                None,
                Some(dacl),
                None,
            )
        }
        .ok()
        .unwrap();
        unsafe {
            let _ = LocalFree(Some(HLOCAL(descriptor.0)));
        }
    }

    fn make_junction(link: &Path, target: &Path) {
        use std::os::windows::io::AsRawHandle as _;
        use windows::Win32::System::IO::DeviceIoControl;

        let substitute: Vec<u16> = format!(r"\??\{}", target.display())
            .encode_utf16()
            .collect();
        let length = (substitute.len() * 2) as u16;
        let mut data = 0xa000_0003u32.to_le_bytes().to_vec();
        for value in [length + 12, 0, 0, length, length + 2, 0] {
            data.extend_from_slice(&value.to_le_bytes());
        }
        for value in substitute.into_iter().chain([0, 0]) {
            data.extend_from_slice(&value.to_le_bytes());
        }
        let file = OpenOptions::new()
            .access_mode(0x100)
            .custom_flags(0x0220_0000)
            .open(link)
            .unwrap();
        let mut returned = 0;
        unsafe {
            DeviceIoControl(
                HANDLE(file.as_raw_handle()),
                0x0009_00a4,
                Some(data.as_ptr().cast()),
                data.len() as u32,
                None,
                0,
                Some(&mut returned),
                None,
            )
        }
        .unwrap();
    }

    #[test]
    fn marker_directory_that_is_a_junction_is_rejected() {
        let root = scratch("junction");
        let target = root.0.join("target");
        fs::create_dir(&target).unwrap();
        let link = root.0.join("link");
        fs::create_dir(&link).unwrap();
        make_junction(&link, &target);
        let path = link.join(MARKER_FILE);
        assert!(write_marker(&path, plan(1), plan(2)).is_err());
        assert!(!target.join(MARKER_FILE).exists());
        // Recovery refuses the junction as well instead of following it.
        write_marker(&target.join(MARKER_FILE), plan(1), plan(2)).unwrap();
        let fake = Fake::with(plan(2), &[plan(1), plan(2)]);
        assert_eq!(recover(&path, &fake), Recovery::Unknown);
        assert!(fake.state().set_calls.is_empty());
        assert!(target.join(MARKER_FILE).exists());
    }

    #[test]
    fn marker_directory_writable_by_others_is_rejected() {
        let dir = scratch("acl");
        set_directory_dacl(&dir.0, "D:P(A;;GA;;;SY)(A;;GA;;;BA)(A;;GA;;;WD)");
        let path = marker_path(&dir);
        assert!(write_marker(&path, plan(1), plan(2)).is_err());
        assert!(!path.exists());
        let fake = Fake::with(plan(2), &[plan(1), plan(2)]);
        assert_eq!(recover(&path, &fake), Recovery::Unknown);
    }

    #[test]
    fn marker_write_does_not_follow_a_planted_temporary_link() {
        let dir = scratch("temp-link");
        let path = marker_path(&dir);
        let victim = dir.0.join("victim");
        fs::write(&victim, b"victim").unwrap();
        let legacy = path.with_extension("json.tmp");
        fs::hard_link(&victim, &legacy).unwrap();
        write_marker(&path, plan(1), plan(2)).unwrap();
        assert_eq!(fs::read(&victim).unwrap(), b"victim");
        let mut names: Vec<_> = fs::read_dir(&dir.0)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        assert_eq!(
            names,
            [
                "power-rules-guard.json",
                "power-rules-guard.json.tmp",
                "victim"
            ]
        );
    }

    #[test]
    fn recovery_does_not_read_a_linked_marker() {
        let (base, x) = (plan(1), plan(2));
        let dir = scratch("linked-marker");
        let path = marker_path(&dir);
        let victim = dir.0.join("victim");
        write_marker(&victim, base, x).unwrap();
        fs::hard_link(&victim, &path).unwrap();
        let fake = Fake::with(x, &[base, x]);
        assert_eq!(recover(&path, &fake), Recovery::Unknown);
        assert!(fake.state().set_calls.is_empty());
        assert!(path.exists());
        assert!(victim.exists());
    }

    /// Changes the real active plan for a moment; run by hand only.
    /// It switches to a temporary copy of the active plan, restores the original and deletes the copy.
    #[test]
    #[ignore = "changes the machine's active power plan briefly; run by hand only"]
    fn real_switch_to_a_temporary_copy() {
        use windows::Win32::System::Power::PowerDeleteScheme;
        use windows::Win32::System::Power::PowerDuplicateScheme;

        struct Restore {
            original: PlanId,
            copy: Option<PlanId>,
        }
        impl Drop for Restore {
            fn drop(&mut self) {
                let status = Windows.set_active(self.original);
                eprintln!(
                    "restore original={} status={status:?}",
                    format_guid(&self.original)
                );
                if let Some(copy) = self.copy {
                    let status = unsafe { PowerDeleteScheme(None, &copy) };
                    eprintln!("delete copy status={}", status.0);
                }
                if Windows.active().ok() != Some(self.original) {
                    eprintln!(
                        "RESTORE FAILED: run powercfg /setactive {} (and powercfg /delete {})",
                        format_guid(&self.original),
                        self.copy.map(|c| format_guid(&c)).unwrap_or_default()
                    );
                }
            }
        }

        let original = Windows.active().expect("active plan");
        eprintln!("start active={}", format_guid(&original));
        let before = Windows.plans().expect("plans");
        eprintln!("plans before={}", before.len());

        let mut copy_out: *mut GUID = std::ptr::null_mut();
        let status = unsafe { PowerDuplicateScheme(None, &original, &mut copy_out) };
        eprintln!("duplicate status={}", status.0);
        assert_eq!(
            status.0, 0,
            "duplicating a plan needs no elevation on this machine"
        );
        let copy = unsafe { *copy_out };
        unsafe { LocalFree(Some(HLOCAL(copy_out.cast()))) };
        let mut guard = Restore {
            original,
            copy: Some(copy),
        };

        let switched = Windows.set_active(copy);
        eprintln!("switch to copy={:?}", switched);
        assert!(switched.is_ok());
        assert_eq!(Windows.active().ok(), Some(copy));
        let back = Windows.set_active(original);
        eprintln!("switch back={:?}", back);
        assert!(back.is_ok());
        assert_eq!(Windows.active().ok(), Some(original));
        guard.copy = None;
        let status = unsafe { PowerDeleteScheme(None, &copy) };
        eprintln!("delete copy status={}", status.0);
        drop(guard);
        let after = Windows.plans().expect("plans after");
        eprintln!(
            "plans after={} active_same={}",
            after.len(),
            Windows.active().ok() == Some(original)
        );
    }

    /// Sets this thread's keep-awake request briefly and releases it.
    #[test]
    #[ignore = "briefly sets this test thread's execution state; run by hand only"]
    fn real_keep_awake_round_trip() {
        let previous = Windows.set_keep_awake(Some(KeepAwake::System));
        eprintln!("set system={previous:?}");
        assert!(previous.is_ok());
        let released = Windows.set_keep_awake(None);
        eprintln!("release={released:?}");
        assert!(released.is_ok());
    }
}
