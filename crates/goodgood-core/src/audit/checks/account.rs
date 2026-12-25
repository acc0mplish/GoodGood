//! W-01 to W-14 and PC-01 to PC-03: accounts and password policy.

use super::super::context::{Context, Domain};
use super::super::registry::{self, Read};
use super::super::{Fact, FactValue, Finding, Status};

const DAY: u32 = 86_400;
/// `TIMEQ_FOREVER`: no limit, or "until an administrator unlocks".
const FOREVER: u32 = u32::MAX;
const DISABLED: u32 = 0x0002;
const REVERSIBLE: u32 = 0x0080;
const NEVER_EXPIRES: u32 = 0x1_0000;
const COMPLEX: u32 = 0x01;
const CLEARTEXT: u32 = 0x10;
const ADMINISTRATORS: &str = "S-1-5-32-544";
const IUSR: &str = "S-1-5-17";
/// Lists in the evidence stop here; the counts beside them do not.
const SHOWN: usize = 200;

const LSA: &str = r"SYSTEM\CurrentControlSet\Control\Lsa";
const SYSTEM_POLICIES: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\Policies\System";
const RECOVERY_CONSOLE: &str =
    r"SOFTWARE\Microsoft\Windows NT\CurrentVersion\Setup\RecoveryConsole";
const TERMINAL_SERVER: &str = r"SYSTEM\CurrentControlSet\Control\Terminal Server";
const TERMINAL_POLICY: &str = r"SOFTWARE\Policies\Microsoft\Windows NT\Terminal Services";

/// Names Windows itself gives the built-in administrator in its languages,
/// and two that are as easy to guess.
const GUESSABLE: [&str; 10] = [
    "Administrator",
    "Administrateur",
    "Administrador",
    "Администратор",
    "Administratör",
    "Järjestelmänvalvoja",
    "Rendszergazda",
    "Beheerder",
    "admin",
    "root",
];

/// A source, or the Win32 code of why it could not be read.
type Got<T> = Result<T, u32>;

#[derive(Debug, Clone, Copy)]
struct Passwords {
    min_length: u32,
    max_age: u32,
    min_age: u32,
    history: u32,
}

#[derive(Debug, Clone, Copy)]
struct Lockout {
    threshold: u32,
    duration: u32,
    window: u32,
}

#[derive(Debug, Clone)]
struct Account {
    name: String,
    rid: u32,
    flags: u32,
}

impl Account {
    fn enabled(&self) -> bool {
        self.flags & DISABLED == 0
    }
}

struct Accounts {
    list: Vec<Account>,
    truncated: bool,
}

/// Who is in a group or holds a right: the SID and what to show for it.
struct Principal {
    sid: String,
    name: String,
}

pub(super) fn server(context: &Context) -> Vec<Finding> {
    let passwords = source::passwords();
    let lockout = source::lockout();
    let accounts = source::accounts();
    let properties = source::password_properties();
    let domain_sid = source::account_domain();
    let label = |sids: Got<Vec<String>>| {
        sids.map(|sids| source::principals(sids, domain_sid.as_deref().ok(), &accounts))
    };
    let administrators = label(source::members(ADMINISTRATORS));
    let remote_users = label(source::members("S-1-5-32-555"));
    let local_logon = label(source::right_holders("SeInteractiveLogonRight"));
    let denied = remote_denied(
        registry::number(TERMINAL_POLICY, "fDenyTSConnections"),
        registry::number(TERMINAL_SERVER, "fDenyTSConnections"),
    );
    let domain = context.domain;

    vec![
        administrator_name(&accounts),
        guest(&accounts),
        unneeded_accounts(&accounts),
        domain_note(lockout_threshold(&lockout), domain),
        domain_note(reversible(&properties, &accounts), domain),
        administrator_count(&administrators, &accounts, domain_sid.as_deref().ok()),
        everyone_anonymous(registry::number(LSA, "EveryoneIncludesAnonymous")),
        domain_note(lockout_duration(&lockout), domain),
        domain_note(password_policy(&passwords, &properties, &accounts), domain),
        last_user_name(registry::number(SYSTEM_POLICIES, "DontDisplayLastUserName")),
        local_logon_right(&local_logon),
        anonymous_lookup(source::anonymous_lookup()),
        blank_passwords(registry::number(LSA, "LimitBlankPasswordUse")),
        remote_desktop_users(denied, &remote_users, &administrators),
    ]
}

pub(super) fn pc(context: &Context) -> Vec<Finding> {
    let passwords = source::passwords();
    vec![
        domain_note(
            password_age(&passwords, &source::accounts()),
            context.domain,
        ),
        domain_note(
            password_strength(&passwords, &source::password_properties()),
            context.domain,
        ),
        recovery_console(registry::number(RECOVERY_CONSOLE, "SecurityLevel")),
    ]
}

fn number(key: &'static str, value: impl Into<i64>) -> Fact {
    Fact::new(key, FactValue::Number(value.into()))
}

fn flag(key: &'static str, value: bool) -> Fact {
    Fact::new(key, FactValue::Flag(value))
}

fn names<'a>(key: &'static str, names: impl Iterator<Item = &'a str>) -> Fact {
    Fact::sensitive(
        key,
        FactValue::List(names.take(SHOWN).map(str::to_owned).collect()),
    )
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

/// Every requirement met is good; one failed is vulnerable even if others
/// could not be read.
fn all_of(id: &'static str, requirements: &[Option<bool>]) -> Finding {
    let unknown = requirements.iter().any(Option::is_none);
    let known = requirements.iter().any(Option::is_some);
    let status = if requirements.contains(&Some(false)) {
        Status::Vulnerable
    } else if unknown {
        Status::Unreadable
    } else {
        Status::Good
    };
    let finding = Finding::new(id, status);
    if unknown && known {
        finding.partial()
    } else {
        finding
    }
}

/// The policy read here does not reach every account on a domain machine.
fn domain_note(finding: Finding, domain: Domain) -> Finding {
    let reason = match domain {
        Domain::Member => "domainAccountsUseDomainPolicy",
        // The controller's own policy is the domain's default one.
        Domain::Controller => "fineGrainedPolicyNotRead",
        Domain::Standalone | Domain::Unknown => return finding,
    };
    let finding = finding.fact(flag(reason, true));
    if finding.reason.is_some() {
        finding
    } else {
        finding.because(reason)
    }
}

fn find_account<'a>(
    id: &'static str,
    accounts: &'a Got<Accounts>,
    rid: u32,
) -> Result<&'a Account, Finding> {
    let accounts = accounts.as_ref().map_err(|code| unreadable(id, *code))?;
    accounts
        .list
        .iter()
        .find(|account| account.rid == rid)
        .ok_or_else(|| Finding::new(id, Status::Unreadable).because("accountNotFound"))
}

