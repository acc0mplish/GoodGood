//! Which settings an approved item changes, worked out before anything is
//! written: a dry run shows exactly what applying would do.

use std::collections::{HashMap, HashSet};
use std::net::IpAddr;

use serde::Serialize;

use super::targets::{self, Kind, Target};
use super::{Change, Error, ServiceSetting, Setting, Start, System};
use crate::audit::{Domain, FactValue, Finding, Grade, Report, Status, catalog};

/// The services W-18 and PC-05 may turn off: those the guide lists without a
/// condition, less the two that connect the machine or let it be managed from
/// outside (WZCSVC, wireless configuration, and RemoteRegistry, which is W-44).
pub const SERVICE_ALLOWLIST: [&str; 12] = [
    "Alerter",
    "Browser",
    "ClipSrv",
    "ERSvc",
    "ImapiService",
    "Irmon",
    "Messenger",
    "mnmsrvc",
    "simptcp",
    "upnphost",
    "WerSvc",
    "WmdmPmSN",
];

const DAY: u32 = 86_400;
/// `TIMEQ_FOREVER`.
const LOCKED_FOREVER: u32 = u32::MAX;
const LEAST_LOG_BYTES: u32 = 10_240 * 1024;
const CRASH_ON_AUDIT_FAIL: &str = "lsa.crashOnAuditFail";
/// The first build (Windows Server 2025, Windows 11 24H2) on which the "Access
/// Rights" audit subcategory is assumed to be there.
const ACCESS_RIGHTS_BUILD: u32 = 26_100;
const ERROR_ARITHMETIC_OVERFLOW: u32 = 534;

/// What was approved.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Selection {
    /// Every vulnerable item of the automatic grade.
    pub automatic: bool,
    /// Items approved by number.
    pub items: Vec<String>,
    pub parameters: Parameters,
}

/// What a program cannot decide for an item.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Parameters {
    /// W-41.
    pub time_server: Option<String>,
    /// W-57.
    pub notice_title: Option<String>,
    pub notice_text: Option<String>,
    /// W-18 and PC-05: the services to turn off.
    pub services: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Plan {
    /// In the order they are to be applied.
    pub steps: Vec<Step>,
    pub skipped: Vec<Skipped>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Step {
    pub item: &'static str,
    pub edits: Vec<Edit>,
    pub effect: Effect,
    /// When this step fails, the steps after it that name it are not run.
    pub after: Option<&'static str>,
}

/// One change with the value it replaces.
///
/// `before` is always what is there, even where it must not come back: applying
/// compares it with the present value. That CrashOnAuditFail 2 is restored as 0
/// is for undoing to see to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Edit {
    pub change: Change,
    pub before: Setting,
}

/// When a change takes effect.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Effect {
    Now,
    NextSignIn,
    Restart,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Skipped {
    pub item: String,
    pub reason: Skip,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<Error>,
}

/// Why an approved item is left alone (`audit.skip.<name>`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Skip {
    /// The check did not find it vulnerable or could not judge it, when it
    /// was not chosen by number.
    NotVulnerable,
    /// No remedy is made by a program for this item.
    GuidanceOnly,
    /// Group policy sets the value: writing the local one would change nothing.
    PolicyManaged,
    /// Unsafe while another item (W-50) is left as it is: approve that too.
    NeedsItem,
    /// Safe only once Windows has restarted after another item (W-50).
    NeedsRestart,
    /// A longest password age would lock out accounts at once, as their
    /// passwords are older: only that value is left.
    PasswordsWouldExpire,
    UnknownItem,
    /// The domain decides its settings, or may: its administrator does it.
    DomainMember,
    DomainController,
    DomainUnknown,
    Cluster,
    NeedsParameter,
    /// A service that is not on the list of those that may be turned off.
    ServiceNotAllowed,
    /// The present values could not be read, so they could not be saved.
    Unreadable,
    /// Nothing is left to change.
    AlreadySet,
}

/// The items with `Effect::Restart` in some plan.
pub(super) fn takes_restart(item: &str) -> bool {
    ["W-41", "W-50", "W-54"].contains(&item)
}

impl Plan {
    /// SHA-256 of everything the steps would do, from which value to which:
    /// what was shown to a person is what is applied, or nothing is. Empty,
    /// and so equal to no hash, should it fail.
    pub fn digest(&self) -> String {
        let steps: Vec<_> = self
            .steps
            .iter()
            .map(|step| {
                let edits: Vec<_> = step
                    .edits
                    .iter()
                    .map(|edit| (edit.change.target.id, &edit.before, &edit.change.setting))
                    .collect();
                (step.item, step.effect, edits)
            })
            .collect();
        let text = serde_json::to_vec(&steps).expect("plain data");
        super::policy::sha256(&text).unwrap_or_default()
    }
}

/// Reads the present values and works out the steps. Changes nothing.
pub fn plan(report: &Report, selection: &Selection, system: &dyn System) -> Plan {
    let mut planner = Planner {
        report,
        parameters: &selection.parameters,
        system,
        requested: requested(report, selection),
        planned: HashMap::new(),
        unreadable: HashSet::new(),
        cluster: None,
        steps: Vec::new(),
        skipped: Vec::new(),
    };
    for id in planner.requested.clone() {
        planner.item(&id);
    }
    Plan {
        steps: planner.steps,
        skipped: planner.skipped,
    }
}

/// The approved numbers, once each, in the order they are to be applied: the
/// three that depend on each other first (a longer audit trail must not meet
/// "shut down when auditing fails", nor a log too small for it), the rest as
/// the catalog lists them.
fn requested(report: &Report, selection: &Selection) -> Vec<String> {
    let automatic = report.findings.iter().filter(|finding| {
        selection.automatic
            && finding.status == Status::Vulnerable
            && catalog::find(finding.id).is_some_and(|item| item.grade == Grade::Auto)
    });
    let mut seen = HashSet::new();
    let mut ids: Vec<String> = automatic
        .map(|finding| finding.id)
        .chain(selection.items.iter().map(String::as_str))
        .filter(|id| seen.insert(*id))
        .map(str::to_owned)
        .collect();
    let position = |id: &str| {
        let first = ["W-50", "W-42", "W-40"].iter().position(|log| *log == id);
        let listed = catalog::items(report.profile)
            .iter()
            .position(|item| item.id == id);
        (first.unwrap_or(3), listed.unwrap_or(usize::MAX))
    };
    ids.sort_by_key(|id| position(id));
    ids
}

/// Why an item is not planned.
#[derive(Debug, Clone, Copy)]
struct Refusal {
    reason: Skip,
    error: Option<Error>,
}

impl From<Skip> for Refusal {
    fn from(reason: Skip) -> Self {
        Self {
            reason,
            error: None,
        }
    }
}

impl From<Error> for Refusal {
    fn from(error: Error) -> Self {
        Self {
            reason: Skip::Unreadable,
            error: Some(error),
        }
    }
}

/// What an item wants its targets to hold.
struct Draft {
    changes: Vec<(&'static Target, Setting)>,
    effect: Effect,
    /// The values are written together, so all of them are kept when any
    /// differs.
    together: bool,
    after: Option<&'static str>,
    /// What is left to a person although the rest is planned.
    left: Option<Skip>,
}

impl Draft {
    fn new() -> Self {
        Self {
            changes: Vec::new(),
            effect: Effect::Now,
            together: false,
            after: None,
            left: None,
        }
    }

    fn set(&mut self, id: &str, setting: Setting) {
        self.changes.push((target(id), setting));
    }

    fn number(&mut self, id: &str, value: u32) {
        self.set(id, Setting::Number(value));
    }

    fn text(&mut self, id: &str, value: &str) {
        self.set(id, Setting::Text(value.to_owned()));
    }
}

/// Every id named here is in the table, which the tests check for each item.
fn target(id: &str) -> &'static Target {
    targets::find(id).expect("a remedy names a target that is not in the table")
}

struct Planner<'a> {
    report: &'a Report,
    parameters: &'a Parameters,
    system: &'a dyn System,
    requested: Vec<String>,
    /// What earlier steps leave behind, and which item's step did.
    planned: HashMap<&'static str, (Setting, &'static str)>,
    /// Items that were to be planned but whose values could not be read.
    unreadable: HashSet<&'static str>,
    cluster: Option<Result<(), Refusal>>,
    steps: Vec<Step>,
    skipped: Vec<Skipped>,
}

