//! Every setting a remedy may write, by a stable id. Saved records refer to
//! these ids; one that is not here is never written.

const LSA: &str = r"SYSTEM\CurrentControlSet\Control\Lsa";
const SYSTEM_POLICIES: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\Policies\System";
const WINLOGON: &str = r"SOFTWARE\Microsoft\Windows NT\CurrentVersion\Winlogon";
const TERMINAL_POLICY: &str = r"SOFTWARE\Policies\Microsoft\Windows NT\Terminal Services";
const CRYPTOGRAPHY_POLICY: &str = r"SOFTWARE\Policies\Microsoft\Cryptography";
const PRINT_SERVERS: &str =
    r"SYSTEM\CurrentControlSet\Control\Print\Providers\LanMan Print Services\Servers";
const RECOVERY_CONSOLE: &str =
    r"SOFTWARE\Microsoft\Windows NT\CurrentVersion\Setup\RecoveryConsole";
const EXPLORER_POLICY: &str = r"Software\Microsoft\Windows\CurrentVersion\Policies\Explorer";
const TCPIP: &str = r"SYSTEM\CurrentControlSet\Services\Tcpip\Parameters";
const TIME_PARAMETERS: &str = r"SYSTEM\CurrentControlSet\Services\W32Time\Parameters";
const TIME_CLIENT: &str = r"SYSTEM\CurrentControlSet\Services\W32Time\TimeProviders\NtpClient";

const fn subcategory(number: u16) -> u128 {
    0x0CCE_0000_69AE_11D9_BED3_5050_5450_3030 | (number as u128) << 96
}

/// Audit policy subcategory `{0CCExxxx-69AE-11D9-BED3-505054503030}`, as
/// listed in MS-GPAC 2.2.1.2.
const fn audit(id: &'static str, number: u16) -> Target {
    Target {
        id,
        kind: Kind::Audit(subcategory(number)),
    }
}

/// "Access Rights" under logon and logoff, which newer Windows lists and
/// MS-GPAC does not; it was found by enumerating the category.
pub(super) const AUDIT_ACCESS_RIGHTS: u128 = subcategory(0x924B);

/// The success (1) and failure (2) flags the guide wants audited in the
/// subcategory's category, the same as the W-40 check asks for. Zero for a
/// subcategory outside those six categories.
pub(super) const fn audit_wanted(subcategory: u128) -> u32 {
    match (subcategory >> 96) as u32 & 0xffff {
        // Account management and directory service access: failures.
        0x9235..=0x923E => 2,
        // Logon/logoff, privilege use, policy change and account logon: both.
        0x9215..=0x921C | 0x9228..=0x922A | 0x922F..=0x9234 | 0x923F..=0x9243 => 3,
        0x9247 | 0x9249 | 0x924B => 3,
        _ => 0,
    }
}