fn administrator_name(accounts: &Got<Accounts>) -> Finding {
    let account = match find_account("W-01", accounts, 500) {
        Ok(account) => account,
        Err(finding) => return finding,
    };
    let name = account.name.to_lowercase();
    let guessable = GUESSABLE.iter().any(|known| known.to_lowercase() == name);
    // A strong password would also do, and no password can be read.
    let finding = if guessable {
        Finding::new("W-01", Status::Manual).because("passwordStrengthUnknown")
    } else {
        Finding::new("W-01", Status::Good)
    };
    finding
        .fact(Fact::sensitive(
            "administratorName",
            FactValue::Text(account.name.clone()),
        ))
        .fact(flag("administratorRenamed", !guessable))
        .fact(flag("administratorEnabled", account.enabled()))
}

fn guest(accounts: &Got<Accounts>) -> Finding {
    match find_account("W-02", accounts, 501) {
        Ok(account) => {
            let status = if account.enabled() {
                Status::Vulnerable
            } else {
                Status::Good
            };
            Finding::new("W-02", status).fact(flag("guestEnabled", account.enabled()))
        }
        Err(finding) => finding,
    }
}

/// Which accounts are needed is for the owner to say.
fn unneeded_accounts(accounts: &Got<Accounts>) -> Finding {
    let accounts = match accounts {
        Ok(accounts) => accounts,
        Err(code) => return unreadable("W-03", *code),
    };
    let enabled: Vec<_> = accounts.list.iter().filter(|a| a.enabled()).collect();
    let finding = if accounts.truncated {
        Finding::new("W-03", Status::Unreadable)
            .partial()
            .because("listTruncated")
    } else {
        Finding::new("W-03", Status::Manual).because("reviewAccounts")
    };
    finding
        .fact(number("enabledAccountCount", enabled.len() as i64))
        .fact(number(
            "disabledAccountCount",
            (accounts.list.len() - enabled.len()) as i64,
        ))
        .fact(names(
            "enabledAccounts",
            enabled.iter().map(|a| a.name.as_str()),
        ))
}

fn lockout_threshold(lockout: &Got<Lockout>) -> Finding {
    let lockout = match lockout {
        Ok(lockout) => lockout,
        Err(code) => return unreadable("W-04", *code),
    };
    let finding = match lockout.threshold {
        0 => Finding::new("W-04", Status::Vulnerable).because("lockoutOff"),
        1..=5 => Finding::new("W-04", Status::Good),
        _ => Finding::new("W-04", Status::Vulnerable),
    };
    finding.fact(number("lockoutThreshold", lockout.threshold))
}

fn lockout_duration(lockout: &Got<Lockout>) -> Finding {
    let lockout = match lockout {
        Ok(lockout) => lockout,
        Err(code) => return unreadable("W-08", *code),
    };
    // With no threshold the two times never apply.
    if lockout.threshold == 0 {
        return Finding::new("W-08", Status::Vulnerable)
            .because("lockoutOff")
            .fact(number("lockoutThreshold", 0));
    }
    let status = if lockout.duration >= 3600 && lockout.window >= 3600 {
        Status::Good
    } else {
        Status::Vulnerable
    };
    let duration = if lockout.duration == FOREVER {
        flag("lockoutUntilUnlocked", true)
    } else {
        number("lockoutDurationMinutes", lockout.duration / 60)
    };
    Finding::new("W-08", status)
        .fact(duration)
        .fact(number("lockoutWindowMinutes", lockout.window / 60))
}

fn reversible(properties: &Got<u32>, accounts: &Got<Accounts>) -> Finding {
    let properties = match properties {
        Ok(properties) => *properties,
        Err(code) => return unreadable("W-05", *code),
    };
    let allowed: Vec<_> = accounts
        .iter()
        .flat_map(|accounts| &accounts.list)
        .filter(|a| a.enabled() && a.flags & REVERSIBLE != 0)
        .collect();
    let policy = properties & CLEARTEXT != 0;
    // A list that was not read in full may hide an exception.
    let listed = accounts.as_ref().is_ok_and(|accounts| !accounts.truncated);
    let finding = if policy {
        Finding::new("W-05", Status::Vulnerable)
    } else if !allowed.is_empty() {
        Finding::new("W-05", Status::Manual).because("reversibleAccounts")
    } else if !listed {
        Finding::new("W-05", Status::Unreadable).partial()
    } else {
        Finding::new("W-05", Status::Good)
    };
    let finding = finding.fact(flag("reversibleEncryption", policy));
    if allowed.is_empty() {
        finding
    } else {
        finding.fact(names(
            "reversibleAccounts",
            allowed.iter().map(|a| a.name.as_str()),
        ))
    }
}

fn local_user<'a>(
    sid: &str,
    domain: Option<&str>,
    accounts: &'a Got<Accounts>,
) -> Option<&'a Account> {
    let rid: u32 = sid.strip_prefix(domain?)?.strip_prefix('-')?.parse().ok()?;
    accounts.as_ref().ok()?.list.iter().find(|a| a.rid == rid)
}

fn administrator_count(
    members: &Got<Vec<Principal>>,
    accounts: &Got<Accounts>,
    domain: Option<&str>,
) -> Finding {
    let members = match members {
        Ok(members) => members,
        Err(code) => return unreadable("W-06", *code),
    };
    // A single member may still be a group holding many.
    let minimal = match members.as_slice() {
        [] => true,
        [only] => local_user(&only.sid, domain, accounts).is_some(),
        _ => false,
    };
    let finding = if minimal {
        Finding::new("W-06", Status::Good)
    } else {
        Finding::new("W-06", Status::Manual).because("reviewAdministrators")
    };
    finding
        .fact(number("administratorCount", members.len() as i64))
        .fact(names(
            "administratorMembers",
            members.iter().map(|m| m.name.as_str()),
        ))
}

/// A policy stored as a DWORD: `good` decides, `default` is what Windows does
/// without the value.
fn switch(
    id: &'static str,
    key: &'static str,
    value: Read<u32>,
    default: u32,
    good: fn(u32) -> bool,
) -> Finding {
    let shown = match value {
        Read::Value(value) => number(key, value),
        _ => Fact::new(key, FactValue::Missing),
    };
    match value.or_default(default) {
        Ok(value) => {
            let status = if good(value) {
                Status::Good
            } else {
                Status::Vulnerable
            };
            Finding::new(id, status).fact(shown)
        }
        Err(code) => unreadable(id, code),
    }
}

