//! W-38 to W-43, PC-10 and PC-11: updates, antivirus, auditing and event logs.
//!
//! Nothing is looked up online, so "the latest patch" is never decided here.

use std::time::{SystemTime, UNIX_EPOCH};

use super::super::context::{Context, Domain, ServiceState};
use super::super::registry::{self, Read};
use super::super::{Fact, FactValue, Finding, Status};

const DAY_MS: i64 = 86_400_000;
const LEAST_LOG_BYTES: u64 = 10_240 * 1024;

const UPDATE_POLICY: &str = r"SOFTWARE\Policies\Microsoft\Windows\WindowsUpdate\AU";
const VERSION: &str = r"SOFTWARE\Microsoft\Windows NT\CurrentVersion";
const DEFENDER_SIGNATURES: &str = r"SOFTWARE\Microsoft\Windows Defender\Signature Updates";
const TIME_LOCAL: &str = r"SYSTEM\CurrentControlSet\Services\W32Time";
const TIME_POLICY: &str = r"SOFTWARE\Policies\Microsoft\W32Time";
const LOG_POLICY: &str = r"SOFTWARE\Policies\Microsoft\Windows\EventLog";

/// A source, or the Win32 code of why it could not be read.
type Got<T> = Result<T, u32>;

/// One audit category: whether the guide wants successes and failures, and the
/// audit flags of each of its subcategories.
struct Category {
    key: &'static str,
    success: bool,
    failure: bool,
    flags: Got<Vec<u32>>,
}

struct Log {
    key: &'static str,
    name: &'static str,
    max_bytes: Got<u64>,
    /// Set to keep events rather than overwrite the oldest.
    retention: Option<bool>,
}

/// What a look for `Everyone` on a log directory found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Access {
    Open,
    Closed,
    /// There is no such directory.
    Absent,
    Failed(u32),
    /// Not on a fixed drive of this machine, so not opened.
    NotLocal,
}

struct Directory {
    name: String,
    access: Access,
}

struct Time {
    kind: Read<String>,
    servers: Read<String>,
    client: Read<u32>,
}

pub(super) fn server(context: &Context) -> Vec<Finding> {
    let iis = installed(&[context.service("W3SVC"), context.service("FTPSVC")]);
    let today = now_ms().div_euclid(DAY_MS);
    let build = build_text(context);
    vec![
        patching(
            &build,
            &source::last_update(),
            registry::number(UPDATE_POLICY, "NoAutoUpdate"),
            today,
        ),
        antivirus(
            registry::text(DEFENDER_SIGNATURES, "AVSignatureVersion"),
            source::binary_time(DEFENDER_SIGNATURES, "SignaturesLastUpdated"),
            context.service("WinDefend"),
            today,
        ),
        audit_policy(&source::audit_categories(context.elevated)),
        time_sync(&read_time(), context.service("W32Time"), context.domain),
        event_logs(&source::logs()),
        log_access(&source::log_directories(iis == Some(true)), iis),
    ]
}

pub(super) fn pc(context: &Context) -> Vec<Finding> {
    let today = now_ms().div_euclid(DAY_MS);
    vec![
        automatic_updates(
            registry::number(UPDATE_POLICY, "NoAutoUpdate"),
            registry::number(UPDATE_POLICY, "AUOptions"),
            context.service("wuauserv"),
            &source::last_update(),
            today,
        ),
        supported_build(
            context.os.build,
            &build_text(context),
            registry::text(VERSION, "EditionID"),
            today,
        ),
    ]
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_millis() as i64)
}

fn build_text(context: &Context) -> String {
    format!("{}.{}", context.os.build, context.os.revision)
}

/// The value of policy when it is set, else the local one.
fn effective<T>(policy: Read<T>, local: impl FnOnce() -> Read<T>) -> Read<T> {
    match policy {
        Read::Missing => local(),
        other => other,
    }
}

fn read_time() -> Time {
    let parameters = |root: &str| format!(r"{root}\Parameters");
    let client = |root: &str| format!(r"{root}\TimeProviders\NtpClient");
    let text = |name| {
        effective(registry::text(&parameters(TIME_POLICY), name), || {
            registry::text(&parameters(TIME_LOCAL), name)
        })
    };
    Time {
        kind: text("Type"),
        servers: text("NtpServer"),
        client: effective(registry::number(&client(TIME_POLICY), "Enabled"), || {
            registry::number(&client(TIME_LOCAL), "Enabled")
        }),
    }
}

fn number(key: &'static str, value: impl Into<i64>) -> Fact {
    Fact::new(key, FactValue::Number(value.into()))
}

fn flag(key: &'static str, value: bool) -> Fact {
    Fact::new(key, FactValue::Flag(value))
}

fn text(key: &'static str, value: impl Into<String>) -> Fact {
    Fact::new(key, FactValue::Text(value.into()))
}

fn unreadable(id: &'static str, code: u32) -> Finding {
    let finding = Finding::new(id, Status::Unreadable).fact(number("errorCode", code));
    // ERROR_ACCESS_DENIED, ERROR_PRIVILEGE_NOT_HELD.
    if code == 5 || code == 1314 {
        finding.because("needsAdministrator")
    } else {
        finding
    }
}

/// Year, month and day of a day count since 1970-01-01.
fn date(days: i64) -> String {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let day_of_era = z.rem_euclid(146_097);
    let year_of_era =
        (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let shifted = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * shifted + 2) / 5 + 1;
    let month = if shifted < 10 {
        shifted + 3
    } else {
        shifted - 9
    };
    let year = year_of_era + era * 400 + i64::from(month <= 2);
    format!("{year:04}-{month:02}-{day:02}")
}

fn dated(
    finding: Finding,
    key: &'static str,
    age_key: &'static str,
    ms: i64,
    today: i64,
) -> Finding {
    let day = ms.div_euclid(DAY_MS);
    finding
        .fact(text(key, date(day)))
        .fact(number(age_key, (today - day).max(0)))
}

fn update_facts(finding: Finding, last: &Got<Option<i64>>, today: i64) -> Finding {
    match last {
        Ok(Some(ms)) => dated(finding, "lastUpdateDate", "daysSinceUpdate", *ms, today),
        Ok(None) => finding.fact(Fact::new("lastUpdateDate", FactValue::Missing)),
        Err(code) => finding.fact(number("errorCode", *code)),
    }
}