impl Planner<'_> {
    fn skip(&mut self, item: &str, refusal: Refusal) {
        self.skipped.push(Skipped {
            item: item.to_owned(),
            reason: refusal.reason,
            error: refusal.error,
        });
    }

    fn item(&mut self, id: &str) {
        let found = self.report.findings.iter().find(|f| f.id == id);
        let (Some(item), Some(finding)) = (catalog::find(id), found) else {
            return self.skip(id, Skip::UnknownItem.into());
        };
        // A check that could not read the item is already a reason not to
        // rely on it, even though the step filter leaves it out.
        if finding.status == Status::Unreadable {
            self.unreadable.insert(item.id);
        }
        if let Err(refusal) = self.step(item.id, item.grade, finding) {
            if refusal.reason == Skip::Unreadable {
                self.unreadable.insert(item.id);
            }
            self.skip(item.id, refusal);
        }
    }

    fn step(&mut self, item: &'static str, grade: Grade, finding: &Finding) -> Result<(), Refusal> {
        if matches!(grade, Grade::Impact | Grade::Guide) {
            return Err(Skip::GuidanceOnly.into());
        }
        // A manually checked item is planned only when chosen by number; the
        // automatic selection stays with the vulnerable ones.
        if !matches!(finding.status, Status::Vulnerable | Status::Manual) {
            return Err(Skip::NotVulnerable.into());
        }
        match self.report.domain {
            Domain::Standalone => {}
            Domain::Member => return Err(Skip::DomainMember.into()),
            Domain::Controller => return Err(Skip::DomainController.into()),
            Domain::Unknown => return Err(Skip::DomainUnknown.into()),
        }
        self.not_clustered()?;
        let draft = self.draft(item, finding)?;
        let mut edits = Vec::with_capacity(draft.changes.len());
        let mut after = draft.after;
        for (target, setting) in draft.changes {
            let before = self.value(target)?;
            // Applying refuses a step whose saved or new value its target
            // cannot hold, so the plan leaves it out instead of offering it.
            if !super::apply::fits(target, &before) || !super::apply::fits(target, &setting) {
                return Err(Skip::Unreadable.into());
            }
            if let Some((_, earlier)) = self.planned.get(target.id) {
                after = after.or(Some(earlier));
            }
            edits.push(Edit {
                change: Change { target, setting },
                before,
            });
        }
        let changes = |edit: &Edit| edit.before != edit.change.setting;
        if !draft.together {
            edits.retain(changes);
        } else if !edits.iter().any(changes) {
            edits.clear();
        }
        if let Some(reason) = draft.left {
            self.skip(item, reason.into());
        }
        if edits.is_empty() {
            return match draft.left {
                Some(_) => Ok(()),
                None => Err(Skip::AlreadySet.into()),
            };
        }
        for edit in edits.iter().filter(|edit| changes(edit)) {
            self.planned
                .insert(edit.change.target.id, (edit.change.setting.clone(), item));
        }
        self.steps.push(Step {
            item,
            edits,
            effect: draft.effect,
            after,
        });
        Ok(())
    }

    /// A node of a failover cluster shares its settings with the others.
    fn not_clustered(&mut self) -> Result<(), Refusal> {
        let system = self.system;
        *self
            .cluster
            .get_or_insert_with(|| match system.read(&targets::CLUSTER_SERVICE)? {
                Setting::Missing => Ok(()),
                Setting::Service(_) => Err(Skip::Cluster.into()),
                _ => Err(Skip::Unreadable.into()),
            })
    }

    /// What a target will hold when this step is reached.
    fn value(&self, target: &Target) -> Result<Setting, Error> {
        match self.planned.get(target.id) {
            Some((setting, _)) => Ok(setting.clone()),
            None => self.system.read(target),
        }
    }

    /// A number, or `None` for a registry value that is not there.
    fn number(&self, target: &Target) -> Result<Option<u32>, Refusal> {
        match self.value(target)? {
            Setting::Number(value) => Ok(Some(value)),
            Setting::Missing if matches!(target.kind, Kind::Dword { .. }) => Ok(None),
            _ => Err(Skip::Unreadable.into()),
        }
    }

    fn text(&self, target: &Target) -> Result<Option<String>, Refusal> {
        match self.value(target)? {
            Setting::Text(value) => Ok(Some(value)),
            Setting::Missing => Ok(None),
            _ => Err(Skip::Unreadable.into()),
        }
    }

    /// The value of a setting that always has one.
    fn held(&self, id: &str) -> Result<u32, Refusal> {
        self.number(target(id))?
            .ok_or_else(|| Skip::Unreadable.into())
    }

    /// Writes `value` where what is there is not `good`, so that a stricter
    /// value is left alone.
    fn require(
        &self,
        draft: &mut Draft,
        id: &str,
        value: u32,
        good: impl FnOnce(Option<u32>) -> bool,
    ) -> Result<(), Refusal> {
        if !good(self.number(target(id))?) {
            draft.number(id, value);
        }
        Ok(())
    }

    fn draft(&self, item: &str, finding: &Finding) -> Result<Draft, Refusal> {
        let mut draft = Draft::new();
        let d = &mut draft;
        match item {
            "W-02" => self.require(d, "account.guest", 0, |v| v == Some(0))?,
            "W-04" => self.lockout(d, self.also_vulnerable("W-08"))?,
            "W-08" => self.lockout(d, false)?,
            "W-05" => self.require(d, "template.clearTextPassword", 0, |v| v == Some(0))?,
            "W-07" => self.require(d, "lsa.everyoneIncludesAnonymous", 0, |v| {
                v.unwrap_or(0) == 0
            })?,
            "W-09" => {
                self.password_length(d)?;
                self.password_age(d)?;
                self.require(d, "password.history", 4, |v| v >= Some(4))?;
                self.password_complexity(d)?;
            }
            "PC-01" => {
                self.password_age(d)?;
                self.require(d, "password.history", 24, |v| v >= Some(24))?;
            }
            "PC-02" => {
                self.password_length(d)?;
                self.password_complexity(d)?;
            }
            "W-10" => self.require(d, "system.dontDisplayLastUserName", 1, |v| v == Some(1))?,
            "W-12" => self.require(d, "template.anonymousNameLookup", 0, |v| v == Some(0))?,
            "W-13" => self.require(d, "lsa.limitBlankPasswordUse", 1, |v| v != Some(0))?,
            "W-15" => self.require(d, "crypto.forceKeyProtection", 2, |v| v == Some(2))?,
            "W-18" | "PC-05" => self.services(d)?,
            "W-28" => self.require(d, "terminal.minEncryptionLevel", 2, |v| v >= Some(2))?,
            "W-34" => self.turn_off(d, "service.TlntSvr")?,
            "W-40" => self.audit(d)?,
            "W-41" => self.time(d)?,
            "W-42" => self.logs(d)?,
            "W-48" => self.require(d, "system.shutdownWithoutLogon", 0, |v| v == Some(0))?,
            "W-50" => {
                self.require(d, CRASH_ON_AUDIT_FAIL, 0, |v| v.unwrap_or(0) == 0)?;
                d.effect = Effect::Restart;
            }
            "W-51" => {
                self.require(d, "lsa.restrictAnonymous", 1, |v| v.unwrap_or(0) != 0)?;
                self.require(d, "lsa.restrictAnonymousSam", 1, |v| v != Some(0))?;
            }
            "W-52" | "PC-12" => self.auto_logon(d, item == "W-52")?,
            "W-54" => self.denial_of_service(d)?,
            "W-55" => self.require(d, "printers.addPrinterDrivers", 1, |v| v == Some(1))?,
            "W-57" => self.notice(d, finding)?,
            "PC-03" => self.require(d, "recoveryConsole.securityLevel", 0, |v| {
                v.unwrap_or(0) == 0
            })?,
            "PC-17" => {
                self.require(d, "explorer.noDriveTypeAutoRun", 255, |v| v == Some(255))?;
                d.effect = Effect::NextSignIn;
            }
            "PC-18" => {
                self.require(d, "terminal.allowToGetHelp", 0, |v| v == Some(0))?;
                self.require(d, "terminal.allowUnsolicitedAssistance", 0, |v| {
                    v.unwrap_or(0) == 0
                })?;
            }
            // An item graded for remedy that nothing here handles.
            _ => return Err(Skip::GuidanceOnly.into()),
        }
        Ok(draft)
    }

    fn also_vulnerable(&self, item: &str) -> bool {
        self.requested.iter().any(|id| id == item)
            && self
                .report
                .findings
                .iter()
                .any(|f| f.id == item && f.status == Status::Vulnerable)
    }

    /// The three lockout values are accepted only as a group. W-04 and W-08
    /// each bring all of them to the guide's values; when both are approved
    /// W-04 leaves the two times to W-08, so that each record holds what its
    /// own item changed and undoing them in reverse order ends where it began.
    fn lockout(&self, draft: &mut Draft, times_follow: bool) -> Result<(), Refusal> {
        let threshold = self.held("lockout.threshold")?;
        let mut duration = self.held("lockout.duration")?;
        let mut window = self.held("lockout.window")?;
        // "Until an administrator unlocks it" meant nothing while the lockout
        // was off; turning it on must not bring that to life.
        if threshold == 0 && duration == LOCKED_FOREVER {
            duration = window.max(3600);
        }
        if !times_follow {
            window = window.max(3600);
            // Windows refuses a duration shorter than the window.
            duration = duration.max(3600).max(window);
        }
        let threshold = if (1..=5).contains(&threshold) {
            threshold
        } else {
            5
        };
        draft.number("lockout.threshold", threshold);
        draft.number("lockout.duration", duration);
        draft.number("lockout.window", window);
        draft.together = true;
        Ok(())
    }

    fn password_length(&self, draft: &mut Draft) -> Result<(), Refusal> {
        self.require(draft, "password.minLength", 8, |v| v >= Some(8))
    }

    fn password_age(&self, draft: &mut Draft) -> Result<(), Refusal> {
        if self.held("password.maxAge")? > 90 * DAY {
            let ages = self.system.password_ages()?;
            if ages.iter().any(|age| *age >= 90 * DAY) {
                draft.left = Some(Skip::PasswordsWouldExpire);
            } else {
                draft.number("password.maxAge", 90 * DAY);
            }
        }
        self.require(draft, "password.minAge", DAY, |v| v >= Some(DAY))
    }

    fn password_complexity(&self, draft: &mut Draft) -> Result<(), Refusal> {
        self.require(draft, "template.passwordComplexity", 1, |v| v == Some(1))
    }

    fn turn_off(&self, draft: &mut Draft, id: &str) -> Result<(), Refusal> {
        match self.value(target(id))? {
            Setting::Service(_) => draft.set(
                id,
                Setting::Service(ServiceSetting {
                    start: Start::Disabled,
                    running: false,
                }),
            ),
            Setting::Missing => {}
            _ => return Err(Skip::Unreadable.into()),
        }
        Ok(())
    }

    /// Only the services named by whoever approved, and of those only the
    /// ones on the list.
    fn services(&self, draft: &mut Draft) -> Result<(), Refusal> {
        if self.parameters.services.is_empty() {
            return Err(Skip::NeedsParameter.into());
        }
        let mut allowed: Vec<&str> = Vec::new();
        for name in &self.parameters.services {
            match SERVICE_ALLOWLIST
                .iter()
                .find(|known| known.eq_ignore_ascii_case(name))
            {
                Some(known) if !allowed.contains(known) => allowed.push(known),
                Some(_) => {}
                None => draft.left = Some(Skip::ServiceNotAllowed),
            }
        }
        for name in allowed {
            self.turn_off(draft, &format!("service.{name}"))?;
        }
        Ok(())
    }

    fn audit(&self, draft: &mut Draft) -> Result<(), Refusal> {
        // More auditing can fill the log, and with this on that stops the
        // machine. W-50 turns it off and is planned before this.
        if self.number(target(CRASH_ON_AUDIT_FAIL))?.unwrap_or(0) != 0 {
            return Err(Skip::NeedsItem.into());
        }
        // Written to the registry, that takes a restart to count.
        if self.planned_item(&["W-50"]).is_some() || self.system.restart_pending("W-50")? {
            return Err(Skip::NeedsRestart.into());
        }
        if self.unreadable.contains("W-42")
            || self
                .report
                .findings
                .iter()
                .any(|f| f.id == "W-42" && f.status == Status::Unreadable)
        {
            return Err(Skip::Unreadable.into());
        }
        for target in targets::TARGETS {
            let Kind::Audit(subcategory) = target.kind else {
                continue;
            };
            let wanted = targets::audit_wanted(subcategory);
            let newer = subcategory == targets::AUDIT_ACCESS_RIGHTS;
            if newer && self.report.os.build < ACCESS_RIGHTS_BUILD {
                continue;
            }
            let present = match self.held(target.id) {
                // Every other subcategory could be read, so it is not there.
                Err(_) if newer => continue,
                present => present?,
            };
            if present & wanted != wanted {
                // 1 and 2 are success and failure; what is on stays on.
                draft.number(target.id, present & 3 | wanted);
            }
        }
        draft.after = self.planned_item(&["W-42"]);
        Ok(())
    }

    /// The first of these items that has a step.
    fn planned_item(&self, items: &[&str]) -> Option<&'static str> {
        items.iter().find_map(|wanted| {
            self.steps
                .iter()
                .find(|step| step.item == *wanted)
                .map(|step| step.item)
        })
    }

    fn logs(&self, draft: &mut Draft) -> Result<(), Refusal> {
        for (id, policy) in &targets::LOG_SIZE_POLICIES {
            match self.number(policy)? {
                // The policy overrides the channel: writing would change nothing.
                Some(kilobytes) if kilobytes < LEAST_LOG_BYTES / 1024 => {
                    draft.left = Some(Skip::PolicyManaged);
                }
                Some(_) => {}
                None => {
                    match self.require(draft, id, LEAST_LOG_BYTES, |v| v >= Some(LEAST_LOG_BYTES)) {
                        // Past 4 GiB a size does not fit a setting, and is plenty.
                        Err(Refusal {
                            error:
                                Some(Error {
                                    code: ERROR_ARITHMETIC_OVERFLOW,
                                    ..
                                }),
                            ..
                        }) => {}
                        result => result?,
                    }
                }
            }
        }
        draft.after = self.planned_item(&["W-50"]);
        Ok(())
    }

    fn time(&self, draft: &mut Draft) -> Result<(), Refusal> {
        let server = self
            .parameters
            .time_server
            .as_deref()
            .filter(|server| valid_time_server(server))
            .ok_or(Skip::NeedsParameter)?;
        // Local values do nothing where group policy sets these.
        if self.text(&targets::TIME_POLICY_TYPE)?.is_some()
            || self.text(&targets::TIME_POLICY_SERVER)?.is_some()
            || self.number(&targets::TIME_POLICY_CLIENT)? == Some(0)
        {
            return Err(Skip::PolicyManaged.into());
        }
        let mut reconfigured = false;
        let kind = self.text(target("time.type"))?.unwrap_or_default();
        if !kind.eq_ignore_ascii_case("NTP") && !kind.eq_ignore_ascii_case("AllSync") {
            draft.text("time.type", "NTP");
            reconfigured = true;
        }
        // 0x8: send requests as a client.
        let wanted = format!("{server},0x8");
        if self.text(target("time.ntpServer"))?.as_deref() != Some(&wanted) {
            draft.text("time.ntpServer", &wanted);
            reconfigured = true;
        }
        if self.number(target("time.ntpClientEnabled"))? != Some(1) {
            draft.number("time.ntpClientEnabled", 1);
            reconfigured = true;
        }
        match self.value(target("service.W32Time"))? {
            Setting::Service(present) => {
                let start = match present.start {
                    Start::Auto | Start::AutoDelayed => present.start,
                    Start::Manual | Start::Disabled => Start::Auto,
                };
                draft.set(
                    "service.W32Time",
                    Setting::Service(ServiceSetting {
                        start,
                        running: true,
                    }),
                );
                // A running service reads its values again only when restarted.
                if present.running && reconfigured {
                    draft.effect = Effect::Restart;
                }
            }
            Setting::Missing => {}
            _ => return Err(Skip::Unreadable.into()),
        }
        Ok(())
    }

    fn auto_logon(&self, draft: &mut Draft, remove_password: bool) -> Result<(), Refusal> {
        let logon = self.text(target("winlogon.autoAdminLogon"))?;
        if logon.is_some_and(|value| value.trim() != "0") {
            draft.text("winlogon.autoAdminLogon", "0");
        }
        if remove_password {
            match self.value(target("winlogon.defaultPassword"))? {
                Setting::Secret => draft.set("winlogon.defaultPassword", Setting::Missing),
                Setting::Missing => {}
                _ => return Err(Skip::Unreadable.into()),
            }
        }
        Ok(())
    }

    fn denial_of_service(&self, draft: &mut Draft) -> Result<(), Refusal> {
        self.require(draft, "tcpip.synAttackProtect", 1, |v| v >= Some(1))?;
        self.require(draft, "tcpip.enableDeadGwDetect", 0, |v| v == Some(0))?;
        // A shorter time is stricter than the guide's five minutes.
        self.require(draft, "tcpip.keepAliveTime", 300_000, |v| {
            v.is_some_and(|time| (1..=300_000).contains(&time))
        })?;
        // The guide names TCP/IP while Windows documents NetBT: write both,
        // so whichever one Windows reads is set.
        self.require(draft, "tcpip.noNameReleaseOnDemand", 1, |v| v == Some(1))?;
        self.require(draft, "netbt.noNameReleaseOnDemand", 1, |v| v == Some(1))?;
        draft.effect = Effect::Restart;
        Ok(())
    }

    /// A notice that is already shown, from either place, is not replaced.
    fn notice(&self, draft: &mut Draft, finding: &Finding) -> Result<(), Refusal> {
        let title = self.parameters.notice_title.as_deref();
        let text = self.parameters.notice_text.as_deref();
        let (Some(title), Some(text)) = (
            title.filter(|title| valid_notice_title(title)),
            text.filter(|text| valid_notice_text(text)),
        ) else {
            return Err(Skip::NeedsParameter.into());
        };
        for (shown, id, value) in [
            ("legalNoticeCaptionSet", "system.legalNoticeCaption", title),
            ("legalNoticeTextSet", "system.legalNoticeText", text),
        ] {
            let set = finding
                .facts
                .iter()
                .any(|fact| fact.key == shown && fact.value == FactValue::Flag(true));
            if !set
                && self
                    .text(target(id))?
                    .is_none_or(|own| own.trim().is_empty())
            {
                draft.text(id, value);
            }
        }
        draft.effect = Effect::NextSignIn;
        Ok(())
    }
}