fn everyone_anonymous(value: Read<u32>) -> Finding {
    switch("W-07", "everyoneIncludesAnonymous", value, 0, |v| v == 0)
}

fn last_user_name(value: Read<u32>) -> Finding {
    switch("W-10", "dontDisplayLastUserName", value, 0, |v| v == 1)
}

fn blank_passwords(value: Read<u32>) -> Finding {
    switch("W-13", "limitBlankPasswordUse", value, 1, |v| v != 0)
}

fn recovery_console(value: Read<u32>) -> Finding {
    switch("PC-03", "recoveryConsoleAutoLogon", value, 0, |v| v == 0)
}

/// Complexity, length of 8, at most 90 and at least 1 day, 4 remembered.
fn password_policy(
    passwords: &Got<Passwords>,
    properties: &Got<u32>,
    accounts: &Got<Accounts>,
) -> Finding {
    let p = passwords.as_ref().ok();
    let complex = properties.as_ref().ok().map(|bits| bits & COMPLEX != 0);
    let mut finding = all_of(
        "W-09",
        &[
            p.map(|p| p.min_length >= 8),
            p.map(|p| p.max_age <= 90 * DAY),
            p.map(|p| p.min_age >= DAY),
            p.map(|p| p.history >= 4),
            complex,
        ],
    );
    if let Some(p) = p {
        finding = age_facts(finding.fact(number("minPasswordLength", p.min_length)), p);
    }
    if let Some(complex) = complex {
        finding = finding.fact(flag("passwordComplexity", complex));
    }
    if let Ok(accounts) = accounts {
        finding = finding.fact(number(
            "neverExpireCount",
            never_expiring(accounts).count() as i64,
        ));
    }
    with_errors(
        finding,
        [passwords.as_ref().err(), properties.as_ref().err()],
    )
}

fn with_errors(finding: Finding, errors: [Option<&u32>; 2]) -> Finding {
    errors.into_iter().flatten().fold(finding, |finding, code| {
        finding.fact(number("errorCode", *code))
    })
}

fn age_facts(finding: Finding, p: &Passwords) -> Finding {
    let max = if p.max_age == FOREVER {
        flag("passwordNeverExpires", true)
    } else {
        number("maxPasswordAgeDays", p.max_age / DAY)
    };
    finding
        .fact(max)
        .fact(number("minPasswordAgeDays", p.min_age / DAY))
        .fact(number("passwordHistory", p.history))
}

fn never_expiring(accounts: &Accounts) -> impl Iterator<Item = &Account> {
    accounts
        .list
        .iter()
        .filter(|a| a.enabled() && a.flags & NEVER_EXPIRES != 0)
}

fn password_age(passwords: &Got<Passwords>, accounts: &Got<Accounts>) -> Finding {
    let p = match passwords {
        Ok(p) => p,
        Err(code) => return unreadable("PC-01", *code),
    };
    let within = p.max_age <= 90 * DAY;
    let finding = match accounts {
        _ if !within => {
            let finding = Finding::new("PC-01", Status::Vulnerable);
            if accounts.is_err() {
                finding.partial()
            } else {
                finding
            }
        }
        Err(code) => unreadable("PC-01", *code).partial(),
        // Such an account is outside the policy that was just found good.
        Ok(accounts) if never_expiring(accounts).next().is_some() => {
            Finding::new("PC-01", Status::Manual).because("accountsNeverExpire")
        }
        Ok(accounts) if accounts.truncated => Finding::new("PC-01", Status::Unreadable)
            .partial()
            .because("listTruncated"),
        Ok(_) => Finding::new("PC-01", Status::Good),
    };
    let finding = age_facts(finding, p);
    match accounts {
        Ok(accounts) => finding
            .fact(number(
                "neverExpireCount",
                never_expiring(accounts).count() as i64,
            ))
            .fact(names(
                "neverExpireAccounts",
                never_expiring(accounts).map(|a| a.name.as_str()),
            )),
        Err(_) => finding,
    }
}

fn password_strength(passwords: &Got<Passwords>, properties: &Got<u32>) -> Finding {
    let p = passwords.as_ref().ok();
    let complex = properties.as_ref().ok().map(|bits| bits & COMPLEX != 0);
    let mut finding = all_of("PC-02", &[p.map(|p| p.min_length >= 8), complex]);
    if let Some(p) = p {
        finding = finding.fact(number("minPasswordLength", p.min_length));
    }
    if let Some(complex) = complex {
        finding = finding.fact(flag("passwordComplexity", complex));
    }
    with_errors(
        finding,
        [passwords.as_ref().err(), properties.as_ref().err()],
    )
}

fn local_logon_right(holders: &Got<Vec<Principal>>) -> Finding {
    let holders = match holders {
        Ok(holders) => holders,
        Err(code) => return unreadable("W-11", *code),
    };
    let mut extra = 0;
    let mut legacy = 0;
    for holder in holders {
        if holder.sid == ADMINISTRATORS || holder.sid == IUSR {
            continue;
        }
        // IIS 5 and 6 made IUSR_<computer> an ordinary account, so only its
        // name suggests what it is, and anyone can give an account that name.
        let named = holder.name.to_ascii_uppercase().starts_with("IUSR_");
        if named && holder.sid.starts_with("S-1-5-21-") {
            legacy += 1;
        } else {
            extra += 1;
        }
    }
    let finding = if extra > 0 {
        Finding::new("W-11", Status::Vulnerable)
    } else if legacy > 0 {
        Finding::new("W-11", Status::Manual).because("legacyIusrAccount")
    } else {
        Finding::new("W-11", Status::Good)
    };
    finding
        .fact(number("otherLocalLogonCount", extra))
        .fact(names(
            "localLogonAccounts",
            holders.iter().map(|h| h.name.as_str()),
        ))
}

fn anonymous_lookup(allowed: Got<bool>) -> Finding {
    match allowed {
        Ok(allowed) => {
            let status = if allowed {
                Status::Vulnerable
            } else {
                Status::Good
            };
            Finding::new("W-12", status).fact(flag("anonymousSidLookup", allowed))
        }
        Err(code) => unreadable("W-12", code),
    }
}

/// The policy value wins over the local one; with neither, Windows refuses.
fn remote_denied(policy: Read<u32>, local: Read<u32>) -> Got<bool> {
    match policy {
        Read::Value(value) => Ok(value != 0),
        Read::Missing => local.or_default(1).map(|value| value != 0),
        Read::Failed(code) => Err(code),
    }
}