/// Whether patching follows a procedure is for the owner to say.
fn patching(build: &str, last: &Got<Option<i64>>, disabled: Read<u32>, today: i64) -> Finding {
    let finding = if last.is_err() || matches!(disabled, Read::Failed(_)) {
        Finding::new("W-38", Status::Unreadable).partial()
    } else {
        Finding::new("W-38", Status::Manual)
    };
    let finding = finding
        .because("patchProcedureNeedsReview")
        .fact(text("osBuild", build))
        .fact(flag("automaticUpdatesOff", disabled == Read::Value(1)));
    update_facts(finding, last, today)
}

/// The guide wants updates installed, set to automatic and managed; only their
/// being switched off can be judged here.
fn automatic_updates(
    disabled: Read<u32>,
    option: Read<u32>,
    service: ServiceState,
    last: &Got<Option<i64>>,
    today: i64,
) -> Finding {
    let off = disabled == Read::Value(1)
        || matches!(
            service,
            ServiceState::Absent | ServiceState::Stopped { disabled: true }
        );
    let unread =
        matches!(disabled, Read::Failed(_)) || service == ServiceState::Unreadable || last.is_err();
    let finding = if off {
        Finding::new("PC-10", Status::Vulnerable).because("automaticUpdatesOff")
    } else if unread {
        Finding::new("PC-10", Status::Unreadable)
    } else {
        Finding::new("PC-10", Status::Manual).because("patchProcedureNeedsReview")
    };
    let finding = if unread { finding.partial() } else { finding };
    let finding = finding.fact(flag("automaticUpdatesOff", off));
    let finding = match option {
        Read::Value(option) => finding.fact(number("automaticUpdateOption", option)),
        _ => finding,
    };
    update_facts(finding, last, today)
}

/// Whether the engine is current cannot be known without going online.
fn antivirus(
    version: Read<String>,
    updated: Read<i64>,
    defender: ServiceState,
    today: i64,
) -> Finding {
    let unread = matches!(version, Read::Failed(_))
        || matches!(updated, Read::Failed(_))
        || defender == ServiceState::Unreadable;
    let finding = if unread {
        Finding::new("W-39", Status::Unreadable).partial()
    } else {
        Finding::new("W-39", Status::Manual)
    };
    let mut finding = finding
        .because("antivirusUpdateNeedsReview")
        .fact(flag("defenderRunning", defender == ServiceState::Running));
    if let Read::Value(version) = version {
        finding = finding.fact(text("defenderSignatureVersion", version));
    }
    if let Read::Value(ms) = updated {
        finding = dated(
            finding,
            "defenderSignatureDate",
            "defenderSignatureAgeDays",
            ms,
            today,
        );
    }
    finding
}

/// A category wholly audited is good and one not audited at all is vulnerable.
/// Between the two, the basic policy the guide describes does not say.
fn audit_policy(categories: &[Category]) -> Finding {
    let mut missing = false;
    let mut some = false;
    let mut error = None;
    let mut read = false;
    let mut facts = Vec::new();
    for category in categories {
        let flags = match &category.flags {
            Ok(flags) if !flags.is_empty() => flags,
            Ok(_) => {
                error = Some(13);
                continue;
            }
            Err(code) => {
                error = Some(*code);
                continue;
            }
        };
        read = true;
        let total = flags.len();
        let mut shown = Vec::new();
        // POLICY_AUDIT_EVENT_SUCCESS and _FAILURE.
        for (wanted, bit, mark) in [(category.success, 1, "S"), (category.failure, 2, "F")] {
            let count = flags.iter().filter(|flags| *flags & bit != 0).count();
            shown.push(format!("{mark} {count}/{total}"));
            missing |= wanted && count == 0;
            some |= wanted && count < total;
        }
        facts.push(text(category.key, shown.join(", ")));
    }
    let mut finding = match (missing, error) {
        (true, _) => Finding::new("W-40", Status::Vulnerable),
        (false, Some(code)) => unreadable("W-40", code),
        (false, None) if some => {
            Finding::new("W-40", Status::Manual).because("auditSubcategoriesPartial")
        }
        (false, None) => Finding::new("W-40", Status::Good),
    };
    if error.is_some() && read {
        finding = finding.partial();
    }
    finding.facts.extend(facts);
    finding
}

fn time_sync(time: &Time, service: ServiceState, domain: Domain) -> Finding {
    let kind = match &time.kind {
        Read::Value(kind) => kind,
        Read::Missing => {
            return Finding::new("W-41", Status::Manual).because("timeSettingsAbsent");
        }
        Read::Failed(code) => return unreadable("W-41", *code),
    };
    let is = |name: &str| kind.eq_ignore_ascii_case(name);
    // "host,0x9 host,0x8"
    let servers: Vec<String> = match &time.servers {
        Read::Value(servers) => servers
            .split_whitespace()
            .filter_map(|entry| entry.split(',').next())
            .filter(|host| !host.is_empty())
            .map(str::to_owned)
            .collect(),
        _ => Vec::new(),
    };
    let disabled = service == ServiceState::Stopped { disabled: true };
    let finding = if is("NoSync") {
        Finding::new("W-41", Status::Vulnerable).because("timeSyncOff")
    } else if disabled {
        Finding::new("W-41", Status::Vulnerable).because("timeServiceDisabled")
    } else if time.client == Read::Value(0) {
        Finding::new("W-41", Status::Vulnerable).because("timeClientOff")
    } else if is("NTP") && !matches!(time.servers, Read::Failed(_)) && servers.is_empty() {
        Finding::new("W-41", Status::Vulnerable).because("noTimeServer")
    } else if service == ServiceState::Unreadable
        || matches!(time.client, Read::Failed(_))
        || matches!(time.servers, Read::Failed(_))
    {
        Finding::new("W-41", Status::Unreadable).partial()
    } else if !(is("NTP") || is("NT5DS") || is("AllSync")) {
        Finding::new("W-41", Status::Manual).because("unknownTimeSyncType")
    } else if is("NT5DS") && domain == Domain::Standalone {
        Finding::new("W-41", Status::Manual).because("domainTimeWithoutDomain")
    } else if service == ServiceState::Absent {
        // Another program may keep the time.
        Finding::new("W-41", Status::Manual).because("timeServiceAbsent")
    } else if matches!(service, ServiceState::Stopped { .. }) {
        Finding::new("W-41", Status::Manual).because("timeServiceStopped")
    } else {
        Finding::new("W-41", Status::Good)
    };
    let finding = finding
        .fact(text("timeSyncType", kind.clone()))
        .fact(flag("timeServiceRunning", service == ServiceState::Running));
    if servers.is_empty() {
        finding
    } else {
        finding.fact(Fact::sensitive("timeServers", FactValue::List(servers)))
    }
}