/// An IP address or a host name: nothing that could add a second server or a
/// flag to the value.
pub(super) fn valid_time_server(server: &str) -> bool {
    if server.parse::<IpAddr>().is_ok() {
        return true;
    }
    let label = |label: &str| {
        (1..=63).contains(&label.len())
            && label
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-')
            && !label.starts_with('-')
            && !label.ends_with('-')
    };
    server.len() <= 253
        && server.split('.').all(label)
        // Digits and dots alone are a mistyped address.
        && server
            .rsplit('.')
            .next()
            .is_some_and(|last| last.bytes().any(|b| b.is_ascii_alphabetic()))
}

pub(super) fn valid_notice_title(title: &str) -> bool {
    !title.trim().is_empty() && title.chars().count() <= 128 && !title.chars().any(char::is_control)
}

pub(super) fn valid_notice_text(text: &str) -> bool {
    !text.trim().is_empty()
        && text.chars().count() <= 2048
        && !text
            .chars()
            .any(|c| c.is_control() && !matches!(c, '\r' | '\n' | '\t'))
}

pub(super) fn valid_service_name(name: &str) -> bool {
    !name.is_empty()
        && name.chars().count() <= 256
        && !name
            .chars()
            .any(|c| c.is_control() || matches!(c, '/' | '\\'))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audit::{OsInfo, Profile, SCHEMA, STANDARD, Summary};

    const FOREVER: u32 = u32::MAX;

    /// Settings in memory. Planning must not write any.
    #[derive(Default)]
    struct Fake {
        values: HashMap<&'static str, Setting>,
        failing: Vec<&'static str>,
        /// A log too large for a setting to hold.
        huge: Option<&'static str>,
        password_ages: Vec<u32>,
        restarting: Vec<&'static str>,
    }

    impl System for Fake {
        fn read(&self, target: &Target) -> Result<Setting, Error> {
            if self.failing.contains(&target.id) {
                return Err(Error::new("read", 5));
            }
            if self.huge == Some(target.id) {
                return Err(Error::new("log.read", ERROR_ARITHMETIC_OVERFLOW));
            }
            Ok(self
                .values
                .get(target.id)
                .cloned()
                .unwrap_or(Setting::Missing))
        }

        fn password_ages(&self) -> Result<Vec<u32>, Error> {
            Ok(self.password_ages.clone())
        }

        fn mark_restart(&self, _item: &str) -> Result<(), Error> {
            panic!("planning left a mark");
        }

        fn restart_pending(&self, item: &str) -> Result<bool, Error> {
            Ok(self.restarting.contains(&item))
        }

        fn write(&self, _changes: &[Change]) -> Result<(), Error> {
            panic!("planning wrote a setting");
        }
    }

    fn service(start: Start, running: bool) -> Setting {
        Setting::Service(ServiceSetting { start, running })
    }

    fn text(value: &str) -> Setting {
        Setting::Text(value.to_owned())
    }

    impl Fake {
        fn set(&mut self, id: &str, setting: Setting) {
            let id = if id.starts_with("probe.") {
                [
                    &targets::CLUSTER_SERVICE,
                    &targets::TIME_POLICY_TYPE,
                    &targets::TIME_POLICY_SERVER,
                    &targets::TIME_POLICY_CLIENT,
                ]
                .into_iter()
                .chain(targets::LOG_SIZE_POLICIES.iter().map(|(_, target)| target))
                .find(|probe| probe.id == id)
                .unwrap()
                .id
            } else {
                target(id).id
            };
            self.values.insert(id, setting);
        }

        fn number(&mut self, id: &str, value: u32) {
            self.set(id, Setting::Number(value));
        }

        fn held(&self, id: &str) -> u32 {
            match self.values.get(id) {
                Some(Setting::Number(value)) => *value,
                other => panic!("{id}: {other:?}"),
            }
        }

        /// A machine that fails every item that has a remedy.
        fn weak() -> Self {
            let mut fake = Self::default();
            for target in targets::TARGETS {
                let setting = match target.kind {
                    Kind::Service(_) => service(Start::Auto, true),
                    Kind::Audit(_) => Setting::Number(0),
                    Kind::LogSize(_) => Setting::Number(1 << 20),
                    _ => continue,
                };
                fake.set(target.id, setting);
            }
            for (id, value) in [
                ("password.minLength", 0),
                ("password.maxAge", FOREVER),
                ("password.minAge", 0),
                ("password.history", 0),
                ("lockout.threshold", 0),
                ("lockout.duration", 1800),
                ("lockout.window", 1800),
                ("template.passwordComplexity", 0),
                ("template.clearTextPassword", 1),
                ("template.anonymousNameLookup", 1),
                ("account.guest", 1),
                ("lsa.limitBlankPasswordUse", 0),
                ("lsa.everyoneIncludesAnonymous", 1),
                ("lsa.crashOnAuditFail", 2),
                ("lsa.restrictAnonymous", 0),
                ("lsa.restrictAnonymousSam", 0),
                ("system.dontDisplayLastUserName", 0),
                ("system.shutdownWithoutLogon", 1),
                ("terminal.minEncryptionLevel", 1),
                ("terminal.allowUnsolicitedAssistance", 1),
                ("printers.addPrinterDrivers", 0),
                ("recoveryConsole.securityLevel", 1),
                ("explorer.noDriveTypeAutoRun", 145),
            ] {
                fake.number(id, value);
            }
            fake.set("winlogon.autoAdminLogon", text("1"));
            fake.set("winlogon.defaultPassword", Setting::Secret);
            fake.set("system.legalNoticeCaption", text(""));
            fake.set("time.type", text("NoSync"));
            fake
        }

        /// Makes the planned changes, checking that every step starts from
        /// what the ones before it left.
        fn carry_out(&mut self, plan: &Plan) {
            for step in &plan.steps {
                for edit in &step.edits {
                    let id = edit.change.target.id;
                    let present = self.read(edit.change.target).unwrap();
                    assert_eq!(present, edit.before, "{} {id}", step.item);
                }
                for edit in &step.edits {
                    self.values
                        .insert(edit.change.target.id, edit.change.setting.clone());
                }
            }
        }
    }

    fn with_statuses(mut report: Report, statuses: &[(&str, Status)]) -> Report {
        for finding in &mut report.findings {
            if let Some((_, status)) = statuses.iter().find(|(id, _)| *id == finding.id) {
                finding.status = *status;
            }
        }
        report.summary = Summary::of(&report.findings);
        report
    }

    fn report(profile: Profile, vulnerable: &[&str]) -> Report {
        let findings: Vec<_> = catalog::items(profile)
            .iter()
            .map(|item| {
                let status = if vulnerable.contains(&item.id) {
                    Status::Vulnerable
                } else {
                    Status::Good
                };
                Finding::new(item.id, status)
            })
            .collect();
        Report {
            schema: SCHEMA,
            standard: STANDARD,
            profile,
            os: OsInfo {
                name: String::new(),
                build: 26100,
                revision: 0,
                server_core: false,
            },
            domain: Domain::Standalone,
            elevated: true,
            checked_at: 0,
            duration_ms: 0,
            summary: Summary::of(&findings),
            findings,
        }
    }

    fn remediable(profile: Profile) -> Vec<&'static str> {
        catalog::items(profile)
            .iter()
            .filter(|item| matches!(item.grade, Grade::Auto | Grade::Approve))
            .map(|item| item.id)
            .collect()
    }

    fn approve(items: &[&str]) -> Selection {
        Selection {
            automatic: false,
            items: items.iter().map(|item| (*item).to_owned()).collect(),
            parameters: Parameters {
                time_server: Some("time.example.org".into()),
                notice_title: Some("Notice".into()),
                notice_text: Some("Authorized use only.".into()),
                services: vec!["upnphost".into()],
            },
        }
    }

    /// Everything vulnerable and approved.
    fn planned(fake: &Fake, items: &[&str]) -> Plan {
        plan(&report(Profile::Server, items), &approve(items), fake)
    }

    fn items(plan: &Plan) -> Vec<&str> {
        plan.steps.iter().map(|step| step.item).collect()
    }

    fn skips(plan: &Plan) -> Vec<(&str, Skip)> {
        plan.skipped
            .iter()
            .map(|skipped| (skipped.item.as_str(), skipped.reason))
            .collect()
    }

    /// The criteria of the checks, restated: their judges are private to them.
    fn passes(item: &str, fake: &Fake) -> bool {
        let n = |id: &str| fake.held(id);
        // The check treats a missing Enabled value as on, not as zero.
        let client_enabled = || match fake.values.get("time.ntpClientEnabled") {
            None | Some(Setting::Missing) => true,
            Some(Setting::Number(value)) => *value != 0,
            other => panic!("time.ntpClientEnabled: {other:?}"),
        };
        let off = |name: &str| {
            fake.values[target(&format!("service.{name}")).id] == service(Start::Disabled, false)
        };
        let is = |id: &str, value: &str| fake.values.get(id) == Some(&text(value));
        let audited = || {
            targets::TARGETS.iter().all(|target| match target.kind {
                Kind::Audit(subcategory) => {
                    let wanted = targets::audit_wanted(subcategory);
                    n(target.id) & wanted == wanted
                }
                _ => true,
            })
        };
        let password_age = || n("password.maxAge") <= 90 * DAY;
        let complex = || n("template.passwordComplexity") == 1;
        match item {
            "W-02" => n("account.guest") == 0,
            "W-04" => (1..=5).contains(&n("lockout.threshold")),
            "W-05" => n("template.clearTextPassword") == 0,
            "W-07" => n("lsa.everyoneIncludesAnonymous") == 0,
            "W-08" => {
                n("lockout.threshold") != 0
                    && n("lockout.duration") >= 3600
                    && n("lockout.window") >= 3600
            }
            "W-09" => {
                n("password.minLength") >= 8
                    && password_age()
                    && n("password.minAge") >= DAY
                    && n("password.history") >= 4
                    && complex()
            }
            "PC-01" => password_age(),
            "PC-02" => n("password.minLength") >= 8 && complex(),
            "W-10" => n("system.dontDisplayLastUserName") == 1,
            "W-12" => n("template.anonymousNameLookup") == 0,
            "W-13" => n("lsa.limitBlankPasswordUse") != 0,
            "W-15" => n("crypto.forceKeyProtection") == 2,
            "W-18" | "PC-05" => off("upnphost"),
            "W-28" => n("terminal.minEncryptionLevel") >= 2,
            "W-34" => off("TlntSvr"),
            "W-40" => audited(),
            "W-41" => {
                is("time.type", "NTP")
                    && is("time.ntpServer", "time.example.org,0x8")
                    && client_enabled()
                    && fake.values["service.W32Time"] == service(Start::Auto, true)
            }
            "W-42" => ["application", "security", "system"]
                .iter()
                .all(|log| n(&format!("eventLog.{log}")) >= 10_240 * 1024),
            "W-48" => n("system.shutdownWithoutLogon") == 0,
            "W-50" => n("lsa.crashOnAuditFail") == 0,
            "W-51" => n("lsa.restrictAnonymous") != 0 && n("lsa.restrictAnonymousSam") != 0,
            "W-52" => {
                is("winlogon.autoAdminLogon", "0")
                    && fake.values["winlogon.defaultPassword"] == Setting::Missing
            }
            "PC-12" => is("winlogon.autoAdminLogon", "0"),
            "W-54" => {
                n("tcpip.synAttackProtect") >= 1
                    && n("tcpip.enableDeadGwDetect") == 0
                    && (1..=300_000).contains(&n("tcpip.keepAliveTime"))
                    && n("tcpip.noNameReleaseOnDemand") == 1
                    && n("netbt.noNameReleaseOnDemand") == 1
            }
            "W-55" => n("printers.addPrinterDrivers") == 1,
            "W-57" => {
                is("system.legalNoticeCaption", "Notice")
                    && is("system.legalNoticeText", "Authorized use only.")
            }
            "PC-03" => n("recoveryConsole.securityLevel") == 0,
            "PC-17" => n("explorer.noDriveTypeAutoRun") == 255,
            "PC-18" => {
                n("terminal.allowToGetHelp") == 0 && n("terminal.allowUnsolicitedAssistance") == 0
            }
            other => panic!("no criterion for {other}"),
        }
    }

    #[test]
    fn every_remediable_item_ends_as_its_check_calls_good() {
        for profile in [Profile::Server, Profile::Pc] {
            let mut fake = Fake::weak();
            let all = remediable(profile);
            let report = report(profile, &all);
            let selection = approve(&all);
            let first = plan(&report, &selection, &fake);
            // Auditing waits for the restart that W-50 takes.
            let waiting = usize::from(all.contains(&"W-40"));
            let expected = [("W-40", Skip::NeedsRestart)];
            assert_eq!(skips(&first), expected[..waiting], "{profile:?}");
            assert_eq!(first.steps.len(), all.len() - waiting, "{profile:?}");
            fake.carry_out(&first);
            fake.carry_out(&plan(&report, &selection, &fake));
            for item in &all {
                assert!(passes(item, &fake), "{item}");
            }
            // Nothing is left to do, and nothing is done twice.
            let second = plan(&report, &selection, &fake);
            assert_eq!(second.steps, []);
            assert!(
                skips(&second)
                    .iter()
                    .all(|(_, reason)| *reason == Skip::AlreadySet)
            );
        }
    }

    #[test]
    fn stricter_values_are_left_as_they_are() {
        let mut fake = Fake::weak();
        for (id, value) in [
            ("password.minLength", 14),
            ("password.maxAge", 30 * DAY),
            ("password.minAge", 2 * DAY),
            ("password.history", 30),
            ("lockout.threshold", 3),
            ("lockout.duration", FOREVER),
            ("lockout.window", 7200),
            ("template.passwordComplexity", 1),
            ("terminal.minEncryptionLevel", 3),
            ("eventLog.application", 1 << 30),
            ("eventLog.security", 1 << 30),
            ("eventLog.system", 1 << 30),
            ("tcpip.synAttackProtect", 2),
            ("tcpip.enableDeadGwDetect", 0),
            ("tcpip.keepAliveTime", 60_000),
            ("tcpip.noNameReleaseOnDemand", 1),
            ("netbt.noNameReleaseOnDemand", 1),
        ] {
            fake.number(id, value);
        }
        let approved = ["W-04", "W-08", "W-09", "W-28", "W-42", "W-54"];
        let plan = planned(&fake, &approved);
        assert_eq!(plan.steps, []);
        assert_eq!(
            skips(&plan),
            ["W-42", "W-04", "W-08", "W-09", "W-28", "W-54"].map(|item| (item, Skip::AlreadySet))
        );
        // One weak value among them is the only one touched.
        fake.number("password.minLength", 4);
        let plan = planned(&fake, &["W-09"]);
        let changed: Vec<_> = plan.steps[0]
            .edits
            .iter()
            .map(|edit| edit.change.target.id)
            .collect();
        assert_eq!(changed, ["password.minLength"]);
    }

    #[test]
    fn what_cannot_be_approved_or_found_is_left_alone() {
        let report = report(Profile::Server, &["W-10", "W-11", "W-01"]);
        let selection = approve(&["W-13", "W-11", "W-01", "PC-01", "W-99", "W-10", "W-10"]);
        let plan = plan(&report, &selection, &Fake::weak());
        assert_eq!(items(&plan), ["W-10"]);
        assert_eq!(
            skips(&plan),
            [
                ("W-01", Skip::GuidanceOnly),
                ("W-11", Skip::GuidanceOnly),
                ("W-13", Skip::NotVulnerable),
                ("PC-01", Skip::UnknownItem),
                ("W-99", Skip::UnknownItem),
            ]
        );
    }

    #[test]
    fn automatic_takes_only_the_vulnerable_items_of_that_grade() {
        let report = report(Profile::Server, &["W-10", "W-04", "W-48"]);
        let selection = Selection {
            automatic: true,
            ..Selection::default()
        };
        let plan = plan(&report, &selection, &Fake::weak());
        assert_eq!(items(&plan), ["W-10", "W-48"]);
        assert_eq!(skips(&plan), []);
    }

    #[test]
    fn automatic_leaves_manually_checked_items_out() {
        let report = with_statuses(
            report(Profile::Server, &["W-13"]),
            &[("W-10", Status::Manual), ("W-48", Status::Manual)],
        );
        let selection = Selection {
            automatic: true,
            ..Selection::default()
        };
        let automatic = plan(&report, &selection, &Fake::weak());
        assert_eq!(items(&automatic), ["W-13"]);
        assert_eq!(skips(&automatic), []);
        // Named by number, each one is planned like any other item.
        let named = plan(&report, &approve(&["W-10", "W-48"]), &Fake::weak());
        assert_eq!(items(&named), ["W-10", "W-48"]);
    }

    #[test]
    fn a_manually_checked_server_item_is_planned_when_chosen() {
        let weak = Fake::weak();
        for (item, target, before, after) in [
            (
                "W-05",
                "template.clearTextPassword",
                Setting::Number(1),
                Setting::Number(0),
            ),
            (
                "W-34",
                "service.TlntSvr",
                service(Start::Auto, true),
                service(Start::Disabled, false),
            ),
        ] {
            let report = with_statuses(report(Profile::Server, &[]), &[(item, Status::Manual)]);
            let planned = plan(&report, &approve(&[item]), &weak);
            assert_eq!(items(&planned), [item], "{item}");
            assert_eq!(skips(&planned), [], "{item}");
            assert_eq!(planned.steps[0].edits.len(), 1, "{item}");
            let edit = &planned.steps[0].edits[0];
            assert_eq!(edit.change.target.id, target, "{item}");
            assert_eq!(edit.before, before, "{item}");
            assert_eq!(edit.change.setting, after, "{item}");
            let digest = planned.digest();
            assert_eq!(digest.len(), 64, "{item}");
            assert_eq!(digest, plan(&report, &approve(&[item]), &weak).digest());
            let mut applied = Fake::weak();
            applied.carry_out(&planned);
            assert!(passes(item, &applied), "{item}");
            // Undoing puts the original value back.
            for edit in &planned.steps[0].edits {
                applied
                    .values
                    .insert(edit.change.target.id, edit.before.clone());
            }
            assert_eq!(applied.values[target], before, "{item}");
        }
        // The digest follows the current services as much as any other.
        let server = with_statuses(report(Profile::Server, &[]), &[("W-34", Status::Manual)]);
        let first = plan(&server, &approve(&["W-34"]), &weak).digest();
        let mut changed = Fake::weak();
        changed.set("service.TlntSvr", service(Start::Manual, true));
        assert_ne!(first, plan(&server, &approve(&["W-34"]), &changed).digest());
    }

    #[test]
    fn a_manually_checked_pc_item_is_planned_when_chosen() {
        let weak = Fake::weak();
        for (item, expected) in [
            (
                "PC-01",
                &["password.maxAge", "password.minAge", "password.history"][..],
            ),
            (
                "PC-02",
                &["password.minLength", "template.passwordComplexity"][..],
            ),
        ] {
            let report = with_statuses(report(Profile::Pc, &[]), &[(item, Status::Manual)]);
            let planned = plan(&report, &approve(&[item]), &weak);
            assert_eq!(items(&planned), [item], "{item}");
            assert_eq!(skips(&planned), [], "{item}");
            let changed: Vec<_> = planned.steps[0]
                .edits
                .iter()
                .map(|edit| edit.change.target.id)
                .collect();
            assert_eq!(changed, expected, "{item}");
            assert!(
                planned.steps[0]
                    .edits
                    .iter()
                    .all(|edit| edit.before != edit.change.setting),
                "{item}"
            );
            let digest = planned.digest();
            assert_eq!(digest.len(), 64, "{item}");
            assert_eq!(digest, plan(&report, &approve(&[item]), &weak).digest());
            let mut applied = Fake::weak();
            applied.carry_out(&planned);
            assert!(passes(item, &applied), "{item}");
        }
    }

    #[test]
    fn other_results_are_still_left_alone_even_when_chosen() {
        let report = with_statuses(
            report(Profile::Server, &["W-10"]),
            &[
                ("W-04", Status::Good),
                ("W-08", Status::NotApplicable),
                ("W-13", Status::Unreadable),
                ("W-01", Status::Manual),
            ],
        );
        let plan = plan(
            &report,
            &approve(&["W-04", "W-08", "W-13", "W-01", "W-10"]),
            &Fake::weak(),
        );
        assert_eq!(items(&plan), ["W-10"]);
        assert_eq!(
            skips(&plan),
            [
                ("W-01", Skip::GuidanceOnly),
                ("W-04", Skip::NotVulnerable),
                ("W-08", Skip::NotVulnerable),
                ("W-13", Skip::NotVulnerable),
            ]
        );
    }

    #[test]
    fn a_domain_or_cluster_machine_is_not_changed() {
        let mut report = report(Profile::Server, &["W-10"]);
        for (domain, reason) in [
            (Domain::Member, Skip::DomainMember),
            (Domain::Controller, Skip::DomainController),
            (Domain::Unknown, Skip::DomainUnknown),
        ] {
            report.domain = domain;
            let plan = plan(&report, &approve(&["W-10"]), &Fake::weak());
            assert_eq!(plan.steps, []);
            assert_eq!(skips(&plan), [("W-10", reason)]);
        }
        let mut fake = Fake::weak();
        fake.set("probe.clusterService", service(Start::Manual, false));
        assert_eq!(skips(&planned(&fake, &["W-10"])), [("W-10", Skip::Cluster)]);
        // Not knowing is no reason to go ahead.
        let mut fake = Fake::weak();
        fake.failing = vec!["probe.clusterService"];
        let plan = planned(&fake, &["W-10"]);
        assert_eq!(plan.steps, []);
        assert_eq!(skips(&plan), [("W-10", Skip::Unreadable)]);
    }

    #[test]
    fn a_value_that_cannot_be_saved_is_not_replaced() {
        let mut fake = Fake::weak();
        fake.failing = vec!["password.history", "winlogon.defaultPassword"];
        let plan = planned(&fake, &["W-09", "W-52", "W-10"]);
        assert_eq!(items(&plan), ["W-10"]);
        assert_eq!(
            skips(&plan),
            [("W-09", Skip::Unreadable), ("W-52", Skip::Unreadable)]
        );
        assert_eq!(plan.skipped[0].error, Some(Error::new("read", 5)));
        // An account value that is not there is not a zero.
        let mut fake = Fake::weak();
        fake.values.remove("lockout.window");
        assert_eq!(
            skips(&planned(&fake, &["W-04"])),
            [("W-04", Skip::Unreadable)]
        );
    }

    #[test]
    fn the_lockout_records_undo_back_to_where_they_began() {
        let mut fake = Fake::weak();
        fake.number("lockout.window", 600);
        let original = fake.values.clone();
        let plan = planned(&fake, &["W-08", "W-04"]);
        assert_eq!(items(&plan), ["W-04", "W-08"]);
        assert_eq!(plan.steps[0].after, None);
        assert_eq!(plan.steps[1].after, Some("W-04"));
        // All three in each step, since they are written together.
        assert!(plan.steps.iter().all(|step| step.edits.len() == 3));
        // Each record owns what its own item changed.
        let changed = |step: &Step| -> Vec<&'static str> {
            step.edits
                .iter()
                .filter(|edit| edit.before != edit.change.setting)
                .map(|edit| edit.change.target.id)
                .collect()
        };
        assert_eq!(changed(&plan.steps[0]), ["lockout.threshold"]);
        assert_eq!(
            changed(&plan.steps[1]),
            ["lockout.duration", "lockout.window"]
        );
        fake.carry_out(&plan);
        assert!(passes("W-04", &fake) && passes("W-08", &fake));
        // Newest first, each finds what it wrote and puts back what it saw.
        for step in plan.steps.iter().rev() {
            for edit in &step.edits {
                assert_eq!(fake.values[edit.change.target.id], edit.change.setting);
            }
            for edit in &step.edits {
                fake.values
                    .insert(edit.change.target.id, edit.before.clone());
            }
        }
        assert_eq!(fake.values, original);
        // Either one alone brings all three.
        for item in ["W-04", "W-08"] {
            let mut fake = Fake::weak();
            let plan = planned(&fake, &[item]);
            let changed: Vec<_> = plan.steps[0]
                .edits
                .iter()
                .filter(|edit| edit.before != edit.change.setting)
                .map(|edit| edit.change.target.id)
                .collect();
            assert_eq!(
                changed,
                ["lockout.threshold", "lockout.duration", "lockout.window"],
                "{item}"
            );
            fake.carry_out(&plan);
            assert!(passes("W-04", &fake) && passes("W-08", &fake), "{item}");
        }
    }

    #[test]
    fn auditing_grows_only_after_the_machine_stops_halting_on_it() {
        let mut fake = Fake::weak();
        let plan = planned(&fake, &["W-10", "W-40", "W-42", "W-50"]);
        assert_eq!(items(&plan), ["W-50", "W-42", "W-10"]);
        assert_eq!(skips(&plan), [("W-40", Skip::NeedsRestart)]);
        let after: Vec<_> = plan.steps.iter().map(|step| step.after).collect();
        assert_eq!(after, [None, Some("W-50"), None]);
        // Without W-50 the setting is still on.
        let alone = planned(&fake, &["W-40"]);
        assert_eq!(alone.steps, []);
        assert_eq!(skips(&alone), [("W-40", Skip::NeedsItem)]);
        fake.number("lsa.crashOnAuditFail", 0);
        fake.restarting = vec!["W-50"];
        let waiting = planned(&fake, &["W-40"]);
        assert_eq!(waiting.steps, []);
        assert_eq!(skips(&waiting), [("W-40", Skip::NeedsRestart)]);
        fake.restarting.clear();
        assert_eq!(items(&planned(&fake, &["W-40"])), ["W-40"]);
        let plan = planned(&fake, &["W-40", "W-42"]);
        assert_eq!(items(&plan), ["W-42", "W-40"]);
        assert_eq!(plan.steps[1].after, Some("W-42"));
        fake.failing = vec!["eventLog.security"];
        let plan = planned(&fake, &["W-40", "W-42"]);
        assert_eq!(plan.steps, []);
        assert_eq!(
            skips(&plan),
            [("W-42", Skip::Unreadable), ("W-40", Skip::Unreadable)]
        );
    }

    #[test]
    fn a_digest_follows_every_value_and_only_those() {
        let mut fake = Fake::weak();
        let digest = |fake: &Fake, items: &[&str]| planned(fake, items).digest();
        let first = digest(&fake, &["W-04"]);
        assert_eq!(first.len(), 64);
        assert_eq!(first, digest(&fake, &["W-04"]));
        assert_ne!(first, digest(&fake, &["W-04", "W-08"]));
        // What is only passed over does not count.
        assert_eq!(first, digest(&fake, &["W-04", "W-01"]));
        fake.number("lockout.window", 1200);
        assert_ne!(first, digest(&fake, &["W-04"]));
    }

    #[test]
    fn what_waits_for_a_restart_is_not_good() {
        let mut fake = Fake::weak();
        fake.restarting = vec!["W-50"];
        let mut findings = report(Profile::Server, &[]).findings;
        super::super::mark_pending(&mut findings, &fake);
        let waiting: Vec<_> = findings
            .iter()
            .filter(|finding| finding.status != Status::Good)
            .map(|finding| (finding.id, finding.status, finding.reason))
            .collect();
        assert_eq!(waiting, [("W-50", Status::Manual, Some("pendingRestart"))]);
        // The list names every item whose step takes one.
        for profile in [Profile::Server, Profile::Pc] {
            let all = remediable(profile);
            let mut fake = Fake::weak();
            fake.number("time.ntpClientEnabled", 0);
            for step in plan(&report(profile, &all), &approve(&all), &fake).steps {
                if step.effect == Effect::Restart {
                    assert!(takes_restart(step.item), "{}", step.item);
                }
            }
        }
    }

    #[test]
    fn no_password_expires_the_moment_an_age_is_set() {
        for (age, left) in [(90 * DAY - 1, false), (90 * DAY, true)] {
            let mut fake = Fake::weak();
            fake.password_ages = vec![DAY, age];
            for (profile, item) in [(Profile::Server, "W-09"), (Profile::Pc, "PC-01")] {
                let plan = plan(&report(profile, &[item]), &approve(&[item]), &fake);
                let edits = &plan.steps[0].edits;
                let aged = edits
                    .iter()
                    .any(|edit| edit.change.target.id == "password.maxAge");
                assert_eq!(aged, !left, "{item}");
                let skipped = [(item, Skip::PasswordsWouldExpire)];
                assert_eq!(skips(&plan), skipped[..usize::from(left)], "{item}");
            }
        }
    }

    #[test]
    fn turning_the_lockout_on_does_not_lock_accounts_forever() {
        for items in [&["W-04"][..], &["W-08"], &["W-04", "W-08"]] {
            let mut fake = Fake::weak();
            fake.number("lockout.threshold", 0);
            fake.number("lockout.duration", LOCKED_FOREVER);
            fake.carry_out(&planned(&fake, items));
            assert_eq!(fake.held("lockout.threshold"), 5);
            assert_eq!(fake.held("lockout.duration"), 3600);
        }
        // Chosen while the lockout was on, it is kept.
        let mut fake = Fake::weak();
        fake.number("lockout.threshold", 10);
        fake.number("lockout.duration", LOCKED_FOREVER);
        fake.carry_out(&planned(&fake, &["W-04"]));
        assert_eq!(fake.held("lockout.duration"), LOCKED_FOREVER);
    }

    #[test]
    fn auditing_is_only_added() {
        let mut fake = Fake::weak();
        fake.number("lsa.crashOnAuditFail", 0);
        // Account management wants failures, logon both.
        fake.number("audit.userAccountManagement", 1);
        fake.number("audit.logon", 3);
        fake.number("audit.logoff", 2);
        fake.carry_out(&planned(&fake, &["W-40"]));
        assert_eq!(fake.held("audit.userAccountManagement"), 3);
        assert_eq!(fake.held("audit.logon"), 3);
        assert_eq!(fake.held("audit.logoff"), 3);
        assert_eq!(fake.held("audit.computerAccountManagement"), 2);
    }

    #[test]
    fn a_log_past_what_a_setting_holds_does_not_block_the_others() {
        let mut fake = Fake::weak();
        fake.huge = Some("eventLog.security");
        let plan = planned(&fake, &["W-42"]);
        let changed: Vec<_> = plan.steps[0]
            .edits
            .iter()
            .map(|edit| edit.change.target.id)
            .collect();
        assert_eq!(changed, ["eventLog.application", "eventLog.system"]);
        assert_eq!(skips(&plan), []);
    }

    #[test]
    fn a_log_size_set_by_policy_is_left_to_whoever_set_it() {
        let mut fake = Fake::weak();
        fake.set("probe.securityLogPolicy", Setting::Number(1024));
        let plan = planned(&fake, &["W-42"]);
        let changed: Vec<_> = plan.steps[0]
            .edits
            .iter()
            .map(|edit| edit.change.target.id)
            .collect();
        assert_eq!(changed, ["eventLog.application", "eventLog.system"]);
        assert_eq!(skips(&plan), [("W-42", Skip::PolicyManaged)]);
    }

    #[test]
    fn a_machine_already_shutting_users_out_is_turned_off_too() {
        let mut fake = Fake::weak();
        fake.number("lsa.crashOnAuditFail", 2);
        let plan = planned(&fake, &["W-50"]);
        let edit = &plan.steps[0].edits[0];
        assert_eq!(edit.before, Setting::Number(2));
        assert_eq!(edit.change.setting, Setting::Number(0));
    }

    /// Windows before build 26100 does not list "Access Rights"; writing it
    /// there would fail the whole item.
    #[test]
    fn a_subcategory_this_windows_may_not_have_is_left_out() {
        let mut fake = Fake::weak();
        fake.number("lsa.crashOnAuditFail", 0);
        let changes = |fake: &Fake, build: u32| {
            let mut report = report(Profile::Server, &["W-40"]);
            report.os.build = build;
            let plan = plan(&report, &approve(&["W-40"]), fake);
            plan.steps[0]
                .edits
                .iter()
                .any(|edit| edit.change.target.id == "audit.accessRights")
        };
        assert!(changes(&fake, 26100));
        assert!(!changes(&fake, 20348));
        fake.failing = vec!["audit.accessRights"];
        assert!(!changes(&fake, 26100));
    }
    #[test]
    fn only_listed_services_are_turned_off() {
        let fake = Fake::weak();
        let mut selection = approve(&["W-18"]);
        selection.parameters.services = [
            "UPNPHOST",
            "upnphost",
            "Dnscache",
            "TermService",
            "RemoteRegistry",
        ]
        .map(String::from)
        .to_vec();
        let report = report(Profile::Server, &["W-18"]);
        let plan_of = |selection: &Selection| plan(&report, selection, &fake);
        let plan = plan_of(&selection);
        let changed: Vec<_> = plan.steps[0]
            .edits
            .iter()
            .map(|edit| edit.change.target.id)
            .collect();
        assert_eq!(changed, ["service.upnphost"]);
        assert_eq!(skips(&plan), [("W-18", Skip::ServiceNotAllowed)]);

        selection.parameters.services = vec!["CryptSvc".into()];
        let refused = plan_of(&selection);
        assert_eq!(refused.steps, []);
        assert_eq!(skips(&refused), [("W-18", Skip::ServiceNotAllowed)]);

        selection.parameters.services.clear();
        assert_eq!(
            skips(&plan_of(&selection)),
            [("W-18", Skip::NeedsParameter)]
        );
    }

    #[test]
    fn the_service_list_holds_nothing_the_machine_needs() {
        // The check's list of services that are unnecessary on any machine.
        let check = include_str!("../checks/service.rs");
        let listed = check.split("const UNNECESSARY").nth(1).unwrap();
        let listed = listed.split("];").next().unwrap();
        for name in SERVICE_ALLOWLIST {
            assert!(listed.contains(&format!("\"{name}\"")), "{name}");
            assert!(
                targets::find(&format!("service.{name}")).is_some(),
                "{name}"
            );
        }
        for needed in [
            "CryptSvc",
            "Dhcp",
            "Dnscache",
            "wuauserv",
            "hidserv",
            "TermService",
            "LanmanServer",
            "WinRM",
            "sshd",
            "RemoteRegistry",
            "WZCSVC",
        ] {
            assert!(
                !SERVICE_ALLOWLIST
                    .iter()
                    .any(|name| name.eq_ignore_ascii_case(needed)),
                "{needed}"
            );
        }
    }

    #[test]
    fn a_time_server_is_one_host_and_a_policy_is_not_written_over() {
        for server in ["time.example.org", "ntp", "10.0.0.1", "2001:db8::1"] {
            assert!(valid_time_server(server), "{server}");
        }
        for server in [
            "",
            "a b",
            "a,0x1",
            "a\u{0}",
            "-a.example",
            "a..b",
            "999.999.999.999",
            "http://a",
            &"a".repeat(64),
        ] {
            assert!(!valid_time_server(server), "{server}");
        }
        let fake = Fake::weak();
        let mut selection = approve(&["W-41"]);
        selection.parameters.time_server = Some("a b".into());
        let report = report(Profile::Server, &["W-41"]);
        assert_eq!(
            skips(&plan(&report, &selection, &fake)),
            [("W-41", Skip::NeedsParameter)]
        );
        // A running service has to restart to see new values.
        assert_eq!(planned(&fake, &["W-41"]).steps[0].effect, Effect::Restart);
        let mut fake = Fake::weak();
        fake.set("probe.timePolicyServer", text("dc.example,0x8"));
        assert_eq!(
            skips(&planned(&fake, &["W-41"])),
            [("W-41", Skip::PolicyManaged)]
        );
    }

    #[test]
    fn a_notice_already_shown_is_not_replaced() {
        let fake = Fake::weak();
        let mut report = report(Profile::Server, &["W-57"]);
        let finding = report.findings.iter_mut().find(|f| f.id == "W-57").unwrap();
        // Shown from the older place, which the policy value would hide.
        finding.facts = vec![crate::audit::Fact::new(
            "legalNoticeCaptionSet",
            FactValue::Flag(true),
        )];
        let plan = plan(&report, &approve(&["W-57"]), &fake);
        let changed: Vec<_> = plan.steps[0]
            .edits
            .iter()
            .map(|edit| edit.change.target.id)
            .collect();
        assert_eq!(changed, ["system.legalNoticeText"]);
    }

    #[test]
    fn only_the_server_item_removes_the_stored_password() {
        let report = report(Profile::Pc, &["PC-12"]);
        let plan = plan(&report, &approve(&["PC-12"]), &Fake::weak());
        let changed: Vec<_> = plan.steps[0]
            .edits
            .iter()
            .map(|edit| edit.change.target.id)
            .collect();
        assert_eq!(changed, ["winlogon.autoAdminLogon"]);
    }

    #[test]
    fn no_name_release_is_written_where_both_the_guide_and_windows_read_it() {
        let mut fake = Fake::weak();
        let plan = planned(&fake, &["W-54"]);
        let changed: Vec<_> = plan.steps[0]
            .edits
            .iter()
            .map(|edit| edit.change.target.id)
            .collect();
        assert!(
            changed.contains(&"tcpip.noNameReleaseOnDemand"),
            "{changed:?}"
        );
        assert!(
            changed.contains(&"netbt.noNameReleaseOnDemand"),
            "{changed:?}"
        );
        fake.carry_out(&plan);
        assert_eq!(fake.held("tcpip.noNameReleaseOnDemand"), 1);
        assert_eq!(fake.held("netbt.noNameReleaseOnDemand"), 1);
        assert!(passes("W-54", &fake));
        // Having the Windows value already set does not skip the guide's key.
        let mut fake = Fake::weak();
        fake.number("netbt.noNameReleaseOnDemand", 1);
        let plan = planned(&fake, &["W-54"]);
        let changed: Vec<_> = plan.steps[0]
            .edits
            .iter()
            .map(|edit| edit.change.target.id)
            .collect();
        assert!(changed.contains(&"tcpip.noNameReleaseOnDemand"));
        assert!(!changed.contains(&"netbt.noNameReleaseOnDemand"));
        fake.carry_out(&plan);
        assert_eq!(fake.held("tcpip.noNameReleaseOnDemand"), 1);
        assert_eq!(fake.held("netbt.noNameReleaseOnDemand"), 1);
    }

    #[test]
    fn auditing_waits_for_log_sizes_the_check_could_not_read() {
        let mut fake = Fake::weak();
        fake.number("lsa.crashOnAuditFail", 0);
        let mut report = report(Profile::Server, &["W-40"]);
        let w42 = report.findings.iter_mut().find(|f| f.id == "W-42").unwrap();
        w42.status = Status::Unreadable;
        let alone = plan(&report, &approve(&["W-40"]), &fake);
        assert_eq!(alone.steps, []);
        assert_eq!(skips(&alone), [("W-40", Skip::Unreadable)]);
        let both = plan(&report, &approve(&["W-40", "W-42"]), &fake);
        assert_eq!(both.steps, []);
        assert!(skips(&both).contains(&("W-40", Skip::Unreadable)));
    }

    #[test]
    fn a_missing_ntp_client_enabled_value_is_written_as_on() {
        let mut fake = Fake::weak();
        fake.values.remove("time.ntpClientEnabled");
        let plan = planned(&fake, &["W-41"]);
        let edit = plan.steps[0]
            .edits
            .iter()
            .find(|edit| edit.change.target.id == "time.ntpClientEnabled")
            .unwrap();
        assert_eq!(edit.before, Setting::Missing);
        assert_eq!(edit.change.setting, Setting::Number(1));
        assert_eq!(plan.steps[0].effect, Effect::Restart);
        fake.carry_out(&plan);
        assert_eq!(fake.held("time.ntpClientEnabled"), 1);
        assert!(passes("W-41", &fake));
        // The check treats absence as on.
        let mut missing = Fake::weak();
        missing.values.remove("time.ntpClientEnabled");
        missing.set("time.type", text("NTP"));
        missing.set("time.ntpServer", text("time.example.org,0x8"));
        assert!(passes("W-41", &missing));
    }

    #[test]
    fn values_applying_would_refuse_are_left_out_of_the_plan() {
        let mut fake = Fake::weak();
        let large = "x".repeat(32 * 1024 + 1);
        fake.set("winlogon.autoAdminLogon", text(&large));
        let plan = planned(&fake, &["W-52"]);
        assert_eq!(plan.steps, []);
        assert_eq!(skips(&plan), [("W-52", Skip::Unreadable)]);
        // At the limit it still fits.
        fake.set("winlogon.autoAdminLogon", text(&"x".repeat(32 * 1024)));
        assert_eq!(items(&planned(&fake, &["W-52"])), ["W-52"]);

        let mut fake = Fake::weak();
        fake.number("eventLog.security", 0);
        let plan = planned(&fake, &["W-42"]);
        assert_eq!(plan.steps, []);
        assert_eq!(skips(&plan), [("W-42", Skip::Unreadable)]);

        let mut fake = Fake::weak();
        fake.number("lockout.threshold", 1000);
        let plan = planned(&fake, &["W-04"]);
        assert_eq!(plan.steps, []);
        assert_eq!(skips(&plan), [("W-04", Skip::Unreadable)]);
    }
}