fn remote_desktop_users(
    denied: Got<bool>,
    users: &Got<Vec<Principal>>,
    administrators: &Got<Vec<Principal>>,
) -> Finding {
    let denied = match denied {
        Ok(denied) => denied,
        Err(code) => return unreadable("W-14", code),
    };
    let users = match users {
        Ok(users) => users,
        Err(code) => return unreadable("W-14", *code),
    };
    let finding = if denied {
        // The guide does not say how to judge a server nobody can reach.
        Finding::new("W-14", Status::Manual).because("remoteDesktopOff")
    } else {
        match administrators {
            _ if users.is_empty() => {
                Finding::new("W-14", Status::Vulnerable).because("noSeparateRemoteUser")
            }
            Err(code) => unreadable("W-14", *code).partial(),
            Ok(administrators) => {
                let separate = users.iter().any(|user| {
                    let built_in = user.sid.starts_with("S-1-5-21-") && user.sid.ends_with("-500");
                    !built_in && administrators.iter().all(|a| a.sid != user.sid)
                });
                if separate {
                    Finding::new("W-14", Status::Manual).because("reviewRemoteUsers")
                } else {
                    Finding::new("W-14", Status::Vulnerable).because("noSeparateRemoteUser")
                }
            }
        }
    };
    finding
        .fact(flag("remoteDesktopEnabled", !denied))
        .fact(number("remoteUserCount", users.len() as i64))
        .fact(names("remoteUsers", users.iter().map(|u| u.name.as_str())))
}

/// Reads of the local SAM and LSA. Nothing here asks a domain controller.
pub(in crate::audit) mod source {
    use std::ffi::c_void;
    use std::ptr::null_mut;

    use windows::Win32::Foundation::{FreeLibrary, HLOCAL, HMODULE, LocalFree, NTSTATUS};
    use windows::Win32::NetworkManagement::NetManagement::{
        FILTER_NORMAL_ACCOUNT, LOCALGROUP_MEMBERS_INFO_0, NetApiBufferFree,
        NetLocalGroupGetMembers, NetUserEnum, NetUserModalsGet, USER_INFO_20, USER_MODALS_INFO_0,
        USER_MODALS_INFO_3,
    };
    use windows::Win32::Security::Authentication::Identity::{
        DOMAIN_PASSWORD_INFORMATION, LSA_HANDLE, LSA_OBJECT_ATTRIBUTES, LSA_UNICODE_STRING,
        LsaClose, LsaEnumerateAccountsWithUserRight, LsaFreeMemory, LsaNtStatusToWinError,
        LsaOpenPolicy, LsaQueryInformationPolicy, POLICY_ACCOUNT_DOMAIN_INFO,
        PolicyAccountDomainInformation,
    };
    use windows::Win32::Security::Authorization::{ConvertSidToStringSidW, ConvertStringSidToSidW};
    use windows::Win32::Security::{
        ACCESS_ALLOWED_ACE, ACE_HEADER, ACL, GetAce, GetSecurityDescriptorDacl, IsWellKnownSid,
        LookupAccountSidW, PSECURITY_DESCRIPTOR, PSID, SID_NAME_USE, WinAnonymousSid,
    };
    use windows::Win32::System::LibraryLoader::{
        GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW,
    };
    use windows::core::{BOOL, PCSTR, PCWSTR, PWSTR, s, w};

    use super::{Account, Accounts, Got, Lockout, Passwords, Principal, local_user};
    use crate::util::wide;

    /// A domain controller lists the whole domain; stop well before that hurts.
    const MOST_ACCOUNTS: usize = 5000;
    const MOST_MEMBERS: usize = 2000;
    const ERROR_MORE_DATA: u32 = 234;
    const ERROR_INVALID_DATA: u32 = 13;
    const ERROR_PROC_NOT_FOUND: u32 = 127;
    const READ_CONTROL: u32 = 0x0002_0000;
    const DACL_SECURITY_INFORMATION: u32 = 4;
    const POLICY_VIEW_LOCAL_INFORMATION: u32 = 0x0001;
    const POLICY_LOOKUP_NAMES: u32 = 0x0800;
    const STATUS_NO_MORE_ENTRIES: NTSTATUS = NTSTATUS(0x8000_001A_u32 as i32);
    const STATUS_OBJECT_NAME_NOT_FOUND: NTSTATUS = NTSTATUS(0xC000_0034_u32 as i32);

    #[link(name = "advapi32")]
    unsafe extern "system" {
        // Not in the `windows` crate.
        fn LsaQuerySecurityObject(
            object: LSA_HANDLE,
            information: u32,
            descriptor: *mut PSECURITY_DESCRIPTOR,
        ) -> NTSTATUS;
    }

    struct NetBuffer(*mut u8);