/// Only the size is judged: Windows has no "keep for 90 days" setting since 2008.
fn event_logs(logs: &[Log]) -> Finding {
    let small = logs
        .iter()
        .any(|log| matches!(log.max_bytes, Ok(bytes) if bytes < LEAST_LOG_BYTES));
    let error = logs.iter().find_map(|log| log.max_bytes.as_ref().err());
    let mut finding = match error {
        _ if small => Finding::new("W-42", Status::Vulnerable),
        Some(code) => unreadable("W-42", *code),
        None => Finding::new("W-42", Status::Good),
    };
    if error.is_some() && logs.iter().any(|log| log.max_bytes.is_ok()) {
        finding = finding.partial();
    }
    if finding.reason.is_none() {
        finding = finding.because("retentionNotJudged");
    }
    for log in logs {
        if let Ok(bytes) = log.max_bytes {
            finding = finding.fact(number(log.key, (bytes / 1024) as i64));
        }
    }
    let kept = logs
        .iter()
        .filter(|log| log.retention == Some(true))
        .map(|log| log.name.to_owned())
        .collect();
    finding.fact(Fact::new("logsNotOverwritten", FactValue::List(kept)))
}

/// Whether any of the services is there; `None` when that cannot be told.
fn installed(services: &[ServiceState]) -> Option<bool> {
    if services
        .iter()
        .any(|s| !matches!(s, ServiceState::Absent | ServiceState::Unreadable))
    {
        Some(true)
    } else if services.contains(&ServiceState::Unreadable) {
        None
    } else {
        Some(false)
    }
}

/// The three main logs and the other classic ones registered with the service.
fn log_names(subkeys: Vec<String>) -> Vec<String> {
    const MOST_LOGS: usize = 64;
    let mut names = ["Application", "Security", "System"]
        .map(str::to_owned)
        .to_vec();
    for name in subkeys.into_iter().take(MOST_LOGS) {
        // The service's own keys are no logs, and `State` cannot even be opened.
        let own = ["State", "Parameters"]
            .iter()
            .any(|own| own.eq_ignore_ascii_case(&name));
        if !own && !names.iter().any(|known| known.eq_ignore_ascii_case(&name)) {
            names.push(name);
        }
    }
    names
}