/// What a target is and how it is read and written.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// HKLM REG_DWORD: `Number` or `Missing`.
    Dword {
        path: &'static str,
        name: &'static str,
    },
    /// HKLM REG_SZ: `Text` or `Missing`.
    Text {
        path: &'static str,
        name: &'static str,
    },
    /// HKLM value whose content is a secret: `Secret` or `Missing`.
    Secret {
        path: &'static str,
        name: &'static str,
    },
    /// Local account policy: `Number`. Seconds as Windows keeps them.
    Account(AccountField),
    /// Set through a security template (`secedit`): `Number` 0 or 1.
    Template(TemplateField),
    /// Whether the account with RID 501 is enabled: `Number` 0 or 1.
    Guest,
    /// `Service`, or `Missing` when it is not installed.
    Service(&'static str),
    /// Audit policy subcategory: `Number`, 1 for success and 2 for failure.
    Audit(u128),
    /// Largest size of an event log in bytes: `Number`.
    LogSize(&'static str),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AccountField {
    MinLength,
    MaxAge,
    MinAge,
    History,
    LockoutThreshold,
    LockoutDuration,
    LockoutWindow,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TemplateField {
    PasswordComplexity,
    ClearTextPassword,
    AnonymousNameLookup,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Target {
    pub id: &'static str,
    pub kind: Kind,
}

impl Target {
    /// Whether what it held can be put back.
    pub fn reversible(&self) -> bool {
        !matches!(self.kind, Kind::Secret { .. })
    }
}

pub static TARGETS: &[Target] = &[
    Target {
        id: "lsa.limitBlankPasswordUse",
        kind: Kind::Dword {
            path: LSA,
            name: "LimitBlankPasswordUse",
        },
    },
    Target {
        id: "lsa.everyoneIncludesAnonymous",
        kind: Kind::Dword {
            path: LSA,
            name: "EveryoneIncludesAnonymous",
        },
    },
    Target {
        id: "lsa.crashOnAuditFail",
        kind: Kind::Dword {
            path: LSA,
            name: "CrashOnAuditFail",
        },
    },
    Target {
        id: "lsa.restrictAnonymous",
        kind: Kind::Dword {
            path: LSA,
            name: "RestrictAnonymous",
        },
    },
    Target {
        id: "lsa.restrictAnonymousSam",
        kind: Kind::Dword {
            path: LSA,
            name: "RestrictAnonymousSAM",
        },
    },
    Target {
        id: "system.dontDisplayLastUserName",
        kind: Kind::Dword {
            path: SYSTEM_POLICIES,
            name: "DontDisplayLastUserName",
        },
    },
    Target {
        id: "system.shutdownWithoutLogon",
        kind: Kind::Dword {
            path: SYSTEM_POLICIES,
            name: "ShutdownWithoutLogon",
        },
    },
    Target {
        id: "system.legalNoticeCaption",
        kind: Kind::Text {
            path: SYSTEM_POLICIES,
            name: "LegalNoticeCaption",
        },
    },
    Target {
        id: "system.legalNoticeText",
        kind: Kind::Text {
            path: SYSTEM_POLICIES,
            name: "LegalNoticeText",
        },
    },
    Target {
        id: "winlogon.autoAdminLogon",
        kind: Kind::Text {
            path: WINLOGON,
            name: "AutoAdminLogon",
        },
    },
    Target {
        id: "winlogon.defaultPassword",
        kind: Kind::Secret {
            path: WINLOGON,
            name: "DefaultPassword",
        },
    },
    Target {
        id: "terminal.minEncryptionLevel",
        kind: Kind::Dword {
            path: TERMINAL_POLICY,
            name: "MinEncryptionLevel",
        },
    },
    Target {
        id: "terminal.allowUnsolicitedAssistance",
        kind: Kind::Dword {
            path: TERMINAL_POLICY,
            name: "fAllowUnsolicited",
        },
    },
    Target {
        id: "terminal.allowToGetHelp",
        kind: Kind::Dword {
            path: TERMINAL_POLICY,
            name: "fAllowToGetHelp",
        },
    },
    Target {
        id: "crypto.forceKeyProtection",
        kind: Kind::Dword {
            path: CRYPTOGRAPHY_POLICY,
            name: "ForceKeyProtection",
        },
    },
    Target {
        id: "printers.addPrinterDrivers",
        kind: Kind::Dword {
            path: PRINT_SERVERS,
            name: "AddPrinterDrivers",
        },
    },
    Target {
        id: "recoveryConsole.securityLevel",
        kind: Kind::Dword {
            path: RECOVERY_CONSOLE,
            name: "SecurityLevel",
        },
    },
    Target {
        id: "explorer.noDriveTypeAutoRun",
        kind: Kind::Dword {
            path: EXPLORER_POLICY,
            name: "NoDriveTypeAutoRun",
        },
    },
    Target {
        id: "tcpip.synAttackProtect",
        kind: Kind::Dword {
            path: TCPIP,
            name: "SynAttackProtect",
        },
    },
    Target {
        id: "tcpip.enableDeadGwDetect",
        kind: Kind::Dword {
            path: TCPIP,
            name: "EnableDeadGWDetect",
        },
    },
    Target {
        id: "tcpip.keepAliveTime",
        kind: Kind::Dword {
            path: TCPIP,
            name: "KeepAliveTime",
        },
    },
    Target {
        id: "tcpip.noNameReleaseOnDemand",
        kind: Kind::Dword {
            path: TCPIP,
            name: "NoNameReleaseOnDemand",
        },
    },
    Target {
        id: "time.type",
        kind: Kind::Text {
            path: TIME_PARAMETERS,
            name: "Type",
        },
    },
    Target {
        id: "time.ntpServer",
        kind: Kind::Text {
            path: TIME_PARAMETERS,
            name: "NtpServer",
        },
    },
    Target {
        id: "time.ntpClientEnabled",
        kind: Kind::Dword {
            path: TIME_CLIENT,
            name: "Enabled",
        },
    },
    Target {
        id: "password.minLength",
        kind: Kind::Account(AccountField::MinLength),
    },
    Target {
        id: "password.maxAge",
        kind: Kind::Account(AccountField::MaxAge),
    },
    Target {
        id: "password.minAge",
        kind: Kind::Account(AccountField::MinAge),
    },
    Target {
        id: "password.history",
        kind: Kind::Account(AccountField::History),
    },
    Target {
        id: "lockout.threshold",
        kind: Kind::Account(AccountField::LockoutThreshold),
    },
    Target {
        id: "lockout.duration",
        kind: Kind::Account(AccountField::LockoutDuration),
    },
    Target {
        id: "lockout.window",
        kind: Kind::Account(AccountField::LockoutWindow),
    },
    Target {
        id: "template.passwordComplexity",
        kind: Kind::Template(TemplateField::PasswordComplexity),
    },
    Target {
        id: "template.clearTextPassword",
        kind: Kind::Template(TemplateField::ClearTextPassword),
    },
    Target {
        id: "template.anonymousNameLookup",
        kind: Kind::Template(TemplateField::AnonymousNameLookup),
    },
    Target {
        id: "account.guest",
        kind: Kind::Guest,
    },
    Target {
        id: "service.Alerter",
        kind: Kind::Service("Alerter"),
    },
    Target {
        id: "service.Browser",
        kind: Kind::Service("Browser"),
    },
    Target {
        id: "service.ClipSrv",
        kind: Kind::Service("ClipSrv"),
    },
    Target {
        id: "service.ERSvc",
        kind: Kind::Service("ERSvc"),
    },
    Target {
        id: "service.ImapiService",
        kind: Kind::Service("ImapiService"),
    },
    Target {
        id: "service.Irmon",
        kind: Kind::Service("Irmon"),
    },
    Target {
        id: "service.Messenger",
        kind: Kind::Service("Messenger"),
    },
    Target {
        id: "service.mnmsrvc",
        kind: Kind::Service("mnmsrvc"),
    },
    Target {
        id: "service.simptcp",
        kind: Kind::Service("simptcp"),
    },
    Target {
        id: "service.upnphost",
        kind: Kind::Service("upnphost"),
    },
    Target {
        id: "service.WerSvc",
        kind: Kind::Service("WerSvc"),
    },
    Target {
        id: "service.WmdmPmSN",
        kind: Kind::Service("WmdmPmSN"),
    },
    Target {
        id: "service.TlntSvr",
        kind: Kind::Service("TlntSvr"),
    },
    Target {
        id: "service.W32Time",
        kind: Kind::Service("W32Time"),
    },
    audit("audit.userAccountManagement", 0x9235),
    audit("audit.computerAccountManagement", 0x9236),
    audit("audit.securityGroupManagement", 0x9237),
    audit("audit.distributionGroupManagement", 0x9238),
    audit("audit.applicationGroupManagement", 0x9239),
    audit("audit.otherAccountManagement", 0x923A),
    audit("audit.credentialValidation", 0x923F),
    audit("audit.kerberosServiceTicket", 0x9240),
    audit("audit.otherAccountLogon", 0x9241),
    audit("audit.kerberosAuthentication", 0x9242),
    audit("audit.sensitivePrivilegeUse", 0x9228),
    audit("audit.nonSensitivePrivilegeUse", 0x9229),
    audit("audit.otherPrivilegeUse", 0x922A),
    audit("audit.directoryServiceAccess", 0x923B),
    audit("audit.directoryServiceChanges", 0x923C),
    audit("audit.directoryServiceReplication", 0x923D),
    audit("audit.detailedDirectoryServiceReplication", 0x923E),
    audit("audit.logon", 0x9215),
    audit("audit.logoff", 0x9216),
    audit("audit.accountLockout", 0x9217),
    audit("audit.ipsecMainMode", 0x9218),
    audit("audit.ipsecQuickMode", 0x9219),
    audit("audit.ipsecExtendedMode", 0x921A),
    audit("audit.specialLogon", 0x921B),
    audit("audit.otherLogonLogoff", 0x921C),
    audit("audit.networkPolicyServer", 0x9243),
    audit("audit.userDeviceClaims", 0x9247),
    audit("audit.groupMembership", 0x9249),
    Target {
        id: "audit.accessRights",
        kind: Kind::Audit(AUDIT_ACCESS_RIGHTS),
    },
    audit("audit.auditPolicyChange", 0x922F),
    audit("audit.authenticationPolicyChange", 0x9230),
    audit("audit.authorizationPolicyChange", 0x9231),
    audit("audit.mpssvcPolicyChange", 0x9232),
    audit("audit.filteringPlatformPolicyChange", 0x9233),
    audit("audit.otherPolicyChange", 0x9234),
    Target {
        id: "eventLog.application",
        kind: Kind::LogSize("Application"),
    },
    Target {
        id: "eventLog.security",
        kind: Kind::LogSize("Security"),
    },
    Target {
        id: "eventLog.system",
        kind: Kind::LogSize("System"),
    },
];

/// Read to decide, never written: these are not in `TARGETS`, so neither a
/// saved record nor a change can name them by id.
const fn probe(id: &'static str, kind: Kind) -> Target {
    Target { id, kind }
}

/// Installed on a node of a failover cluster.
pub static CLUSTER_SERVICE: Target = probe("probe.clusterService", Kind::Service("ClusSvc"));

const TIME_POLICY: &str = r"SOFTWARE\Policies\Microsoft\W32Time\Parameters";
/// Group policy for the time service wins over the local values.
pub static TIME_POLICY_TYPE: Target = probe(
    "probe.timePolicyType",
    Kind::Text {
        path: TIME_POLICY,
        name: "Type",
    },
);
pub static TIME_POLICY_SERVER: Target = probe(
    "probe.timePolicyServer",
    Kind::Text {
        path: TIME_POLICY,
        name: "NtpServer",
    },
);
pub static TIME_POLICY_CLIENT: Target = probe(
    "probe.timePolicyClient",
    Kind::Dword {
        path: r"SOFTWARE\Policies\Microsoft\W32Time\TimeProviders\NtpClient",
        name: "Enabled",
    },
);

/// Where Windows documents the value the guide puts under TCP/IP; the W-54
/// check accepts either.
pub static NETBT_NO_NAME_RELEASE: Target = probe(
    "probe.netBtNoNameRelease",
    Kind::Dword {
        path: r"SYSTEM\CurrentControlSet\Services\NetBT\Parameters",
        name: "NoNameReleaseOnDemand",
    },
);

/// A policy's log size in KB, which overrides the channel's own.
pub static LOG_SIZE_POLICIES: [(&str, Target); 3] = [
    (
        "eventLog.application",
        probe(
            "probe.applicationLogPolicy",
            Kind::Dword {
                path: r"SOFTWARE\Policies\Microsoft\Windows\EventLog\Application",
                name: "MaxSize",
            },
        ),
    ),
    (
        "eventLog.security",
        probe(
            "probe.securityLogPolicy",
            Kind::Dword {
                path: r"SOFTWARE\Policies\Microsoft\Windows\EventLog\Security",
                name: "MaxSize",
            },
        ),
    ),
    (
        "eventLog.system",
        probe(
            "probe.systemLogPolicy",
            Kind::Dword {
                path: r"SOFTWARE\Policies\Microsoft\Windows\EventLog\System",
                name: "MaxSize",
            },
        ),
    ),
];

pub fn find(id: &str) -> Option<&'static Target> {
    TARGETS.iter().find(|target| target.id == id)
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use windows::Win32::Security::Authentication::Identity::{
        Audit_AccountLogon, Audit_AccountManagement, Audit_DirectoryServiceAccess, Audit_Logon,
        Audit_PolicyChange, Audit_PrivilegeUse, AuditEnumerateSubCategories, AuditFree,
    };
    use windows::core::GUID;

    use super::*;

    fn probes() -> impl Iterator<Item = &'static Target> {
        [
            &CLUSTER_SERVICE,
            &TIME_POLICY_TYPE,
            &TIME_POLICY_SERVER,
            &TIME_POLICY_CLIENT,
            &NETBT_NO_NAME_RELEASE,
        ]
        .into_iter()
        .chain(LOG_SIZE_POLICIES.iter().map(|(_, target)| target))
    }

    #[test]
    fn ids_and_places_are_unique_and_probes_cannot_be_named() {
        let mut ids = HashSet::new();
        let mut places = HashSet::new();
        for target in TARGETS.iter().chain(probes()) {
            assert!(ids.insert(target.id), "{}", target.id);
            let place = format!("{:?}", target.kind).to_ascii_lowercase();
            assert!(places.insert(place), "{}", target.id);
        }
        for probe in probes() {
            assert!(find(probe.id).is_none(), "{}", probe.id);
        }
    }

    /// A remedy that writes elsewhere than its check reads would report
    /// success and change nothing.
    #[test]
    fn registry_places_and_services_are_those_the_checks_read() {
        let checks = [
            include_str!("../checks/account.rs"),
            include_str!("../checks/roles.rs"),
            include_str!("../checks/service.rs"),
            include_str!("../checks/system.rs"),
            include_str!("../checks/security/policy.rs"),
            include_str!("../checks/security/user.rs"),
        ]
        .concat();
        let read = |text: &str| assert!(checks.contains(text), "{text}");
        for target in TARGETS {
            match target.kind {
                Kind::Dword { path, name }
                | Kind::Text { path, name }
                | Kind::Secret { path, name } => {
                    read(&format!("\"{name}\""));
                    // The time service's keys are put together from parts.
                    match path.split_once(r"\W32Time\") {
                        Some((root, rest)) => {
                            read(&format!(r"{root}\W32Time"));
                            read(rest);
                        }
                        None => read(path),
                    }
                }
                Kind::Service(name) => read(&format!("\"{name}\"")),
                _ => {}
            }
        }
    }

    /// Windows itself lists what belongs to the six categories; one left out
    /// would keep W-40 from being good after the remedy.
    #[test]
    fn every_subcategory_of_the_audited_categories_is_a_target() {
        let targets: HashSet<u128> = TARGETS
            .iter()
            .filter_map(|target| match target.kind {
                Kind::Audit(subcategory) => Some(subcategory),
                _ => None,
            })
            .collect();
        assert!(targets.iter().all(|guid| audit_wanted(*guid) != 0));
        for (category, wanted) in [
            (Audit_AccountManagement, 2),
            (Audit_AccountLogon, 3),
            (Audit_PrivilegeUse, 3),
            (Audit_DirectoryServiceAccess, 2),
            (Audit_Logon, 3),
            (Audit_PolicyChange, 3),
        ] {
            let mut list: *mut GUID = std::ptr::null_mut();
            let mut count = 0;
            assert!(unsafe {
                AuditEnumerateSubCategories(Some(&category), false, &mut list, &mut count)
            });
            let subcategories = unsafe { std::slice::from_raw_parts(list, count as usize) };
            for guid in subcategories {
                let guid = guid.to_u128();
                assert!(targets.contains(&guid), "{guid:032x}");
                assert_eq!(audit_wanted(guid), wanted, "{guid:032x}");
            }
            unsafe { AuditFree(list.cast()) };
        }
    }
}