    impl Drop for NetBuffer {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe {
                    NetApiBufferFree(Some(self.0.cast()));
                }
            }
        }
    }

    impl NetBuffer {
        /// The entries the call said it wrote.
        unsafe fn entries<T>(&self, count: u32) -> &[T] {
            if self.0.is_null() {
                &[]
            } else {
                unsafe { std::slice::from_raw_parts(self.0.cast::<T>(), count as usize) }
            }
        }
    }

    fn modals<T: Copy>(level: u32) -> Got<T> {
        let mut buffer = NetBuffer(null_mut());
        let code = unsafe { NetUserModalsGet(PCWSTR::null(), level, &mut buffer.0) };
        if code != 0 {
            return Err(code);
        }
        unsafe { buffer.entries::<T>(1) }
            .first()
            .copied()
            .ok_or(ERROR_INVALID_DATA)
    }

    pub(super) fn passwords() -> Got<Passwords> {
        modals::<USER_MODALS_INFO_0>(0).map(|info| Passwords {
            min_length: info.usrmod0_min_passwd_len,
            max_age: info.usrmod0_max_passwd_age,
            min_age: info.usrmod0_min_passwd_age,
            history: info.usrmod0_password_hist_len,
        })
    }

    pub(super) fn lockout() -> Got<Lockout> {
        modals::<USER_MODALS_INFO_3>(3).map(|info| Lockout {
            threshold: info.usrmod3_lockout_threshold,
            duration: info.usrmod3_lockout_duration,
            window: info.usrmod3_lockout_observation_window,
        })
    }

    /// Seconds since each password was set, for the enabled local accounts
    /// whose password expires.
    #[cfg(any(test, feature = "remediation"))]
    pub(in crate::audit) fn password_ages() -> Got<Vec<u32>> {
        use windows::Win32::NetworkManagement::NetManagement::USER_INFO_3;
        const DISABLED_OR_NEVER_EXPIRING: u32 = 0x2 | 0x1_0000;
        let mut ages = Vec::new();
        let mut resume = 0u32;
        loop {
            let mut buffer = NetBuffer(null_mut());
            let (mut read, mut total) = (0u32, 0u32);
            let code = unsafe {
                NetUserEnum(
                    PCWSTR::null(),
                    3,
                    FILTER_NORMAL_ACCOUNT,
                    &mut buffer.0,
                    64 * 1024,
                    &mut read,
                    &mut total,
                    Some(&mut resume),
                )
            };
            if code != 0 && code != ERROR_MORE_DATA {
                return Err(code);
            }
            for entry in unsafe { buffer.entries::<USER_INFO_3>(read) } {
                if entry.usri3_flags.0 & DISABLED_OR_NEVER_EXPIRING == 0 {
                    ages.push(entry.usri3_password_age);
                }
            }
            if code == 0 {
                return Ok(ages);
            }
            if read == 0 {
                return Err(code);
            }
        }
    }

    pub(super) fn accounts() -> Got<Accounts> {
        let mut list = Vec::new();
        let mut resume = 0u32;
        loop {
            let mut buffer = NetBuffer(null_mut());
            let (mut read, mut total) = (0u32, 0u32);
            let code = unsafe {
                NetUserEnum(
                    PCWSTR::null(),
                    20,
                    FILTER_NORMAL_ACCOUNT,
                    &mut buffer.0,
                    64 * 1024,
                    &mut read,
                    &mut total,
                    Some(&mut resume),
                )
            };
            if code != 0 && code != ERROR_MORE_DATA {
                return Err(code);
            }
            for entry in unsafe { buffer.entries::<USER_INFO_20>(read) } {
                list.push(Account {
                    name: unsafe { entry.usri20_name.to_string() }.unwrap_or_default(),
                    rid: entry.usri20_user_id,
                    flags: entry.usri20_flags.0,
                });
            }
            if code == 0 {
                return Ok(Accounts {
                    list,
                    truncated: false,
                });
            }
            if read == 0 || list.len() >= MOST_ACCOUNTS {
                return Ok(Accounts {
                    list,
                    truncated: true,
                });
            }
        }
    }

    fn sid_text(sid: PSID) -> Option<String> {
        let mut text = PWSTR::null();
        unsafe { ConvertSidToStringSidW(sid, &mut text) }.ok()?;
        let value = unsafe { text.to_string() }.ok();
        unsafe {
            LocalFree(Some(HLOCAL(text.0.cast())));
        }
        value
    }

    /// Resolves a built-in or well-known SID, which the local machine knows.
    fn lookup(sid: PSID) -> Option<String> {
        let mut name = [0u16; 257];
        let mut domain = [0u16; 257];
        let (mut name_length, mut domain_length) = (name.len() as u32, domain.len() as u32);
        let mut kind = SID_NAME_USE::default();
        unsafe {
            LookupAccountSidW(
                PCWSTR::null(),
                sid,
                Some(PWSTR(name.as_mut_ptr())),
                &mut name_length,
                Some(PWSTR(domain.as_mut_ptr())),
                &mut domain_length,
                &mut kind,
            )
        }
        .ok()?;
        Some(String::from_utf16_lossy(&name[..name_length as usize]))
    }

    fn lookup_text(sid: &str) -> Option<String> {
        let sid = wide(sid);
        let mut parsed = PSID::default();
        unsafe { ConvertStringSidToSidW(PCWSTR(sid.as_ptr()), &mut parsed) }.ok()?;
        let name = lookup(parsed);
        unsafe {
            LocalFree(Some(HLOCAL(parsed.0)));
        }
        name
    }

    /// Names without leaving the machine: a domain's or a cloud directory's SID
    /// stays a SID.
    pub(super) fn principals(
        sids: Vec<String>,
        domain: Option<&str>,
        accounts: &Got<Accounts>,
    ) -> Vec<Principal> {
        sids.into_iter()
            .map(|sid| {
                let name = local_user(&sid, domain, accounts)
                    .map(|account| account.name.clone())
                    .or_else(|| {
                        (!sid.starts_with("S-1-5-21-") && !sid.starts_with("S-1-12-"))
                            .then(|| lookup_text(&sid))
                            .flatten()
                    })
                    .unwrap_or_else(|| sid.clone());
                Principal { sid, name }
            })
            .collect()
    }

    /// The SIDs in a local group, named by its own SID so no language matters.
    pub(super) fn members(group: &str) -> Got<Vec<String>> {
        // ERROR_NONE_MAPPED: the group's name could not be found.
        let group = wide(&lookup_text(group).ok_or(1332u32)?);
        let mut sids = Vec::new();
        let mut resume = 0usize;
        loop {
            let mut buffer = NetBuffer(null_mut());
            let (mut read, mut total) = (0u32, 0u32);
            let code = unsafe {
                NetLocalGroupGetMembers(
                    PCWSTR::null(),
                    PCWSTR(group.as_ptr()),
                    0,
                    &mut buffer.0,
                    64 * 1024,
                    &mut read,
                    &mut total,
                    Some(&mut resume),
                )
            };
            if code != 0 && code != ERROR_MORE_DATA {
                return Err(code);
            }
            for entry in unsafe { buffer.entries::<LOCALGROUP_MEMBERS_INFO_0>(read) } {
                sids.push(sid_text(entry.lgrmi0_sid).ok_or(ERROR_INVALID_DATA)?);
            }
            if code == 0 {
                return Ok(sids);
            }
            if read == 0 || sids.len() >= MOST_MEMBERS {
                // A cut list would hide who else is in the group.
                return Err(ERROR_MORE_DATA);
            }
        }
    }

    struct Policy(LSA_HANDLE);

    impl Drop for Policy {
        fn drop(&mut self) {
            unsafe {
                let _ = LsaClose(self.0);
            }
        }
    }

    struct LsaBuffer(*mut c_void);

    impl Drop for LsaBuffer {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe {
                    let _ = LsaFreeMemory(Some(self.0));
                }
            }
        }
    }

    fn check(status: NTSTATUS) -> Got<()> {
        if status.0 >= 0 {
            Ok(())
        } else {
            Err(unsafe { LsaNtStatusToWinError(status) })
        }
    }

    fn policy(access: u32) -> Got<Policy> {
        let attributes = LSA_OBJECT_ATTRIBUTES::default();
        let mut handle = LSA_HANDLE::default();
        check(unsafe { LsaOpenPolicy(None, &attributes, access, &mut handle) })?;
        Ok(Policy(handle))
    }

    fn domain_information(policy: &Policy) -> Got<LsaBuffer> {
        let mut buffer = LsaBuffer(null_mut());
        check(unsafe {
            LsaQueryInformationPolicy(policy.0, PolicyAccountDomainInformation, &mut buffer.0)
        })?;
        if buffer.0.is_null() {
            return Err(ERROR_INVALID_DATA);
        }
        Ok(buffer)
    }

    /// The SID of the domain the local accounts belong to.
    pub(in crate::audit) fn account_domain() -> Got<String> {
        let policy = policy(POLICY_VIEW_LOCAL_INFORMATION)?;
        let buffer = domain_information(&policy)?;
        let info = unsafe { &*buffer.0.cast::<POLICY_ACCOUNT_DOMAIN_INFO>() };
        sid_text(info.DomainSid).ok_or(ERROR_INVALID_DATA)
    }

    pub(super) fn right_holders(right: &str) -> Got<Vec<String>> {
        let policy = policy(POLICY_VIEW_LOCAL_INFORMATION | POLICY_LOOKUP_NAMES)?;
        let mut units: Vec<u16> = right.encode_utf16().collect();
        let bytes = (units.len() * 2) as u16;
        let right = LSA_UNICODE_STRING {
            Length: bytes,
            MaximumLength: bytes,
            Buffer: PWSTR(units.as_mut_ptr()),
        };
        let mut buffer = LsaBuffer(null_mut());
        let mut count = 0u32;
        let status = unsafe {
            LsaEnumerateAccountsWithUserRight(policy.0, Some(&right), &mut buffer.0, &mut count)
        };
        // Both mean that nobody holds the right.
        if status == STATUS_NO_MORE_ENTRIES || status == STATUS_OBJECT_NAME_NOT_FOUND {
            return Ok(Vec::new());
        }
        check(status)?;
        if buffer.0.is_null() {
            return Ok(Vec::new());
        }
        // LSA_ENUMERATION_INFORMATION is a single PSID.
        let holders =
            unsafe { std::slice::from_raw_parts(buffer.0.cast::<PSID>(), count as usize) };
        holders
            .iter()
            .map(|sid| sid_text(*sid).ok_or(ERROR_INVALID_DATA))
            .collect()
    }

    /// Whether the LSA policy object lets an anonymous caller turn names into
    /// SIDs and back, which is what the security option switches.
    pub(in crate::audit) fn anonymous_lookup() -> Got<bool> {
        let policy = policy(READ_CONTROL)?;
        let mut descriptor = PSECURITY_DESCRIPTOR::default();
        check(unsafe {
            LsaQuerySecurityObject(policy.0, DACL_SECURITY_INFORMATION, &mut descriptor)
        })?;
        let _buffer = LsaBuffer(descriptor.0);
        let (mut present, mut defaulted) = (BOOL(0), BOOL(0));
        let mut acl: *mut ACL = null_mut();
        unsafe { GetSecurityDescriptorDacl(descriptor, &mut present, &mut acl, &mut defaulted) }
            .map_err(|_| ERROR_INVALID_DATA)?;
        // No list at all lets everyone do everything.
        if !present.as_bool() || acl.is_null() {
            return Ok(true);
        }
        let mut aces = Vec::new();
        for index in 0..u32::from(unsafe { (*acl).AceCount }) {
            let mut ace: *mut c_void = null_mut();
            unsafe { GetAce(acl, index, &mut ace) }.map_err(|_| ERROR_INVALID_DATA)?;
            let kind = unsafe { (*ace.cast::<ACE_HEADER>()).AceType };
            // Allow and deny ACEs share this layout; others do not apply.
            if kind > 1 {
                continue;
            }
            let ace = ace.cast::<ACCESS_ALLOWED_ACE>();
            let sid = PSID(unsafe { &raw mut (*ace).SidStart }.cast());
            if unsafe { IsWellKnownSid(sid, WinAnonymousSid) }.as_bool() {
                aces.push((kind == 0, unsafe { (*ace).Mask }));
            }
        }
        Ok(super::granted(&aces, POLICY_LOOKUP_NAMES))
    }

    type Connect = unsafe extern "system" fn(
        *const LSA_UNICODE_STRING,
        *mut *mut c_void,
        u32,
        *const LSA_OBJECT_ATTRIBUTES,
    ) -> NTSTATUS;
    type OpenDomain =
        unsafe extern "system" fn(*mut c_void, u32, PSID, *mut *mut c_void) -> NTSTATUS;
    type Query = unsafe extern "system" fn(*mut c_void, i32, *mut *mut c_void) -> NTSTATUS;
    type Release = unsafe extern "system" fn(*mut c_void) -> NTSTATUS;

    struct Library(HMODULE);

    impl Drop for Library {
        fn drop(&mut self) {
            unsafe {
                let _ = FreeLibrary(self.0);
            }
        }
    }

    impl Library {
        /// `T` must be the function pointer type of the export.
        unsafe fn get<T: Copy>(&self, name: PCSTR) -> Got<T> {
            let function = unsafe { GetProcAddress(self.0, name) }.ok_or(ERROR_PROC_NOT_FOUND)?;
            Ok(unsafe { std::mem::transmute_copy(&function) })
        }
    }

    struct Sam(*mut c_void, Release);

    impl Drop for Sam {
        fn drop(&mut self) {
            unsafe {
                let _ = (self.1)(self.0);
            }
        }
    }

    /// Complexity and reversible encryption of the account domain. Only the
    /// undocumented `samlib.dll` gives them without writing anything.
    pub(in crate::audit) fn password_properties() -> Got<u32> {
        const CONNECT_AND_LOOK_UP: u32 = 0x0001 | 0x0020;
        const READ_PASSWORD_PARAMETERS: u32 = 0x0001;
        const PASSWORD_INFORMATION: i32 = 1;

        let policy = policy(POLICY_VIEW_LOCAL_INFORMATION)?;
        let domain = domain_information(&policy)?;
        let sid = unsafe { (*domain.0.cast::<POLICY_ACCOUNT_DOMAIN_INFO>()).DomainSid };

        let library = Library(
            unsafe { LoadLibraryExW(w!("samlib.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32) }
                .map_err(|_| ERROR_PROC_NOT_FOUND)?,
        );
        // The handles and buffer below drop before the library.
        let connect: Connect = unsafe { library.get(s!("SamConnect")) }?;
        let open: OpenDomain = unsafe { library.get(s!("SamOpenDomain")) }?;
        let query: Query = unsafe { library.get(s!("SamQueryInformationDomain")) }?;
        let close: Release = unsafe { library.get(s!("SamCloseHandle")) }?;
        let free: Release = unsafe { library.get(s!("SamFreeMemory")) }?;

        let attributes = LSA_OBJECT_ATTRIBUTES {
            Length: size_of::<LSA_OBJECT_ATTRIBUTES>() as u32,
            ..Default::default()
        };
        let mut handle = null_mut();
        check(unsafe {
            connect(
                std::ptr::null(),
                &mut handle,
                CONNECT_AND_LOOK_UP,
                &attributes,
            )
        })?;
        let server = Sam(handle, close);
        let mut handle = null_mut();
        check(unsafe { open(server.0, READ_PASSWORD_PARAMETERS, sid, &mut handle) })?;
        let opened = Sam(handle, close);
        let mut buffer = null_mut();
        check(unsafe { query(opened.0, PASSWORD_INFORMATION, &mut buffer) })?;
        if buffer.is_null() {
            return Err(ERROR_INVALID_DATA);
        }
        let buffer = Sam(buffer, free);
        let info = unsafe { &*buffer.0.cast::<DOMAIN_PASSWORD_INFORMATION>() };
        Ok(info.PasswordProperties.0)
    }
}

/// ACEs apply in order: the first to name a right decides it.
fn granted(aces: &[(bool, u32)], right: u32) -> bool {
    aces.iter()
        .find(|(_, mask)| mask & right != 0)
        .is_some_and(|(allow, _)| *allow)
}

#[cfg(test)]
mod tests {
    use super::*;

    const DOMAIN: &str = "S-1-5-21-1-2-3";

    fn account(name: &str, rid: u32, flags: u32) -> Account {
        Account {
            name: name.to_owned(),
            rid,
            flags,
        }
    }

    fn accounts(list: Vec<Account>) -> Got<Accounts> {
        Ok(Accounts {
            list,
            truncated: false,
        })
    }

    fn principal(sid: &str, name: &str) -> Principal {
        Principal {
            sid: sid.to_owned(),
            name: name.to_owned(),
        }
    }

    fn lockout(threshold: u32, duration: u32, window: u32) -> Got<Lockout> {
        Ok(Lockout {
            threshold,
            duration,
            window,
        })
    }

    fn good_passwords() -> Passwords {
        Passwords {
            min_length: 8,
            max_age: 90 * DAY,
            min_age: DAY,
            history: 4,
        }
    }

    #[test]
    fn a_lockout_threshold_of_zero_or_over_five_is_vulnerable() {
        for (threshold, status) in [
            (0, Status::Vulnerable),
            (1, Status::Good),
            (5, Status::Good),
            (6, Status::Vulnerable),
        ] {
            let found = lockout_threshold(&lockout(threshold, 3600, 3600));
            assert_eq!(found.status, status, "{threshold}");
        }
        assert_eq!(lockout_threshold(&Err(5)).status, Status::Unreadable);
    }

    #[test]
    fn lockout_times_of_an_hour_or_until_unlocked_are_good() {
        let status = |l: Got<Lockout>| lockout_duration(&l).status;
        assert_eq!(status(lockout(5, 3600, 3600)), Status::Good);
        assert_eq!(status(lockout(5, FOREVER, 3600)), Status::Good);
        assert_eq!(status(lockout(5, 3599, 3600)), Status::Vulnerable);
        assert_eq!(status(lockout(5, 3600, 3599)), Status::Vulnerable);
        assert_eq!(status(lockout(0, 3600, 3600)), Status::Vulnerable);
        assert_eq!(status(Err(1)), Status::Unreadable);
    }

    #[test]
    fn every_password_requirement_counts_at_its_edge() {
        let none = accounts(Vec::new());
        let status = |p: Passwords, bits: Got<u32>| password_policy(&Ok(p), &bits, &none).status;
        let good = good_passwords();
        assert_eq!(status(good, Ok(COMPLEX)), Status::Good);
        for bad in [
            Passwords {
                min_length: 7,
                ..good
            },
            Passwords {
                max_age: 90 * DAY + 1,
                ..good
            },
            Passwords {
                max_age: FOREVER,
                ..good
            },
            Passwords {
                min_age: DAY - 1,
                ..good
            },
            Passwords { history: 3, ..good },
        ] {
            assert_eq!(status(bad, Ok(COMPLEX)), Status::Vulnerable, "{bad:?}");
        }
        assert_eq!(status(good, Ok(0)), Status::Vulnerable);

        let unread = password_policy(&Ok(good), &Err(5), &none);
        assert_eq!((unread.status, unread.partial), (Status::Unreadable, true));
        let short = Passwords {
            min_length: 0,
            ..good
        };
        let known_bad = password_policy(&Ok(short), &Err(5), &none);
        assert_eq!(
            (known_bad.status, known_bad.partial),
            (Status::Vulnerable, true)
        );
        let nothing = password_policy(&Err(1), &Err(1), &none);
        assert_eq!(
            (nothing.status, nothing.partial),
            (Status::Unreadable, false)
        );
    }

    #[test]
    fn a_pc_password_needs_length_and_complexity() {
        let good = good_passwords();
        let short = Passwords {
            min_length: 7,
            ..good
        };
        assert_eq!(
            password_strength(&Ok(good), &Ok(COMPLEX)).status,
            Status::Good
        );
        assert_eq!(
            password_strength(&Ok(short), &Ok(COMPLEX)).status,
            Status::Vulnerable
        );
        assert_eq!(
            password_strength(&Ok(good), &Ok(0)).status,
            Status::Vulnerable
        );
        assert_eq!(
            password_strength(&Ok(good), &Err(127)).status,
            Status::Unreadable
        );
    }

    #[test]
    fn an_account_outside_the_maximum_age_keeps_a_pc_from_being_good() {
        let good: Got<Passwords> = Ok(good_passwords());
        let expiring = accounts(vec![account("a", 1001, 0)]);
        let never = accounts(vec![account("a", 1001, NEVER_EXPIRES)]);
        let disabled = accounts(vec![account("a", 500, NEVER_EXPIRES | DISABLED)]);
        assert_eq!(password_age(&good, &expiring).status, Status::Good);
        assert_eq!(password_age(&good, &disabled).status, Status::Good);
        assert_eq!(password_age(&good, &never).status, Status::Manual);
        assert_eq!(password_age(&good, &Err(5)).status, Status::Unreadable);
        let unlimited = Ok(Passwords {
            max_age: FOREVER,
            ..good_passwords()
        });
        assert_eq!(password_age(&unlimited, &never).status, Status::Vulnerable);
        assert_eq!(password_age(&unlimited, &Err(5)).status, Status::Vulnerable);
    }

    #[test]
    fn built_in_accounts_are_found_by_number_not_name() {
        let renamed = accounts(vec![
            account("keeper", 500, 0),
            account("Gast", 501, DISABLED),
        ]);
        assert_eq!(administrator_name(&renamed).status, Status::Good);
        assert_eq!(guest(&renamed).status, Status::Good);
        let kept = accounts(vec![account("administrator", 500, 0), account("x", 501, 0)]);
        assert_eq!(administrator_name(&kept).status, Status::Manual);
        assert_eq!(guest(&kept).status, Status::Vulnerable);
        let without = accounts(Vec::new());
        assert_eq!(administrator_name(&without).status, Status::Unreadable);
        assert_eq!(guest(&without).status, Status::Unreadable);
        assert_eq!(unneeded_accounts(&kept).status, Status::Manual);
        assert_eq!(unneeded_accounts(&Err(5)).status, Status::Unreadable);
    }

    #[test]
    fn reversible_encryption_follows_the_policy_and_shows_exceptions() {
        let plain = accounts(vec![account("a", 1001, 0)]);
        let marked = accounts(vec![account("a", 1001, REVERSIBLE)]);
        assert_eq!(reversible(&Ok(COMPLEX), &plain).status, Status::Good);
        assert_eq!(
            reversible(&Ok(CLEARTEXT), &plain).status,
            Status::Vulnerable
        );
        assert_eq!(reversible(&Ok(0), &marked).status, Status::Manual);
        assert_eq!(reversible(&Ok(0), &Err(5)).status, Status::Unreadable);
        assert_eq!(reversible(&Err(127), &plain).status, Status::Unreadable);
    }

    #[test]
    fn only_a_single_local_user_is_a_minimal_administrators_group() {
        let list = accounts(vec![account("a", 500, 0)]);
        let count =
            |members: Vec<Principal>| administrator_count(&Ok(members), &list, Some(DOMAIN)).status;
        let user = || principal("S-1-5-21-1-2-3-500", "a");
        let group = || principal("S-1-5-21-9-9-9-512", "S-1-5-21-9-9-9-512");
        assert_eq!(count(vec![]), Status::Good);
        assert_eq!(count(vec![user()]), Status::Good);
        assert_eq!(count(vec![group()]), Status::Manual);
        assert_eq!(count(vec![user(), group()]), Status::Manual);
    }

    #[test]
    fn a_missing_switch_means_the_windows_default() {
        assert_eq!(everyone_anonymous(Read::Missing).status, Status::Good);
        assert_eq!(
            everyone_anonymous(Read::Value(1)).status,
            Status::Vulnerable
        );
        assert_eq!(last_user_name(Read::Missing).status, Status::Vulnerable);
        assert_eq!(last_user_name(Read::Value(1)).status, Status::Good);
        assert_eq!(blank_passwords(Read::Missing).status, Status::Good);
        assert_eq!(blank_passwords(Read::Value(0)).status, Status::Vulnerable);
        assert_eq!(recovery_console(Read::Missing).status, Status::Good);
        assert_eq!(recovery_console(Read::Value(1)).status, Status::Vulnerable);
        assert_eq!(blank_passwords(Read::Failed(5)).status, Status::Unreadable);
    }

    #[test]
    fn only_administrators_and_iusr_may_log_on_locally() {
        let admins = || principal(ADMINISTRATORS, "Administrators");
        let status = |holders| local_logon_right(&Ok(holders)).status;
        assert_eq!(
            status(vec![admins(), principal(IUSR, "IUSR")]),
            Status::Good
        );
        assert_eq!(
            status(vec![admins(), principal("S-1-5-32-545", "Users")]),
            Status::Vulnerable
        );
        // An account merely named like the old web account is not proven to be it.
        let named = || principal("S-1-5-21-1-2-3-1001", "IUSR_anyone");
        let found = local_logon_right(&Ok(vec![admins(), named()]));
        assert_eq!(found.status, Status::Manual);
        assert_eq!(found.reason, Some("legacyIusrAccount"));
        let other = principal("S-1-5-21-1-2-3-1002", "bob");
        assert_eq!(status(vec![named(), other]), Status::Vulnerable);
        assert_eq!(
            status(vec![principal("S-1-5-32-545", "IUSR_group")]),
            Status::Vulnerable
        );
        let denied = local_logon_right(&Err(5));
        assert_eq!(denied.status, Status::Unreadable);
        assert_eq!(denied.reason, Some("needsAdministrator"));
    }

    #[test]
    fn the_first_matching_entry_decides_an_anonymous_lookup() {
        assert!(!granted(&[], 0x800));
        assert!(!granted(&[(true, 0x1)], 0x800));
        assert!(granted(&[(true, 0x801)], 0x800));
        assert!(!granted(&[(false, 0x800), (true, 0x800)], 0x800));
        assert_eq!(anonymous_lookup(Ok(true)).status, Status::Vulnerable);
        assert_eq!(anonymous_lookup(Ok(false)).status, Status::Good);
        assert_eq!(anonymous_lookup(Err(5)).status, Status::Unreadable);
    }

    #[test]
    fn remote_desktop_needs_a_user_who_is_not_an_administrator() {
        let admin = || principal("S-1-5-21-1-2-3-1001", "a");
        let admins: Got<Vec<Principal>> = Ok(vec![admin()]);
        let status = |users| remote_desktop_users(Ok(false), &Ok(users), &admins).status;
        assert_eq!(status(vec![]), Status::Vulnerable);
        assert_eq!(status(vec![admin()]), Status::Vulnerable);
        assert_eq!(
            status(vec![principal("S-1-5-21-1-2-3-500", "b")]),
            Status::Vulnerable
        );
        assert_eq!(
            status(vec![principal("S-1-5-21-1-2-3-1002", "c")]),
            Status::Manual
        );
        assert_eq!(
            remote_desktop_users(Ok(true), &Ok(vec![]), &admins).status,
            Status::Manual
        );
        assert_eq!(remote_denied(Read::Missing, Read::Missing), Ok(true));
        assert_eq!(remote_denied(Read::Value(0), Read::Value(1)), Ok(false));
        assert_eq!(remote_denied(Read::Missing, Read::Failed(5)), Err(5));
    }

    #[test]
    fn a_domain_machine_says_the_local_policy_does_not_reach_domain_accounts() {
        let found = || Finding::new("W-04", Status::Good);
        let member = domain_note(found(), Domain::Member);
        assert_eq!(member.reason, Some("domainAccountsUseDomainPolicy"));
        assert_eq!(member.status, Status::Good);
        let kept = domain_note(found().because("lockoutOff"), Domain::Controller);
        assert_eq!(kept.reason, Some("lockoutOff"));
        assert_eq!(kept.facts.len(), 1);
        assert_eq!(domain_note(found(), Domain::Standalone), found());
    }
}