/// The fixed directories and those the log files are really in, once each, with
/// whether they may be opened.
fn log_targets(
    fixed: &[String],
    files: &[String],
    local: impl Fn(&str) -> bool,
) -> Vec<(String, bool)> {
    let parents = files.iter().filter_map(|file| {
        let (parent, _) = file.rsplit_once('\\')?;
        // A file at the root of a drive.
        Some(if parent.ends_with(':') {
            format!(r"{parent}\")
        } else {
            parent.to_owned()
        })
    });
    let mut targets: Vec<(String, bool)> = Vec::new();
    for directory in fixed.iter().cloned().chain(parents) {
        if !targets
            .iter()
            .any(|(known, _)| known.to_lowercase() == directory.to_lowercase())
        {
            let may_open = local(&directory);
            targets.push((directory, may_open));
        }
    }
    targets
}

/// `iis` is whether a web or FTP server is installed: where it logs is set in a
/// file that is not read, so only the default place is checked.
fn log_access(directories: &[Directory], iis: Option<bool>) -> Finding {
    let named = |wanted: fn(Access) -> bool| -> Vec<String> {
        directories
            .iter()
            .filter(|directory| wanted(directory.access))
            .map(|directory| directory.name.clone())
            .collect()
    };
    let open = named(|access| access == Access::Open);
    let unread = named(|access| matches!(access, Access::Failed(_) | Access::NotLocal));
    let checked = named(|access| matches!(access, Access::Open | Access::Closed));
    let error = directories.iter().find_map(|d| match d.access {
        Access::Failed(code) => Some(code),
        _ => None,
    });
    let remote = directories.iter().any(|d| d.access == Access::NotLocal);
    let finding = if !open.is_empty() {
        Finding::new("W-43", Status::Vulnerable)
    } else if let Some(code) = error {
        unreadable("W-43", code)
    } else if remote {
        Finding::new("W-43", Status::Unreadable).because("networkLogPathNotRead")
    } else if iis.is_none() || checked.is_empty() {
        Finding::new("W-43", Status::Unreadable)
    } else if iis == Some(true) {
        Finding::new("W-43", Status::Manual)
    } else {
        Finding::new("W-43", Status::Good)
    };
    let finding = if finding.reason.is_none() && iis == Some(true) {
        finding.because("iisLogLocationNotRead")
    } else {
        finding
    };
    let incomplete = !unread.is_empty() || iis.is_none();
    let finding = if incomplete && !checked.is_empty() {
        finding.partial()
    } else {
        finding
    };
    let list = |key, names| Fact::sensitive(key, FactValue::List(names));
    finding
        .fact(list("everyoneLogDirectories", open))
        .fact(list("unreadLogDirectories", unread))
        .fact(list("checkedLogDirectories", checked))
}

/// Last day of security updates, from Microsoft's lifecycle pages.
fn support_end(build: u32, edition: Edition) -> Option<(i64, i64, i64)> {
    use Edition::{Consumer, Enterprise, IotLtsc, Ltsc};
    Some(match (build, edition) {
        (10240, Ltsc | IotLtsc) => (2025, 10, 14),
        (10240, Consumer | Enterprise) => (2017, 5, 9),
        (10586, Consumer | Enterprise) => (2017, 10, 10),
        (14393, Ltsc | IotLtsc) => (2026, 10, 13),
        (14393, Consumer) => (2018, 4, 10),
        (14393, Enterprise) => (2019, 4, 9),
        (15063, Consumer) => (2018, 10, 9),
        (15063, Enterprise) => (2019, 10, 8),
        (16299, Consumer) => (2019, 4, 9),
        (16299, Enterprise) => (2020, 10, 13),
        (17134, Consumer) => (2019, 11, 12),
        (17134, Enterprise) => (2021, 5, 11),
        (17763, Ltsc | IotLtsc) => (2029, 1, 9),
        (17763, Consumer) => (2020, 11, 10),
        (17763, Enterprise) => (2021, 5, 11),
        (18362, Consumer | Enterprise) => (2020, 12, 8),
        (18363, Consumer) => (2021, 5, 11),
        (18363, Enterprise) => (2022, 5, 10),
        (19041, Consumer | Enterprise) => (2021, 12, 14),
        (19042, Consumer) => (2022, 5, 10),
        (19042, Enterprise) => (2023, 5, 9),
        (19043, Consumer | Enterprise) => (2022, 12, 13),
        (19044, Consumer) => (2023, 6, 13),
        (19044, Enterprise) => (2024, 6, 11),
        (19044, Ltsc) => (2027, 1, 12),
        (19044, IotLtsc) => (2032, 1, 13),
        (19045, Consumer | Enterprise) => (2025, 10, 14),
        (22000, Consumer) => (2023, 10, 10),
        (22000, Enterprise) => (2024, 10, 8),
        (22621, Consumer) => (2024, 10, 8),
        (22621, Enterprise) => (2025, 10, 14),
        (22631, Consumer) => (2025, 11, 11),
        (22631, Enterprise) => (2026, 11, 10),
        (26100, Consumer) => (2026, 10, 13),
        (26100, Enterprise) => (2027, 10, 12),
        (26100, Ltsc) => (2029, 10, 9),
        (26100, IotLtsc) => (2034, 10, 10),
        (26200, Consumer) => (2027, 10, 12),
        (26200, Enterprise) => (2028, 10, 10),
        (26300, Consumer) => (2028, 10, 10),
        (26300, Enterprise) => (2029, 10, 9),
        (28000, Consumer) => (2028, 3, 14),
        (28000, Enterprise) => (2029, 3, 13),
        _ => return None,
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Edition {
    Consumer,
    Enterprise,
    Ltsc,
    IotLtsc,
}

fn edition(id: &str) -> Option<Edition> {
    Some(match id {
        "Core"
        | "CoreN"
        | "CoreSingleLanguage"
        | "CoreCountrySpecific"
        | "Professional"
        | "ProfessionalN"
        | "ProfessionalWorkstation"
        | "ProfessionalWorkstationN"
        | "ProfessionalEducation"
        | "ProfessionalEducationN" => Edition::Consumer,
        "Enterprise" | "EnterpriseN" | "Education" | "EducationN" | "IoTEnterprise" => {
            Edition::Enterprise
        }
        "EnterpriseS" | "EnterpriseSN" => Edition::Ltsc,
        "IoTEnterpriseS" => Edition::IotLtsc,
        _ => return None,
    })
}

/// Days since 1970-01-01.
fn day_number((year, month, day): (i64, i64, i64)) -> i64 {
    let year = year - i64::from(month <= 2);
    let era = year.div_euclid(400);
    let year_of_era = year.rem_euclid(400);
    let day_of_year = (153 * ((month + 9) % 12) + 2) / 5 + day - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era * 146_097 + day_of_era - 719_468
}

fn supported_build(build: u32, shown: &str, id: Read<String>, today: i64) -> Finding {
    let id = match id {
        Read::Value(id) => id,
        Read::Missing => return Finding::new("PC-11", Status::Manual).because("buildNotInTable"),
        Read::Failed(code) => return unreadable("PC-11", code),
    };
    if build == 0 {
        return Finding::new("PC-11", Status::Unreadable);
    }
    let class = edition(&id);
    let end = class.and_then(|class| support_end(build, class));
    let finding = if id.starts_with("Server") {
        Finding::new("PC-11", Status::NotApplicable)
    } else {
        match end {
            None => Finding::new("PC-11", Status::Manual).because("buildNotInTable"),
            Some(end) if today <= day_number(end) => {
                Finding::new("PC-11", Status::Good).because("updateLevelNotChecked")
            }
            // Paid updates may still cover these; that cannot be seen offline.
            Some(_)
                if build == 19045
                    || (matches!(build, 10240 | 14393)
                        && matches!(class, Some(Edition::Ltsc | Edition::IotLtsc))) =>
            {
                Finding::new("PC-11", Status::Manual).because("extendedUpdatesPossible")
            }
            Some(_) => Finding::new("PC-11", Status::Vulnerable).because("supportEnded"),
        }
    };
    let finding = finding
        .fact(text("osBuild", shown))
        .fact(text("osEdition", id));
    match end {
        Some(end) => finding.fact(text("supportEnds", date(day_number(end)))),
        None => finding,
    }
}

/// Reads of the registry, the audit policy, the event log service and DACLs.
pub(in crate::audit) mod source {
    use std::ffi::c_void;
    use std::os::windows::fs::MetadataExt;
    use std::path::Path;
    use std::ptr::null_mut;

    use windows::Win32::Foundation::{
        CloseHandle, ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND, ERROR_SUCCESS, GetLastError,
        HANDLE, HLOCAL, LUID, LocalFree,
    };
    use windows::Win32::Security::Authentication::Identity::{
        AUDIT_POLICY_INFORMATION, Audit_AccountLogon, Audit_AccountManagement,
        Audit_DirectoryServiceAccess, Audit_Logon, Audit_PolicyChange, Audit_PrivilegeUse,
        AuditEnumerateSubCategories, AuditFree, AuditQuerySystemPolicy,
    };
    use windows::Win32::Security::Authorization::{GetNamedSecurityInfoW, SE_FILE_OBJECT};
    use windows::Win32::Security::{
        ACCESS_ALLOWED_ACE, ACE_HEADER, ACL, AdjustTokenPrivileges, DACL_SECURITY_INFORMATION,
        GetAce, IsWellKnownSid, LUID_AND_ATTRIBUTES, LookupPrivilegeValueW, PSECURITY_DESCRIPTOR,
        PSID, SE_PRIVILEGE_ENABLED, SE_SECURITY_NAME, TOKEN_ADJUST_PRIVILEGES, TOKEN_PRIVILEGES,
        TOKEN_QUERY, WinWorldSid,
    };
    use windows::Win32::Storage::FileSystem::GetDriveTypeW;
    use windows::Win32::System::Environment::ExpandEnvironmentStringsW;
    use windows::Win32::System::EventLog::{
        EVT_CHANNEL_CONFIG_PROPERTY_ID, EVT_HANDLE, EVT_VARIANT,
        EvtChannelLoggingConfigLogFilePath, EvtChannelLoggingConfigMaxSize,
        EvtChannelLoggingConfigRetention, EvtClose, EvtGetChannelConfigProperty,
        EvtOpenChannelConfig,
    };
    use windows::Win32::System::Registry::{HKEY_LOCAL_MACHINE, RRF_RT_REG_BINARY, RegGetValueW};
    use windows::Win32::System::SystemInformation::GetSystemDirectoryW;
    use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
    use windows::core::{GUID, PCWSTR};

    use super::super::super::registry::{self, Read};
    use super::{Access, Category, Directory, Got, LOG_POLICY, Log, log_names, log_targets};
    use crate::util::{from_wide, ticks_to_unix_ms, wide};

    const PACKAGES: &str =
        r"SOFTWARE\Microsoft\Windows\CurrentVersion\Component Based Servicing\Packages";
    const MOST_PACKAGES: usize = 5000;
    const CLASSIC_LOGS: &str = r"SYSTEM\CurrentControlSet\Services\EventLog";
    const ERROR_FILE_NOT_FOUND_CODE: u32 = 2;
    const ERROR_EVT_CHANNEL_NOT_FOUND: u32 = 15007;

    /// When the newest update package was installed, in Unix ms.
    pub(super) fn last_update() -> Got<Option<i64>> {
        let names = match registry::subkeys(PACKAGES) {
            Read::Value(names) => names,
            Read::Missing => return Ok(None),
            Read::Failed(code) => return Err(code),
        };
        let mut newest = None;
        let mut failed = None;
        for name in names
            .iter()
            .filter(|name| name.starts_with("Package_for_"))
            .take(MOST_PACKAGES)
        {
            let path = format!(r"{PACKAGES}\{name}");
            let part = |value| registry::number(&path, value);
            match (part("InstallTimeHigh"), part("InstallTimeLow")) {
                (Read::Value(high), Read::Value(low)) => {
                    let ticks = (u64::from(high) << 32 | u64::from(low)) as i64;
                    newest = newest.max(Some(ticks_to_unix_ms(ticks)));
                }
                (Read::Failed(code), _) | (_, Read::Failed(code)) => failed = Some(code),
                _ => {}
            }
        }
        match (newest, failed) {
            (None, Some(code)) => Err(code),
            (newest, _) => Ok(newest.filter(|ms| *ms > 0)),
        }
    }

    /// A FILETIME stored as eight bytes, in Unix ms.
    pub(super) fn binary_time(path: &str, name: &str) -> Read<i64> {
        let (path, name) = (wide(path), wide(name));
        let mut data = [0u8; 8];
        let mut size = data.len() as u32;
        let code = unsafe {
            RegGetValueW(
                HKEY_LOCAL_MACHINE,
                PCWSTR(path.as_ptr()),
                PCWSTR(name.as_ptr()),
                RRF_RT_REG_BINARY,
                None,
                Some(data.as_mut_ptr().cast()),
                Some(&mut size),
            )
        };
        if code == ERROR_FILE_NOT_FOUND || code == ERROR_PATH_NOT_FOUND {
            Read::Missing
        } else if code != ERROR_SUCCESS {
            Read::Failed(code.0)
        } else if size != 8 {
            Read::Failed(13)
        } else {
            Read::Value(ticks_to_unix_ms(i64::from_le_bytes(data)))
        }
    }

    /// Turns on the security-log privilege an elevated token holds but leaves
    /// off, and turns it off again when dropped.
    pub(in crate::audit) struct Privilege {
        token: HANDLE,
        previous: TOKEN_PRIVILEGES,
    }

    impl Privilege {
        pub(in crate::audit) fn security() -> Option<Self> {
            let mut token = HANDLE::default();
            unsafe {
                OpenProcessToken(
                    GetCurrentProcess(),
                    TOKEN_ADJUST_PRIVILEGES | TOKEN_QUERY,
                    &mut token,
                )
            }
            .ok()?;
            let mut guard = Self {
                token,
                previous: TOKEN_PRIVILEGES::default(),
            };
            let mut luid = LUID::default();
            unsafe { LookupPrivilegeValueW(PCWSTR::null(), SE_SECURITY_NAME, &mut luid) }.ok()?;
            let wanted = TOKEN_PRIVILEGES {
                PrivilegeCount: 1,
                Privileges: [LUID_AND_ATTRIBUTES {
                    Luid: luid,
                    Attributes: SE_PRIVILEGE_ENABLED,
                }],
            };
            let mut needed = 0u32;
            unsafe {
                AdjustTokenPrivileges(
                    guard.token,
                    false,
                    Some(&wanted),
                    size_of::<TOKEN_PRIVILEGES>() as u32,
                    Some(&mut guard.previous),
                    Some(&mut needed),
                )
            }
            .ok()?;
            Some(guard)
        }
    }

    impl Drop for Privilege {
        fn drop(&mut self) {
            unsafe {
                // Nothing to undo when the privilege was already on or absent.
                if self.previous.PrivilegeCount != 0 {
                    let _ = AdjustTokenPrivileges(
                        self.token,
                        false,
                        Some(&self.previous),
                        0,
                        None,
                        None,
                    );
                }
                let _ = CloseHandle(self.token);
            }
        }
    }

    struct AuditBuffer<T>(*mut T);

    impl<T> Drop for AuditBuffer<T> {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe { AuditFree(self.0.cast()) };
            }
        }
    }

    fn last_error() -> u32 {
        unsafe { GetLastError() }.0
    }

    fn subcategory_flags(category: &GUID) -> Got<Vec<u32>> {
        let mut list = AuditBuffer::<GUID>(null_mut());
        let mut count = 0u32;
        if !unsafe { AuditEnumerateSubCategories(Some(category), false, &mut list.0, &mut count) }
            || list.0.is_null()
        {
            return Err(last_error());
        }
        let subcategories = unsafe { std::slice::from_raw_parts(list.0, count as usize) };
        let mut policy = AuditBuffer::<AUDIT_POLICY_INFORMATION>(null_mut());
        if !unsafe { AuditQuerySystemPolicy(subcategories, &mut policy.0) } || policy.0.is_null() {
            return Err(last_error());
        }
        Ok(
            unsafe { std::slice::from_raw_parts(policy.0, count as usize) }
                .iter()
                .map(|entry| entry.AuditingInformation)
                .collect(),
        )
    }

    /// The categories the guide recommends auditing.
    pub(super) fn audit_categories(elevated: bool) -> Vec<Category> {
        let _privilege = elevated.then(Privilege::security).flatten();
        [
            (
                "auditAccountManagement",
                Audit_AccountManagement,
                false,
                true,
            ),
            ("auditAccountLogon", Audit_AccountLogon, true, true),
            ("auditPrivilegeUse", Audit_PrivilegeUse, true, true),
            (
                "auditDirectoryAccess",
                Audit_DirectoryServiceAccess,
                false,
                true,
            ),
            ("auditLogon", Audit_Logon, true, true),
            ("auditPolicyChange", Audit_PolicyChange, true, true),
        ]
        .into_iter()
        .map(|(key, guid, success, failure)| Category {
            key,
            success,
            failure,
            flags: subcategory_flags(&guid),
        })
        .collect()
    }

    pub(in crate::audit) struct Channel(pub(in crate::audit) EVT_HANDLE);

    impl Drop for Channel {
        fn drop(&mut self) {
            unsafe {
                let _ = EvtClose(self.0);
            }
        }
    }

    /// The Win32 code inside an HRESULT.
    fn code(error: windows::core::Error) -> u32 {
        error.code().0 as u32 & 0xffff
    }

    pub(in crate::audit) fn property(
        channel: &Channel,
        id: EVT_CHANNEL_CONFIG_PROPERTY_ID,
    ) -> Got<EVT_VARIANT> {
        let mut value = EVT_VARIANT::default();
        let mut used = 0u32;
        unsafe {
            EvtGetChannelConfigProperty(
                channel.0,
                id,
                0,
                size_of::<EVT_VARIANT>() as u32,
                Some(&mut value),
                &mut used,
            )
        }
        .map_err(code)?;
        Ok(value)
    }

    fn log(key: &'static str, name: &'static str) -> Log {
        let path = wide(name);
        let channel = unsafe { EvtOpenChannelConfig(None, PCWSTR(path.as_ptr()), 0) }
            .map(Channel)
            .map_err(code);
        let read = |id| {
            channel
                .as_ref()
                .map_err(|code| *code)
                .and_then(|c| property(c, id))
        };
        // EvtVarTypeUInt64 is 10 and EvtVarTypeBoolean is 13.
        let configured = read(EvtChannelLoggingConfigMaxSize).and_then(|value| {
            if value.Type == 10 {
                Ok(unsafe { value.Anonymous.UInt64Val })
            } else {
                Err(13)
            }
        });
        let retention = read(EvtChannelLoggingConfigRetention)
            .ok()
            .filter(|value| value.Type == 13)
            .map(|value| unsafe { value.Anonymous.BooleanVal }.as_bool());
        // A policy overrides the channel; it counts in KB.
        let max_bytes = match registry::number(&format!(r"{LOG_POLICY}\{name}"), "MaxSize") {
            Read::Value(kilobytes) => Ok(u64::from(kilobytes) * 1024),
            Read::Missing => configured,
            Read::Failed(code) => Err(code),
        };
        Log {
            key,
            name,
            max_bytes,
            retention,
        }
    }

    pub(super) fn logs() -> [Log; 3] {
        [
            log("applicationLogMaxKb", "Application"),
            log("securityLogMaxKb", "Security"),
            log("systemLogMaxKb", "System"),
        ]
    }

    /// Whether any entry of the directory's DACL allows `Everyone` something.
    fn everyone(path: &str) -> Access {
        let path = wide(path);
        let mut acl: *mut ACL = null_mut();
        let mut descriptor = PSECURITY_DESCRIPTOR::default();
        let status = unsafe {
            GetNamedSecurityInfoW(
                PCWSTR(path.as_ptr()),
                SE_FILE_OBJECT,
                DACL_SECURITY_INFORMATION,
                None,
                None,
                Some(&mut acl),
                None,
                &mut descriptor,
            )
        };
        if status == ERROR_FILE_NOT_FOUND || status == ERROR_PATH_NOT_FOUND {
            return Access::Absent;
        }
        if status != ERROR_SUCCESS {
            return Access::Failed(status.0);
        }
        // No list at all lets everyone do everything.
        let allowed = if acl.is_null() {
            Ok(true)
        } else {
            (0..u32::from(unsafe { (*acl).AceCount })).try_fold(false, |found, index| {
                let mut ace: *mut c_void = null_mut();
                unsafe { GetAce(acl, index, &mut ace) }.map_err(code)?;
                // ACCESS_ALLOWED_ACE_TYPE
                if unsafe { (*ace.cast::<ACE_HEADER>()).AceType } != 0 {
                    return Ok::<_, u32>(found);
                }
                let ace = ace.cast::<ACCESS_ALLOWED_ACE>();
                let sid = PSID(unsafe { &raw mut (*ace).SidStart }.cast());
                Ok(found || unsafe { IsWellKnownSid(sid, WinWorldSid) }.as_bool())
            })
        };
        unsafe {
            LocalFree(Some(HLOCAL(descriptor.0)));
        }
        match allowed {
            Ok(true) => Access::Open,
            Ok(false) => Access::Closed,
            Err(code) => Access::Failed(code),
        }
    }

    fn expand(text: &str) -> Option<String> {
        let source = wide(text);
        let mut buffer = [0u16; 1024];
        let length =
            unsafe { ExpandEnvironmentStringsW(PCWSTR(source.as_ptr()), Some(&mut buffer)) };
        (length > 0 && length as usize <= buffer.len()).then(|| from_wide(&buffer))
    }

    /// A path on a fixed drive with no link on the way: anything else may lead
    /// to a share that never answers.
    fn local(path: &str) -> bool {
        const DRIVE_FIXED: u32 = 3;
        const REPARSE_POINT: u32 = 0x400;
        let bytes = path.as_bytes();
        if bytes.len() < 3 || !bytes[0].is_ascii_alphabetic() || &bytes[1..3] != b":\\" {
            return false;
        }
        let root = wide(&path[..3]);
        if unsafe { GetDriveTypeW(PCWSTR(root.as_ptr())) } != DRIVE_FIXED {
            return false;
        }
        // From the drive downwards, so that nothing is reached through a link.
        let mut ancestors: Vec<_> = Path::new(path).ancestors().collect();
        ancestors.reverse();
        ancestors.into_iter().skip(1).all(|part| {
            std::fs::symlink_metadata(part)
                .map_or(true, |data| data.file_attributes() & REPARSE_POINT == 0)
        })
    }

    /// The file a log is written to, from its channel configuration.
    fn channel_file(name: &str) -> Got<String> {
        let path = wide(name);
        let channel = unsafe { EvtOpenChannelConfig(None, PCWSTR(path.as_ptr()), 0) }
            .map(Channel)
            .map_err(code)?;
        let get = |size, buffer, used: &mut u32| unsafe {
            EvtGetChannelConfigProperty(
                channel.0,
                EvtChannelLoggingConfigLogFilePath,
                0,
                size,
                buffer,
                used,
            )
        };
        let mut used = 0u32;
        // The first call only says how much room the string needs.
        if let Err(error) = get(0, None, &mut used)
            && used == 0
        {
            return Err(code(error));
        }
        let mut buffer = vec![0u64; (used as usize).div_ceil(8)];
        let value = buffer.as_mut_ptr().cast::<EVT_VARIANT>();
        get((buffer.len() * 8) as u32, Some(value), &mut used).map_err(code)?;
        // EvtVarTypeString
        let value = unsafe { &*value };
        if value.Type != 1 {
            return Err(13);
        }
        unsafe { value.Anonymous.StringVal.to_string() }.map_err(|_| 13)
    }

    /// The directories the guide names, the default one of IIS when it is
    /// installed, and wherever the classic logs have been put.
    pub(super) fn log_directories(iis: bool) -> Vec<Directory> {
        let mut failed = Vec::new();
        let mut fail = |name: &str, code| {
            failed.push(Directory {
                name: name.to_owned(),
                access: Access::Failed(code),
            });
        };

        let mut fixed = Vec::new();
        let mut system = [0u16; 260];
        let length = unsafe { GetSystemDirectoryW(Some(&mut system)) } as usize;
        if length > 0 && length < system.len() {
            let system = String::from_utf16_lossy(&system[..length]);
            for name in [r"config", r"LogFiles", r"winevt\Logs"] {
                fixed.push(format!(r"{system}\{name}"));
            }
        } else {
            fail("System32", last_error());
        }
        if iis {
            fixed.extend(expand(r"%SystemDrive%\inetpub\logs\LogFiles"));
        }

        let subkeys = match registry::subkeys(CLASSIC_LOGS) {
            Read::Value(found) => found,
            Read::Missing => Vec::new(),
            Read::Failed(code) => {
                fail("EventLog", code);
                Vec::new()
            }
        };
        let names = log_names(subkeys);

        let mut files = Vec::new();
        for name in &names {
            // A policy moves the file without the channel saying so.
            match registry::text(&format!(r"{LOG_POLICY}\{name}"), "File") {
                Read::Value(file) if !file.is_empty() => {
                    files.push(expand(&file).unwrap_or(file));
                }
                Read::Value(_) | Read::Missing => {}
                Read::Failed(code) => fail(name, code),
            }
            match channel_file(name) {
                Ok(file) => files.push(expand(&file).unwrap_or(file)),
                // A key without a channel writes no log.
                Err(ERROR_FILE_NOT_FOUND_CODE | ERROR_EVT_CHANNEL_NOT_FOUND) => {}
                Err(code) => fail(name, code),
            }
        }

        log_targets(&fixed, &files, local)
            .into_iter()
            .map(|(name, may_open)| Directory {
                access: if may_open {
                    everyone(&name)
                } else {
                    Access::NotLocal
                },
                name,
            })
            .chain(failed)
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RUNNING: ServiceState = ServiceState::Running;
    const STOPPED: ServiceState = ServiceState::Stopped { disabled: false };
    const OFF: ServiceState = ServiceState::Stopped { disabled: true };

    #[test]
    fn days_and_dates_round_trip_across_leap_years() {
        for (parts, days, shown) in [
            ((1970, 1, 1), 0, "1970-01-01"),
            ((2000, 2, 29), 11_016, "2000-02-29"),
            ((2026, 12, 25), 20_812, "2026-12-25"),
        ] {
            assert_eq!(day_number(parts), days);
            assert_eq!(date(days), shown);
        }
    }

    #[test]
    fn a_build_is_good_through_its_last_day_of_support() {
        let today = |parts| day_number(parts);
        let pro = || Read::Value("Professional".to_owned());
        let found = |build, id: Read<String>, now| supported_build(build, "x", id, now).status;
        assert_eq!(found(26100, pro(), today((2026, 10, 13))), Status::Good);
        assert_eq!(
            found(26100, pro(), today((2026, 10, 14))),
            Status::Vulnerable
        );
        let enterprise = Read::Value("Enterprise".to_owned());
        assert_eq!(
            found(26100, enterprise, today((2026, 10, 14))),
            Status::Good
        );
        assert_eq!(found(19045, pro(), today((2026, 1, 1))), Status::Manual);
        assert_eq!(found(27000, pro(), today((2026, 1, 1))), Status::Manual);
        let unknown = Read::Value("Unheard".to_owned());
        assert_eq!(found(26200, unknown, today((2026, 1, 1))), Status::Manual);
        let server = Read::Value("ServerStandard".to_owned());
        assert_eq!(found(26100, server, 0), Status::NotApplicable);
        assert_eq!(found(26100, Read::Failed(5), 0), Status::Unreadable);
        assert_eq!(found(0, pro(), 0), Status::Unreadable);
    }

    #[test]
    fn patching_is_left_to_a_person_unless_updates_are_off() {
        let last: Got<Option<i64>> = Ok(Some(0));
        assert_eq!(
            patching("x", &last, Read::Value(1), 0).status,
            Status::Manual
        );
        assert_eq!(
            patching("x", &Err(5), Read::Missing, 0).status,
            Status::Unreadable
        );
        let pc = |disabled, service, last: &Got<Option<i64>>| {
            automatic_updates(disabled, Read::Missing, service, last, 0).status
        };
        assert_eq!(pc(Read::Missing, STOPPED, &last), Status::Manual);
        assert_eq!(pc(Read::Value(1), RUNNING, &last), Status::Vulnerable);
        assert_eq!(pc(Read::Missing, OFF, &Err(5)), Status::Vulnerable);
        assert_eq!(pc(Read::Failed(5), RUNNING, &last), Status::Unreadable);
    }

    #[test]
    fn antivirus_is_reviewed_by_a_person() {
        let found = antivirus(Read::Missing, Read::Missing, ServiceState::Absent, 0);
        assert_eq!(found.status, Status::Manual);
        let failed = antivirus(Read::Missing, Read::Failed(5), RUNNING, 0);
        assert_eq!(failed.status, Status::Unreadable);
    }

    fn categories(flags: impl Fn(usize) -> Got<Vec<u32>>) -> Vec<Category> {
        (0..2)
            .map(|index| Category {
                key: "auditLogon",
                success: true,
                failure: true,
                flags: flags(index),
            })
            .collect()
    }

    #[test]
    fn audit_categories_are_judged_by_how_much_of_them_is_audited() {
        let status = |found: &[Category]| audit_policy(found).status;
        assert_eq!(status(&categories(|_| Ok(vec![3, 3]))), Status::Good);
        assert_eq!(status(&categories(|_| Ok(vec![3, 0]))), Status::Manual);
        assert_eq!(status(&categories(|_| Ok(vec![1, 1]))), Status::Vulnerable);
        let unread = audit_policy(&categories(|_| Err(1314)));
        assert_eq!((unread.status, unread.partial), (Status::Unreadable, false));
        let half = audit_policy(&categories(
            |i| if i == 0 { Ok(vec![3]) } else { Err(1314) },
        ));
        assert_eq!((half.status, half.partial), (Status::Unreadable, true));
        let bad = audit_policy(&categories(
            |i| if i == 0 { Ok(vec![0]) } else { Err(1314) },
        ));
        assert_eq!((bad.status, bad.partial), (Status::Vulnerable, true));
    }

    #[test]
    fn time_sync_needs_a_source_and_a_service() {
        let time = |kind: &str, servers: &str| Time {
            kind: Read::Value(kind.to_owned()),
            servers: Read::Value(servers.to_owned()),
            client: Read::Value(1),
        };
        let found = |time: &Time, service, domain| time_sync(time, service, domain).status;
        let ntp = time("NTP", "time.example,0x9");
        let alone = Domain::Standalone;
        assert_eq!(found(&ntp, RUNNING, alone), Status::Good);
        assert_eq!(found(&ntp, STOPPED, alone), Status::Manual);
        assert_eq!(found(&ntp, OFF, alone), Status::Vulnerable);
        assert_eq!(found(&ntp, ServiceState::Absent, alone), Status::Manual);
        assert_eq!(
            found(&ntp, ServiceState::Unreadable, alone),
            Status::Unreadable
        );
        assert_eq!(
            found(&time("NoSync", "a"), RUNNING, alone),
            Status::Vulnerable
        );
        assert_eq!(found(&time("NTP", " "), RUNNING, alone), Status::Vulnerable);
        let domain_time = time("NT5DS", "");
        assert_eq!(found(&domain_time, RUNNING, Domain::Member), Status::Good);
        assert_eq!(found(&domain_time, RUNNING, alone), Status::Manual);
        let client_off = Time {
            client: Read::Value(0),
            ..time("NTP", "a")
        };
        assert_eq!(found(&client_off, RUNNING, alone), Status::Vulnerable);
    }

    fn logs(sizes: [Got<u64>; 3]) -> Vec<Log> {
        sizes
            .into_iter()
            .map(|max_bytes| Log {
                key: "systemLogMaxKb",
                name: "System",
                max_bytes,
                retention: Some(false),
            })
            .collect()
    }

    #[test]
    fn every_log_needs_ten_megabytes() {
        let least = LEAST_LOG_BYTES;
        let good = event_logs(&logs([Ok(least), Ok(least), Ok(least)]));
        assert_eq!(good.status, Status::Good);
        assert_eq!(good.reason, Some("retentionNotJudged"));
        let small = event_logs(&logs([Ok(least), Ok(least - 1), Err(5)]));
        assert_eq!((small.status, small.partial), (Status::Vulnerable, true));
        let unread = event_logs(&logs([Ok(least), Err(5), Ok(least)]));
        assert_eq!((unread.status, unread.partial), (Status::Unreadable, true));
    }

    fn directory(name: &str, access: Access) -> Directory {
        Directory {
            name: name.to_owned(),
            access,
        }
    }

    #[test]
    fn a_log_directory_open_to_everyone_is_vulnerable() {
        let found = |values: [Access; 2]| {
            let directories = values.map(|access| directory("config", access));
            let finding = log_access(&directories, Some(false));
            (finding.status, finding.partial)
        };
        use Access::{Absent, Closed, Failed, Open};
        assert_eq!(found([Closed, Absent]), (Status::Good, false));
        assert_eq!(found([Open, Failed(5)]), (Status::Vulnerable, true));
        assert_eq!(found([Closed, Failed(5)]), (Status::Unreadable, true));
        assert_eq!(found([Absent, Absent]), (Status::Unreadable, false));
    }

    #[test]
    fn the_service_keys_are_not_taken_for_logs() {
        let subkeys = ["application", "Parameters", "State", "OAlerts"].map(str::to_owned);
        assert_eq!(
            log_names(subkeys.to_vec()),
            ["Application", "Security", "System", "OAlerts"]
        );
    }

    #[test]
    fn a_moved_log_is_looked_for_where_it_is() {
        let fixed = [r"C:\Windows\System32\winevt\Logs".to_owned()];
        let files = [
            r"c:\windows\system32\WINEVT\logs\System.evtx",
            r"D:\Audit\Security.evtx",
            r"E:\app.evtx",
            r"\\server\share\Application.evtx",
        ]
        .map(str::to_owned);
        let targets = log_targets(&fixed, &files, |path| !path.starts_with(r"\\"));
        let expected = [
            (r"C:\Windows\System32\winevt\Logs", true),
            (r"D:\Audit", true),
            (r"E:\", true),
            (r"\\server\share", false),
        ]
        .map(|(path, may_open)| (path.to_owned(), may_open));
        assert_eq!(targets, expected);

        let judge = |moved| {
            let directories = [directory("logs", Access::Closed), directory("moved", moved)];
            log_access(&directories, Some(false))
        };
        assert_eq!(judge(Access::Open).status, Status::Vulnerable);
        let remote = judge(Access::NotLocal);
        assert_eq!((remote.status, remote.partial), (Status::Unreadable, true));
        assert_eq!(remote.reason, Some("networkLogPathNotRead"));
    }

    #[test]
    fn a_web_server_keeps_the_log_directories_from_being_good() {
        let closed = [directory("logs", Access::Closed)];
        let found = log_access(&closed, Some(true));
        assert_eq!(found.status, Status::Manual);
        assert_eq!(found.reason, Some("iisLogLocationNotRead"));
        let unknown = log_access(&closed, None);
        assert_eq!(
            (unknown.status, unknown.partial),
            (Status::Unreadable, true)
        );
        assert_eq!(installed(&[ServiceState::Absent, STOPPED]), Some(true));
        assert_eq!(installed(&[ServiceState::Unreadable]), None);
        assert_eq!(installed(&[ServiceState::Absent]), Some(false));
    }
}
